# SPDX-License-Identifier: Apache-2.0
"""Packaging boundary tests: exclusions, source integrity and safe staging refusal."""
import importlib.util
import hashlib
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("arch_package", Path(__file__).resolve().parents[1] / "arch_package.py")
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class PackageTests(unittest.TestCase):
    def test_source_bundle_has_real_checksum_and_excludes_private_build_data(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "bundle"
            archive = package.prepare(output)
            manifest = json.loads((output / "source-manifest.json").read_text())
            second = package.prepare(Path(directory) / "second-bundle")
            self.assertEqual(hashlib.sha256(archive.read_bytes()).digest(), hashlib.sha256(second.read_bytes()).digest())
            self.assertIn(manifest["sha256"], (output / "PKGBUILD").read_text())
            with tarfile.open(archive) as tar:
                names = tar.getnames()
                self.assertTrue(any(name.endswith("/Cargo.lock") for name in names))
                self.assertTrue(any(name.endswith("/LICENSE") for name in names))
                self.assertTrue(any(name.endswith("/native/upgrade_preview.c") for name in names))
                self.assertTrue(any(name.endswith("/native/vm_cache.h") for name in names))
                self.assertFalse(any(set(Path(name).parts) & {".local", ".git", "target", "__pycache__"} for name in names))
                self.assertTrue(all(member.uid == 0 and member.mtime == 0 for member in tar.getmembers()))
            with self.assertRaises(FileExistsError):
                package.prepare(output)

    def test_binary_dependency_closure_excludes_dev_only_edges(self):
        def entry(name):
            return {"id": name, "name": name, "version": "1"}
        metadata = {"packages": [entry(name) for name in ("waffled", "waffle-client", "normal", "build", "dev")], "workspace_members": ["waffled", "waffle-client"], "resolve": {"nodes": [
            {"id": "waffled", "deps": [{"pkg": name, "dep_kinds": [{"kind": kind}]} for name, kind in (("normal", None), ("build", "build"), ("dev", "dev"))]},
            *({"id": name, "deps": []} for name in ("waffle-client", "normal", "build", "dev")),
        ]}}
        self.assertEqual([p["name"] for p in package.binary_dependencies(metadata)], ["build", "normal"])

    def test_stage_refuses_nonempty_directory_before_modifying_it(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(package.sys, "platform", "linux"):
            root = Path(directory).resolve()
            marker = root / "user-file"
            marker.write_text("keep")
            with self.assertRaisesRegex(package.PackageError, "must be empty"):
                package.stage(root)
            self.assertEqual(marker.read_text(), "keep")
            self.assertEqual(list(root.iterdir()), [marker])

    def test_stage_refuses_system_or_relative_destinations(self):
        with patch.object(package.sys, "platform", "linux"):
            for destination in (Path("/"), Path("/usr"), Path("relative")):
                with self.assertRaises(package.PackageError):
                    package.stage(destination)

    def test_unreviewed_license_fails_before_copying_notices(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(package, "LICENSE_DIRECTORY", Path(directory) / "licenses"):
            dependency = {"name": "surprise", "version": "1", "license": "GPL-3.0-only"}
            with patch.object(package.subprocess, "run") as run, patch.object(package.subprocess, "check_output", return_value="rustc test"), patch.object(package, "binary_dependencies", return_value=[dependency]):
                run.return_value.stdout = b"{}"
                with self.assertRaisesRegex(package.PackageError, "new license expression"):
                    package.licenses()

    def test_compound_unicode_license_retains_required_text_license(self):
        self.assertEqual(package.LICENSE_CHOICES["(MIT OR Apache-2.0) AND Unicode-3.0"], ["MIT", "Unicode-3.0"])
        self.assertEqual(package.LICENSE_CHOICES["Unlicense OR MIT"], ["MIT"])

    def test_bundle_excludes_env_files_logs_and_build_cache(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "source"
            root.mkdir()
            for name in ("Cargo.toml", "Cargo.lock", "LICENSE", "NOTICE", "README.md", ".editorconfig"):
                (root / name).write_text((package.ROOT / name).read_text(encoding="utf-8"), encoding="utf-8")
            (root / "packaging/arch").mkdir(parents=True)
            (root / "packaging/arch/PKGBUILD.in").write_text("pkgver=@VERSION@\nsha256sums=('@SOURCE_SHA256@')\n")
            (root / "scripts").mkdir()
            (root / "scripts/.env").write_text("secret")
            (root / "scripts/session.log").write_text("private")
            (root / "scripts/.env.toml").write_text("secret")
            (root / "scripts/__pycache__").mkdir()
            (root / "scripts/__pycache__/cache.py").write_text("private")
            (root / "scripts/target").mkdir()
            (root / "scripts/target/generated.rs").write_text("private")
            with patch.object(package, "ROOT", root):
                archive = package.prepare(Path(directory) / "output")
            with tarfile.open(archive) as tar:
                self.assertFalse(any("scripts/" in name for name in tar.getnames()))

    def test_cached_inventory_detects_notice_tampering(self):
        with tempfile.TemporaryDirectory() as directory:
            # Windows runners can expose a short (8.3) temporary path.
            base = Path(directory).resolve(strict=True)
            digest = hashlib.sha256(b"{}rustc test").hexdigest()
            destination = base / digest
            destination.mkdir()
            (destination / "README.txt").write_text("Test dependency notices", encoding="utf-8")
            (destination / "notice.txt").write_bytes(b"original")
            (destination / "inventory.json").write_text(json.dumps({"packages": [], "rust_standard_library": {"files": [{"path": "notice.txt", "sha256": hashlib.sha256(b"original").hexdigest()}]}}))
            with patch.object(package, "LICENSE_DIRECTORY", base), patch.object(package.subprocess, "run") as run, patch.object(package.subprocess, "check_output", return_value="rustc test"), patch.object(package, "binary_dependencies", return_value=[]):
                run.return_value.stdout = b"{}"
                self.assertEqual(package.licenses(), destination)
                (destination / "notice.txt").write_bytes(b"modified")
                with self.assertRaisesRegex(package.PackageError, "failed verification"):
                    package.licenses()


if __name__ == "__main__":
    unittest.main()
