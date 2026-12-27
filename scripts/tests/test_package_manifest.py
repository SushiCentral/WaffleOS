# SPDX-License-Identifier: Apache-2.0
"""Keep guest executables, policy and incidental files out of development archives."""
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import arch_package as package
import validate_package as checks


class PackageManifestTests(unittest.TestCase):
    @staticmethod
    def member(name, mode=0o644, kind=tarfile.REGTYPE):
        value = tarfile.TarInfo(name)
        value.mode, value.type = mode, kind
        return value

    def test_exact_layout_and_modes(self):
        seen = set()
        for name in checks.PACKAGE_FILES | {checks.THIRD_PARTY + "inventory.json"}:
            mode = 0o755 if name in checks.PROGRAMS else 0o644
            self.assertEqual(checks.checked_member(self.member(name, mode), seen), name)
        for name in ["usr", "usr/bin", "usr/lib/systemd/user", checks.THIRD_PARTY.rstrip("/")]:
            self.assertEqual(checks.checked_member(self.member(name + "/", 0o755, tarfile.DIRTYPE), seen), name)

    def test_unexpected_policies_privileged_code_and_path_aliases(self):
        seen = {"usr/bin/waffled"}
        for name in ("usr/bin/waffle-vm-upgrade", "usr/bin/wafflectl", "usr/bin/waffled",
                     "usr/lib/systemd/system/waffled.service", "usr/share/polkit-1/actions/waffle.policy",
                     "usr/share/dbus-1/system.d/waffle.conf", ".INSTALL", "usr/bin/../bin/waffle-client",
                     "/usr/bin/waffle-client", "usr//bin/waffle-client", "././usr/bin/waffle-client",
                     "usr/lib/systemd/user/waffled.service.d/override.conf"):
            for mode in (0o644, 0o755):
                with self.subTest(name=name), self.assertRaises(checks.validate_arch.ValidationError):
                    checks.checked_member(self.member(name, mode), seen)
        self.assertEqual(seen, {"usr/bin/waffled"})

    def test_links_permissions_and_unexpected_directory(self):
        for member in (self.member("usr/bin/waffled", 0o4755), self.member("usr/bin/waffled", 0o775),
                       self.member("usr/bin/waffled", 0o755, tarfile.SYMTYPE),
                       self.member(checks.THIRD_PARTY + "LICENSE", 0o755),
                       self.member("usr/lib/systemd/user/waffled.service", 0o666),
                       self.member("usr/share/polkit-1", 0o755, tarfile.DIRTYPE)):
            with self.assertRaises(checks.validate_arch.ValidationError):
                checks.checked_member(member, set())

    def test_reject_untracked_files_or_inventory_redirection(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            notice = base / "crates/demo-1/LICENSE"
            notice.parent.mkdir(parents=True)
            notice.write_bytes(b"license")
            entry = {"path": "crates/demo-1/LICENSE", "sha256": hashlib.sha256(b"license").hexdigest()}
            data = {"packages": [{"files": [entry]}], "rust_standard_library": {"files": []}}
            (base / "inventory.json").write_text(json.dumps(data))
            (base / "README.txt").write_text("notices")
            self.assertEqual(len(package.verified_notices(base, package.read_inventory(base))), 3)
            for invalid in ("../LICENSE", "C:/bad", "/absolute", "./crates/demo-1/LICENSE",
                            "crates//demo-1/LICENSE", "crates\\demo-1\\LICENSE", "inventory.json"):
                bad = package.read_inventory(base)
                bad["packages"][0]["files"][0]["path"] = invalid
                with self.assertRaises(package.PackageError):
                    package.verified_notices(base, bad)
            (base / "forgotten-file").write_text("not in the inventory")
            with self.assertRaisesRegex(package.PackageError, "Unlisted"):
                package.verified_notices(base, data)
