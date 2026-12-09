#!/usr/bin/env python3
"""Benchmark PcClient/Engine HTTPS real; fixtures/hashes fuera del tiempo de envío."""
import argparse
from contextlib import nullcontext
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

MIB = 1024 * 1024
ROOT = Path(__file__).resolve().parents[2]


def hashes(paths):
    """Manifest SHA-256 includes exact name, size and content hash, sorted by name."""
    entries = []
    for path in sorted(paths, key=lambda p: p.name):
        digest = hashlib.sha256()
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(MIB), b""):
                digest.update(chunk)
        entries.append({"name": path.name, "bytes": path.stat().st_size,
                        "sha256": digest.hexdigest()})
    manifest = "".join(f"{e['name']}\0{e['bytes']}\0{e['sha256']}\n" for e in entries)
    return entries, hashlib.sha256(manifest.encode("utf-8")).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="existing release benchmark_pc binary")
    parser.add_argument("--prepare-only", type=Path, help="create persistent fixtures in this empty directory for physical PCs")
    parser.add_argument("--output", type=Path, help="save full JSON result")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--large-mib", type=int, choices=[256, 1024], default=1024)
    parser.add_argument("--small-kib", type=int, default=1024)
    args = parser.parse_args()
    if args.repetitions < 1 or args.small_kib <= 64:
        parser.error("repetitions must be positive and small-kib must exceed 64")
    if args.prepare_only:
        binary = None
    elif args.binary:
        binary = args.binary.resolve()
    else:
        subprocess.run(["cargo", "build", "--release", "--locked", "--manifest-path",
                        str(ROOT / "apps/windows/core/Cargo.toml"), "--example", "benchmark_pc"], check=True)
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "apps/windows/core/target"))
        binary = target / "release/examples/benchmark_pc"
        if platform.system() == "Windows":
            binary = binary.with_suffix(".exe")
    env = os.environ.copy()
    if platform.system() == "Linux":
        env["FT_BENCH_CLK_TCK"] = str(os.sysconf("SC_CLK_TCK"))
    available = shutil.disk_usage(tempfile.gettempdir()).free
    large_mib = args.large_mib
    # At most one received copy exists at once. Reserve 512 MiB for other work.
    required = 2 * large_mib * MIB + 3 * 64 * args.small_kib * 1024 + 512 * MIB
    fallback = None
    if available < required and large_mib == 1024:
        large_mib = 256
        fallback = f"only {available} bytes free; requested fixtures + one destination + margin need {required}"
    required = 2 * large_mib * MIB + 3 * 64 * args.small_kib * 1024 + 512 * MIB
    if available < required:
        raise RuntimeError("insufficient disk even for 256 MiB and one destination")
    result = {"platform": platform.platform(), "logical_cpus": os.cpu_count(),
              "large_mib": large_mib, "small_count": 64, "small_kib": args.small_kib,
              "free_bytes_before_fixtures": available, "fallback_reason": fallback,
              "repetitions": args.repetitions, "runs": []}
    if args.prepare_only:
        args.prepare_only.mkdir(parents=True, exist_ok=True)
        if any(args.prepare_only.iterdir()):
            raise RuntimeError("prepare-only directory must be empty")
        context = nullcontext(str(args.prepare_only.resolve()))
    else:
        context = tempfile.TemporaryDirectory(prefix="ft-pc-benchmark-")
    with context as directory:
        work = Path(directory)
        start = time.perf_counter()
        large = work / "grande.bin"
        block = bytes(range(256)) * 4096
        with large.open("wb") as output:
            for _ in range(large_mib):
                output.write(block)
        small = []
        for index in range(64):
            path = work / f"pequeno-{index:02d}.bin"
            with path.open("wb") as output:
                remaining = args.small_kib * 1024
                pattern = bytes((value + index) % 256 for value in range(256)) * 4096
                while remaining:
                    chunk = pattern[:min(remaining, len(pattern))]
                    output.write(chunk)
                    remaining -= len(chunk)
            small.append(path)
        result["fixture_preparation_seconds"] = time.perf_counter() - start
        start = time.perf_counter()
        archive = work / "pequenos.zip"
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_STORED) as output:
            for path in small:
                output.write(path, arcname=path.name)
        result["zip_preparation_seconds"] = time.perf_counter() - start
        # Verify ZIP_STORED's entries against the exact individual sources.
        with zipfile.ZipFile(archive) as zipped:
            assert zipped.namelist() == [p.name for p in small]
            for path in small:
                assert zipped.getinfo(path.name).compress_type == zipfile.ZIP_STORED
                assert hashlib.sha256(zipped.read(path.name)).hexdigest() == hashes([path])[0][0]["sha256"]
        cases = [("grande", [large]), ("64-pequenos", small), ("zip-stored", [archive])]
        expected = {name: hashes(paths) for name, paths in cases}
        result["source_manifests"] = {name: {"files": entries, "sha256": manifest}
                                      for name, (entries, manifest) in expected.items()}
        # Rotate the order so each case appears first, second and third once.
        for repetition in range(0 if args.prepare_only else args.repetitions):
            ordered = cases[repetition % 3:] + cases[:repetition % 3]
            for name, paths in ordered:
                destination = work / "received"
                destination.mkdir()
                print(f"run {repetition + 1}: {name}", file=sys.stderr, flush=True)
                run = subprocess.run([str(binary), str(destination), *map(str, paths)],
                                     env=env, text=True, capture_output=True)
                if run.returncode:
                    raise RuntimeError(f"benchmark failed ({run.returncode}): {run.stderr}")
                metrics = json.loads(run.stdout)
                assert metrics["bytes"] == sum(e["bytes"] for e in expected[name][0])
                assert metrics["files"] == metrics["verified_files"] == len(paths)
                # Independent SHA-256 verification happens after all send timers.
                received, manifest = hashes(list(destination.iterdir()))
                assert (received, manifest) == expected[name], f"received hashes differ for {name}"
                metrics.update({"case": name, "repetition": repetition + 1,
                                "sha256_verified": True, "manifest_sha256": manifest})
                result["runs"].append(metrics)
                shutil.rmtree(destination)
    data = json.dumps(result, indent=2, ensure_ascii=False) + "\n"
    if args.output:
        args.output.write_text(data, encoding="utf-8")
    print(data)


if __name__ == "__main__":
    main()
