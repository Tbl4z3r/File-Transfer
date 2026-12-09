#!/usr/bin/env python3
"""Construir, verificar y promover candidatos locales Windows x64; solo stdlib."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

TARGET = "x86_64-pc-windows-msvc"
EXE = "File-Transfer.exe"
MANIFEST = "manifest.json"
LEDGER = ".file-transfer-portable-ledger.json"
OWNER = "file-transfer-portable-v1"
SLOTS = ("latest.zip", "previous-1.zip", "previous-2.zip")
VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")


def fail(message):
    raise ValueError(message)


def sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def json_bytes(value):
    return (json.dumps(value, indent=2, sort_keys=True) + "\n").encode("utf-8")


def assert_pe(stream):
    header = stream.read(64)
    if len(header) != 64 or header[:2] != b"MZ":
        fail("El ejecutable no tiene cabecera DOS/PE válida")
    offset = struct.unpack_from("<I", header, 60)[0]
    if not 64 <= offset <= 1024 * 1024:
        fail("Offset PE inválido")
    if len(stream.read(offset - 64)) != offset - 64:
        fail("Cabecera PE truncada")
    signature = stream.read(6)
    if len(signature) != 6 or signature[:4] != b"PE\0\0" or struct.unpack_from("<H", signature, 4)[0] != 0x8664:
        fail("El ejecutable debe ser PE Windows x64 (machine 0x8664)")


def sidecar_path(path):
    return path.with_name(path.name + ".sha256")


def sidecar_bytes(digest, filename):
    return f"{digest}  {filename}\n".encode("ascii")


def inspect_zip(path):
    with zipfile.ZipFile(path) as archive:
        if sorted(archive.namelist()) != sorted([EXE, MANIFEST]):
            fail("El ZIP debe contener solamente File-Transfer.exe y manifest.json, sin duplicados")
        if archive.getinfo(MANIFEST).file_size > 16384:
            fail("Manifiesto demasiado grande")
        manifest = json.loads(archive.read(MANIFEST))
        if not isinstance(manifest, dict) or set(manifest) != {"version", "commit", "exe_sha256"}:
            fail("Esquema de manifiesto inválido")
        if not isinstance(manifest["version"], str) or not VERSION.fullmatch(manifest["version"]):
            fail("Versión inválida")
        if not isinstance(manifest["commit"], str) or not COMMIT.fullmatch(manifest["commit"]):
            fail("Commit completo inválido")
        if not isinstance(manifest["exe_sha256"], str) or not SHA.fullmatch(manifest["exe_sha256"]):
            fail("SHA256 del ejecutable inválido")
        with archive.open(EXE) as source:
            assert_pe(source)
        digest = hashlib.sha256()
        with archive.open(EXE) as source:
            for block in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(block)
        if digest.hexdigest() != manifest["exe_sha256"]:
            fail("El SHA256 del ejecutable no coincide con el manifiesto")
    return manifest


def candidate_name(manifest):
    return f'File-Transfer-{manifest["version"]}-windows-x64-{manifest["commit"][:12]}.zip'


def verify(path, sidecar=None, managed=False):
    path = Path(path)
    sidecar = Path(sidecar) if sidecar else sidecar_path(path)
    if path.is_symlink() or sidecar.is_symlink():
        fail("No se admiten enlaces simbólicos")
    digest = sha256(path)
    if sidecar.read_bytes() != sidecar_bytes(digest, path.name):
        fail("El sidecar SHA256 no coincide con el ZIP o su nombre")
    manifest = inspect_zip(path)
    if not managed and path.name != candidate_name(manifest):
        fail("El nombre del candidato no coincide con versión/commit")
    return manifest, digest


def package(exe, output, version, commit):
    output = Path(output)
    if not VERSION.fullmatch(version) or not COMMIT.fullmatch(commit):
        fail("Versión o commit inválido")
    with Path(exe).open("rb") as source:
        assert_pe(source)
    manifest = {"version": version, "commit": commit, "exe_sha256": sha256(exe)}
    output.mkdir(parents=True, exist_ok=True)
    path = output / candidate_name(manifest)
    checksum = sidecar_path(path)
    if path.exists() or checksum.exists() or path.is_symlink() or checksum.is_symlink():
        fail("El candidato ya existe; usa otro directorio de salida")
    with zipfile.ZipFile(path, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.write(exe, EXE)
        archive.writestr(MANIFEST, json_bytes(manifest))
    digest = sha256(path)
    with checksum.open("xb") as target:
        target.write(sidecar_bytes(digest, path.name))
    verify(path)
    return path, digest


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()


def checkout_identity(repo):
    commit = git(repo, "rev-parse", "HEAD")
    if not COMMIT.fullmatch(commit):
        fail("HEAD debe ser un commit Git completo")
    if git(repo, "status", "--porcelain=v1", "--untracked-files=all"):
        fail("El checkout debe estar limpio, incluidos archivos nuevos no ignorados")
    windows = repo / "apps/windows"
    config = json.loads((windows / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    package_json = json.loads((windows / "package.json").read_text(encoding="utf-8"))
    lock = json.loads((windows / "package-lock.json").read_text(encoding="utf-8"))
    cargo = (windows / "src-tauri/Cargo.toml").read_text(encoding="utf-8")
    cargo_package = cargo.split("[package]", 1)[1].split("\n[", 1)[0]
    cargo_version = re.search(r'^version\s*=\s*"([^"]+)"', cargo_package, re.MULTILINE)
    version = config.get("version")
    versions = [package_json.get("version"), lock.get("version"), lock.get("packages", {}).get("", {}).get("version"),
                cargo_version.group(1) if cargo_version else None]
    if not isinstance(version, str) or not VERSION.fullmatch(version) or any(value != version for value in versions):
        fail("La versión debe coincidir en Tauri, Cargo, package.json y package-lock.json")
    return commit, version


def run_build(command, windows, environment):
    subprocess.run(command, cwd=windows, env=environment, check=True)


def build(repo, output, measure_warm=False):
    repo = Path(repo).resolve()
    output = Path(output).resolve()
    if output == repo or repo in output.parents:
        fail("La salida debe estar fuera del checkout para mantenerlo limpio")
    before = checkout_identity(repo)
    windows = repo / "apps/windows"
    npm = "npm.cmd" if sys.platform == "win32" else "npm"
    environment = os.environ.copy()
    # Match the project's pinned toolchain even if the user's global default differs.
    toolchain = (windows / "rust-toolchain.toml").read_text(encoding="utf-8")
    channel = re.search(r'channel\s*=\s*"([^"]+)"', toolchain)
    if not channel:
        fail("Falta el toolchain Rust fijado")
    environment["RUSTUP_TOOLCHAIN"] = channel.group(1)
    # Do not let an external target dir substitute a stale executable.
    environment.pop("CARGO_TARGET_DIR", None)
    print(f"CHECKOUT_BEFORE {before[0]} version={before[1]}", flush=True)
    run_build([npm, "ci"], windows, environment)
    command = [npm, "run", "tauri", "--", "build", "--no-bundle", "--target", TARGET]
    for label in (["first", "warm"] if measure_warm else ["first"]):
        started = time.perf_counter()
        run_build(command, windows, environment)
        print(f"BUILD_SECONDS {label}={time.perf_counter() - started:.3f}", flush=True)
    after = checkout_identity(repo)
    if after != before:
        fail("El commit o la versión cambió durante la compilación")
    exe = windows / f"src-tauri/target/{TARGET}/release/file-transfer-windows.exe"
    path, digest = package(exe, output, before[1], before[0])
    if checkout_identity(repo) != before:
        fail("El checkout cambió al empaquetar; no uses este candidato")
    print(f"CHECKOUT_AFTER {after[0]} version={after[1]}", flush=True)
    print(f"CANDIDATE {path}", flush=True)
    print(f"ZIP_SHA256 {digest}  {path.name}", flush=True)


def managed_state(directory):
    if directory.is_symlink():
        fail("El directorio gestionado no puede ser un enlace")
    ledger = directory / LEDGER
    if not ledger.exists():
        if any(directory.iterdir()):
            fail("Sin ledger solo se permite un directorio vacío nuevo")
        return {}
    if ledger.is_symlink():
        fail("El ledger no puede ser un enlace")
    state = json.loads(ledger.read_text(encoding="utf-8"))
    if not isinstance(state, dict) or state.get("managed_by") != OWNER or set(state) != {"managed_by", "archives"}:
        fail("Ledger desconocido; no se modifica el directorio")
    archives = state["archives"]
    if not isinstance(archives, dict) or not archives or any(name not in SLOTS for name in archives):
        fail("Slots de ledger inválidos")
    if set(archives) != set(SLOTS[:len(archives)]):
        fail("Historial gestionado incompleto")
    expected = {LEDGER}
    for name, digest in archives.items():
        if not isinstance(digest, str) or not SHA.fullmatch(digest):
            fail("Hash del ledger inválido")
        expected.update([name, name + ".sha256"])
        _, actual = verify(directory / name, managed=True)
        if actual != digest:
            fail("Archivo gestionado alterado; promoción cancelada")
    if {path.name for path in directory.iterdir()} != expected:
        fail("Hay archivos ajenos; no se sobrescribe ni elimina ninguno")
    return archives


def promote(candidate, directory):
    candidate = Path(candidate).resolve()
    manifest, digest = verify(candidate)
    directory = Path(directory).absolute()
    if directory.is_symlink():
        fail("El directorio gestionado no puede ser un enlace")
    # Refuse a path through symlink parents as well as symlink slots.
    if directory.resolve() != directory:
        fail("Usa una ruta gestionada directa, sin enlaces simbólicos")
    directory.mkdir(parents=True, exist_ok=True)
    archives = managed_state(directory)
    if candidate.parent == directory:
        fail("El candidato debe estar fuera del directorio gestionado")
    if archives.get("latest.zip") == digest:
        print("El candidato ya es latest.zip; sin cambios")
        return
    # Keep the previous directory available for rollback until the new
    # directory, with all archive/sidecar pairs and its ledger, is installed.
    staging = Path(tempfile.mkdtemp(prefix=".portable-stage-", dir=directory.parent))
    staged, backup = staging / "new", staging / "previous"
    staged.mkdir()
    try:
        inputs = [(candidate, "latest.zip", digest)]
        inputs.extend((directory / old, new, archives[old]) for old, new in zip(SLOTS, SLOTS[1:]) if old in archives)
        next_archives = {}
        for source, name, expected in inputs:
            shutil.copyfile(source, staged / name)
            next_archives[name] = sha256(staged / name)
            if next_archives[name] != expected:
                fail("El archivo cambió al copiarlo")
            (staged / (name + ".sha256")).write_bytes(sidecar_bytes(next_archives[name], name))
            verify(staged / name, managed=True)
        (staged / LEDGER).write_bytes(json_bytes({"managed_by": OWNER, "archives": next_archives}))
        if verify(candidate)[1] != digest or managed_state(directory) != archives:
            fail("Los archivos cambiaron durante la promoción")
        os.replace(directory, backup)
        try:
            if managed_state(backup) != archives or directory.exists() or directory.is_symlink():
                fail("El directorio gestionado cambió durante la promoción")
            os.replace(staged, directory)
        except (OSError, ValueError):
            if not directory.exists() and not directory.is_symlink():
                os.replace(backup, directory)
            raise
        for name in archives:
            (backup / name).unlink()
            (backup / (name + ".sha256")).unlink()
        if archives:
            (backup / LEDGER).unlink()
        backup.rmdir()
    finally:
        if staged.exists():
            shutil.rmtree(staged)
        if backup.exists():
            print(f"Respaldo anterior conservado en {backup}", file=sys.stderr)
        elif not any(staging.iterdir()):
            staging.rmdir()
    print(f'PROMOTED {manifest["commit"]} version={manifest["version"]} ZIP_SHA256={digest}')
    print(f"LATEST {directory / 'latest.zip'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    builder = commands.add_parser("build", help="Compilar un checkout limpio y crear el candidato")
    builder.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[2])
    builder.add_argument("--output", type=Path, required=True)
    builder.add_argument("--measure-warm", action="store_true", help="Repetir el mismo build nativo sin cache remota")
    verifier = commands.add_parser("verify", help="Comprobar ZIP, sidecar, manifest y PE x64")
    verifier.add_argument("candidate", type=Path)
    promoter = commands.add_parser("promote", help="Promoción explícita local en un directorio privado gestionado")
    promoter.add_argument("candidate", type=Path)
    promoter.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "build":
            build(args.repo, args.output, args.measure_warm)
        elif args.command == "verify":
            manifest, digest = verify(args.candidate)
            print(f'VERIFIED {manifest["commit"]} version={manifest["version"]}')
            print(f"ZIP_SHA256 {digest}  {args.candidate.name}")
        else:
            promote(args.candidate, args.directory)
    except (ValueError, OSError, KeyError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
