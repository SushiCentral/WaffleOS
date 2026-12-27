# SPDX-License-Identifier: Apache-2.0
"""Validate the synthetic package set without invoking pacman or using a key."""
import hashlib
import io
from pathlib import Path
import sys
import tarfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import vm_upgrade_packages as packages
import validate_authorized_upgrade_guest as guest
import validate_upgrade_dependencies as dependency
import validate_upgrade_failures as failures


class SignedFixtureTests(unittest.TestCase):
    def test_package_database_dependencies_and_payloads_match(self):
        for name, version, expected in (
            (packages.PACKAGE, "2.0-1", []),
            (packages.PACKAGE, "3.0-1", [("depend", "DEPENDS", "waffle-runtime-legacy>=1.0-1")]),
            (packages.PACKAGE, "4.0-1", [("depend", "DEPENDS", "waffle-runtime-current>=1.0-1")]),
            (packages.OLD, "1.0-1", []),
            (packages.NEW, "1.0-1", [("replaces", "REPLACES", packages.OLD),
                                     ("conflict", "CONFLICTS", packages.OLD)]),
        ):
            with self.subTest(name=name, version=version):
                data = b"fixture"
                archive = packages.package_tar(name, version, data)
                digest = hashlib.sha256(archive).hexdigest()
                desc = packages.description(name, version, len(archive), digest, len(data), b"placeholder")
                with tarfile.open(fileobj=io.BytesIO(archive)) as stream:
                    info = stream.extractfile(".PKGINFO").read().decode("ascii")
                    self.assertEqual(stream.extractfile(packages.payload_path(name)).read(), data)
                    self.assertEqual(stream.getnames(), [".PKGINFO", "usr", "usr/share",
                                                        packages.PACKAGE_DIR, packages.payload_path(name)])
                self.assertIn(f"pkgname = {name}\n", info)
                self.assertIn(f"%NAME%\n{name}\n\n".encode(), desc)
                self.assertIn(f"%SHA256SUM%\n{digest}\n\n".encode(), desc)
                self.assertEqual(packages.relationships(name, version), expected)
                for key, field, value in expected:
                    self.assertIn(f"{key} = {value}\n", info)
                    self.assertIn(f"%{field}%\n{value}\n\n".encode(), desc)

    def test_database_entries_are_specific_to_the_selected_version(self):
        for version, runtime in [("3.0-1", packages.OLD), ("4.0-1", packages.NEW)]:
            raw = packages.database_tar(version, b"app", b"runtime")
            with tarfile.open(fileobj=io.BytesIO(raw)) as database:
                names = [f"{packages.PACKAGE}-{version}/desc", f"{runtime}-1.0-1/desc"]
                self.assertEqual(database.getnames(), names)
                self.assertEqual(database.extractfile(names[1]).read(), b"runtime")
            with tarfile.open(fileobj=io.BytesIO(packages.database_tar(version, b"app"))) as missing:
                self.assertEqual(missing.getnames(), names[:1])

    def test_replacement_review_requires_removal_both_digests_and_both_additions(self):
        digest = "a" * 64
        value = packages.expected_plan("4.0-1", digest, b"signed runtime")
        runtime_digest = hashlib.sha256(b"signed runtime").hexdigest()
        self.assertEqual(value.decode().splitlines(), [
            "add\twaffle-runtime-current\t\t1.0-1\twaffle-fixture",
            "add\twaffle-upgrade-fixture\t3.0-1\t4.0-1\twaffle-fixture",
            "remove\twaffle-runtime-legacy\t1.0-1",
            "replace\twaffle-runtime-legacy\twaffle-runtime-current",
            f"sha256\twaffle-runtime-current\t{runtime_digest}",
            f"sha256\twaffle-upgrade-fixture\t{digest}",
        ])
        self.assertTrue(value.endswith(b"\n"))

    def test_unexpected_names_and_versions_cannot_form_paths(self):
        for name, version in [("../tmp", "1.0-1"), (packages.NEW, "../x"),
                              (packages.OLD, "3.0-1"), (packages.PACKAGE, "other")]:
            with self.assertRaises(ValueError):
                packages.package_tar(name, version, b"data")
            with self.assertRaises(ValueError):
                packages.archive_name(name, version)
        with self.assertRaises(ValueError):
            packages.payload_path("/root")
        with self.assertRaises(ValueError):
            packages.expected_plan("3.0-1", "a" * 64, b"")

    def test_failure_cases_refuse_unknown_or_unbounded_inputs_before_mounting(self):
        with patch.object(guest, "require_guest"), patch.object(guest, "checked_helper") as helper, \
                patch.object(failures, "mount_shadow") as mount:
            for case, approval in (("other", b"review"), ("no-space", b""),
                                   ("file-conflict", b"x" * (guest.MAX_OUTPUT + 1))):
                with self.subTest(case=case), self.assertRaises(guest.ValidationError):
                    failures.child(case, approval)
            helper.assert_not_called()
            mount.assert_not_called()

    def test_failure_rehearsal_requires_guest_before_access_to_any_directory(self):
        with patch.object(guest, "require_guest", side_effect=guest.ValidationError("host")), \
                patch.object(Path, "lstat") as metadata, patch.object(Path, "mkdir") as mkdir, \
                patch.object(guest, "run") as command, patch.object(guest, "snapshot") as snapshot:
            for action in (failures.mount_shadow, lambda: failures.rehearse(b"review"),
                           lambda: failures.child("no-space", b"review")):
                with self.assertRaisesRegex(guest.ValidationError, "host"):
                    action()
            metadata.assert_not_called()
            mkdir.assert_not_called()
            command.assert_not_called()
            snapshot.assert_not_called()

    def test_mount_rehearsal_refuses_unchanged_namespace(self):
        with patch.object(guest, "require_guest"), \
                patch.object(Path, "lstat") as metadata, patch.object(Path, "resolve", return_value=failures.SHADOW), \
                patch.object(failures.os.path, "ismount", return_value=False), patch.object(Path, "iterdir", return_value=[]), \
                patch.object(failures.os, "stat") as directory, patch.object(failures.os, "CLONE_NEWNS", 1, create=True), \
                patch.object(failures.os, "unshare", create=True) as unshare, patch.object(guest, "run") as command:
            metadata.return_value.st_uid = 0
            metadata.return_value.st_mode = 0o040755
            directory.return_value.st_ino = 42
            with self.assertRaisesRegex(guest.ValidationError, "namespace"):
                failures.mount_shadow()
            unshare.assert_called_once_with(1)
            command.assert_not_called()

    def test_scope_is_checked_before_reading_or_changing_packages(self):
        with patch.object(guest, "require_guest", side_effect=guest.ValidationError("host")), \
                patch.object(guest, "run") as run, patch.object(guest, "runtime_archive") as archive:
            with self.assertRaisesRegex(guest.ValidationError, "host"):
                dependency.prepare(guest, Path("helper"), "3.0-1", ())
            with self.assertRaisesRegex(guest.ValidationError, "host"):
                dependency.verify(guest, "4.0-1")
            run.assert_not_called()
            archive.assert_not_called()


if __name__ == "__main__":
    unittest.main()
