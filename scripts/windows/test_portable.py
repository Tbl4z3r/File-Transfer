"""Pruebas sintéticas sin compilación nativa ni promoción a datos reales."""
import contextlib
import io
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest import mock
import zipfile

import portable as p


def pe(machine=0x8664):
    data = bytearray(256)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    data[128:134] = b"PE\0\0" + struct.pack("<H", machine)
    return bytes(data)


class PortableTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.exe = self.root / "synthetic.exe"
        self.exe.write_bytes(pe())

    def candidate(self, sequence=1):
        return p.package(self.exe, self.root / f"candidate-{sequence}", "0.1.10", f"{sequence:040x}")[0]

    def rewrite(self, path, entries):
        with zipfile.ZipFile(path, "w") as archive:
            for name, content in entries:
                archive.writestr(name, content)
        p.sidecar_path(path).write_bytes(p.sidecar_bytes(p.sha256(path), path.name))

    def test_package_name_manifest_hash_exact_members_and_sidecar(self):
        path = self.candidate()
        manifest, digest = p.verify(path)
        self.assertEqual(path.name, "File-Transfer-0.1.10-windows-x64-000000000000.zip")
        self.assertEqual(manifest, {"version": "0.1.10", "commit": f"{1:040x}", "exe_sha256": p.sha256(self.exe)})
        self.assertEqual(p.sidecar_path(path).read_bytes(), p.sidecar_bytes(digest, path.name))
        with zipfile.ZipFile(path) as archive:
            self.assertEqual(sorted(archive.namelist()), [p.EXE, p.MANIFEST])

    def test_wrong_machine_truncated_headers_and_mz_are_rejected(self):
        for data in (pe(0x14c), b"MZ", b"garbage", pe()[:130]):
            with self.subTest(data=data[:8]):
                with self.assertRaises(ValueError):
                    p.assert_pe(io.BytesIO(data))

    def test_executable_hash_mismatch_rejected_even_with_correct_zip_sidecar(self):
        path = self.candidate()
        with zipfile.ZipFile(path) as archive:
            manifest = archive.read(p.MANIFEST)
        self.rewrite(path, [(p.EXE, pe() + b"tampered"), (p.MANIFEST, manifest)])
        with self.assertRaisesRegex(ValueError, "ejecutable no coincide"):
            p.verify(path)

    def test_zip_hash_and_sidecar_filename_must_match(self):
        path = self.candidate()
        p.sidecar_path(path).write_text("0" * 64 + "  wrong.zip\n")
        with self.assertRaisesRegex(ValueError, "sidecar"):
            p.verify(path)

    def test_no_extra_members_paths_or_duplicate_entries(self):
        path = self.candidate()
        with zipfile.ZipFile(path) as archive:
            entries = [(name, archive.read(name)) for name in archive.namelist()]
        for extra in [("../other.exe", pe()), ("nested/other", b""), (p.EXE, pe())]:
            with self.subTest(name=extra[0]):
                with contextlib.redirect_stderr(io.StringIO()):
                    self.rewrite(path, entries + [extra])
                with self.assertRaisesRegex(ValueError, "solamente"):
                    p.verify(path)

    def test_version_commit_and_candidate_name_cannot_be_substituted(self):
        path = self.candidate()
        renamed = path.with_name("File-Transfer-wrong.zip")
        path.rename(renamed)
        p.sidecar_path(renamed).write_bytes(p.sidecar_bytes(p.sha256(renamed), renamed.name))
        with self.assertRaisesRegex(ValueError, "nombre del candidato"):
            p.verify(renamed)
        for version, commit in [("../evil", f"{1:040x}"), ("0.1.10", "abcd")]:
            with self.assertRaisesRegex(ValueError, "Versión o commit"):
                p.package(self.exe, self.root / "invalid", version, commit)

    def test_existing_output_and_sidecar_are_never_overwritten(self):
        path = self.candidate()
        original = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "ya existe"):
            p.package(self.exe, path.parent, "0.1.10", f"{1:040x}")
        self.assertEqual(path.read_bytes(), original)

    def test_promotion_keeps_latest_and_two_previous_and_is_idempotent(self):
        directory = self.root / "private-managed"
        digests = []
        with contextlib.redirect_stdout(io.StringIO()):
            for sequence in range(1, 5):
                path = self.candidate(sequence)
                digests.append(p.sha256(path))
                p.promote(path, directory)
            before = {item.name: item.read_bytes() for item in directory.iterdir()}
            p.promote(path, directory)
        self.assertEqual(p.managed_state(directory), dict(zip(p.SLOTS, reversed(digests[-3:]))))
        self.assertEqual(before, {item.name: item.read_bytes() for item in directory.iterdir()})
        self.assertEqual(len(list(directory.iterdir())), 7)

    def test_failed_install_of_staged_directory_preserves_previous_promotion(self):
        directory = self.root / "managed"
        with contextlib.redirect_stdout(io.StringIO()):
            p.promote(self.candidate(), directory)
        before = p.managed_state(directory)
        rename = p.os.replace

        def reject_new(source, destination):
            if Path(source).name == "new" and Path(destination) == directory:
                raise OSError("simulated install failure")
            rename(source, destination)

        with mock.patch.object(p.os, "replace", side_effect=reject_new):
            with self.assertRaisesRegex(OSError, "simulated install failure"):
                p.promote(self.candidate(2), directory)
        self.assertEqual(p.managed_state(directory), before)
        self.assertFalse(list(self.root.glob(".portable-stage-*")))

    def test_nonempty_foreign_directory_and_foreign_extra_file_are_preserved(self):
        directory = self.root / "foreign"
        directory.mkdir()
        foreign = directory / "latest.zip"
        foreign.write_bytes(b"personal file")
        with self.assertRaisesRegex(ValueError, "directorio vacío"):
            p.promote(self.candidate(), directory)
        self.assertEqual(foreign.read_bytes(), b"personal file")
        managed = self.root / "managed"
        with contextlib.redirect_stdout(io.StringIO()):
            p.promote(self.candidate(2), managed)
        (managed / "personal.txt").write_text("keep")
        old = (managed / "latest.zip").read_bytes()
        with self.assertRaisesRegex(ValueError, "archivos ajenos"):
            p.promote(self.candidate(3), managed)
        self.assertEqual((managed / "personal.txt").read_text(), "keep")
        self.assertEqual((managed / "latest.zip").read_bytes(), old)

    def test_tampered_managed_file_blocks_rotation(self):
        directory = self.root / "managed"
        with contextlib.redirect_stdout(io.StringIO()):
            p.promote(self.candidate(), directory)
        (directory / "latest.zip").write_bytes(b"user replacement")
        with self.assertRaisesRegex(ValueError, "sidecar"):
            p.promote(self.candidate(2), directory)
        self.assertEqual((directory / "latest.zip").read_bytes(), b"user replacement")

    def test_symlink_destination_is_rejected_when_platform_allows_creation(self):
        target = self.root / "actual"
        target.mkdir()
        link = self.root / "link"
        try:
            link.symlink_to(target, target_is_directory=True)
        except OSError:
            self.skipTest("El host no permite crear symlinks")
        with self.assertRaisesRegex(ValueError, "enlace"):
            p.promote(self.candidate(), link)
        self.assertEqual(list(target.iterdir()), [])

    def clean_repo(self):
        repo = self.root / "repo"
        windows = repo / "apps/windows"
        (windows / "src-tauri").mkdir(parents=True)
        for name in ("package.json", "src-tauri/tauri.conf.json"):
            (windows / name).write_text(json.dumps({"version": "0.1.10"}))
        (windows / "package-lock.json").write_text(json.dumps({"version": "0.1.10", "packages": {"": {"version": "0.1.10"}}}))
        (windows / "src-tauri/Cargo.toml").write_text('[package]\nname = "file-transfer-windows"\nversion = "0.1.10"\n')
        (windows / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.100.0"\n')
        (repo / ".gitignore").write_text("target/\nnode_modules/\n")
        for args in (["init", "--quiet"], ["add", "."], ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--quiet", "-m", "fixture"]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True)
        return repo

    def test_checkout_requires_clean_state_and_coherent_versions(self):
        repo = self.clean_repo()
        commit, version = p.checkout_identity(repo)
        self.assertEqual(version, "0.1.10")
        self.assertEqual(len(commit), 40)
        (repo / "new.txt").write_text("dirty")
        with self.assertRaisesRegex(ValueError, "checkout debe estar limpio"):
            p.checkout_identity(repo)
        (repo / "new.txt").unlink()
        path = repo / "apps/windows/src-tauri/tauri.conf.json"
        path.write_text('{"version":"0.2.0"}')
        subprocess.run(["git", "-C", str(repo), "add", "."], check=True)
        subprocess.run(["git", "-C", str(repo), "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--quiet", "-m", "mismatch"], check=True)
        with self.assertRaisesRegex(ValueError, "versión debe coincidir"):
            p.checkout_identity(repo)

    def test_build_invokes_npm_cmd_on_windows_exact_target_and_optional_warm_pass(self):
        repo = self.clean_repo()
        native = repo / f"apps/windows/src-tauri/target/{p.TARGET}/release/file-transfer-windows.exe"
        native.parent.mkdir(parents=True)
        native.write_bytes(pe())
        output = self.root / "build-output"
        with mock.patch.object(p.sys, "platform", "win32"), mock.patch.object(p, "run_build") as run, contextlib.redirect_stdout(io.StringIO()) as stdout:
            p.build(repo, output, measure_warm=True)
        self.assertEqual(run.call_args_list[0].args[0], ["npm.cmd", "ci"])
        expected = ["npm.cmd", "run", "tauri", "--", "build", "--no-bundle", "--target", p.TARGET]
        self.assertEqual([call.args[0] for call in run.call_args_list[1:]], [expected, expected])
        self.assertIn("BUILD_SECONDS first=", stdout.getvalue())
        self.assertIn("BUILD_SECONDS warm=", stdout.getvalue())
        self.assertIn("ZIP_SHA256", stdout.getvalue())
        self.assertIn("CHECKOUT_AFTER", stdout.getvalue())
        p.verify(next(output.glob("*.zip")))

    def test_build_rejects_checkout_mutation_and_output_inside_repo(self):
        repo = self.clean_repo()
        with self.assertRaisesRegex(ValueError, "fuera del checkout"):
            p.build(repo, repo / "output")
        def mutate(*args, **kwargs):
            (repo / "new.txt").write_text("changed during build")
        with mock.patch.object(p, "run_build", side_effect=mutate), contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "checkout debe estar limpio"):
                p.build(repo, self.root / "output")
        self.assertFalse((self.root / "output").exists())


if __name__ == "__main__":
    unittest.main()
