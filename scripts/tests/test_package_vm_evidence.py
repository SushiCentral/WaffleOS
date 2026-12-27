# SPDX-License-Identifier: Apache-2.0
"""Replay the offline upgrade observation and reject incomplete success records."""
import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import package_vm_evidence as evidence


class InstalledPackageEvidenceTests(unittest.TestCase):
    def setUp(self):
        fixture = ROOT / "docs/validation/system-vm-shared-runtime-2026-12-27.json"
        self.report = json.loads(fixture.read_text(encoding="utf-8"))
        self.data = self.report["observations"]
        self.inputs = {
            "package_hash": self.data["package_sha256"],
            "upgrade_hash": self.data["package_upgrade"]["sha256"],
            "flatpak_reads": True,
        }

    def check(self):
        return evidence.parse_report(json.dumps(self.report), **self.inputs)

    def refused(self):
        with self.assertRaises(evidence.native.ValidationError):
            self.check()

    def test_replayed_upgrade_and_same_api_upgrade(self):
        self.assertEqual(self.check(), self.report)
        self.data["package_upgrade"].update(api_before=2, cross_version_refusal_tested=False)
        for total, page_size, count, tail in ((4, 4, 1, 4), (100, 100, 1, 100), (200, 100, 2, 100)):
            self.data["upgraded_installed_inventory"] = {
                "total": total, "page_size": page_size, "pages_checked": count,
                "last_page_size": tail, "matched_pacman": True,
            }
            self.assertEqual(self.check(), self.report)

    def test_requires_independent_shared_runtime_evidence(self):
        reads = self.data["packaged_flatpak_updates"]
        report = reads.pop("shared_runtime")
        self.refused()
        for key, value in (("runtime_scope", "user"), ("app_scope", "system"),
                           ("user_declarations", True), ("system_declarations", 1),
                           ("opposite_lookups_refused", 1), ("commits_unchanged", False)):
            with self.subTest(key=key):
                reads["shared_runtime"] = {**report, key: value}
                self.refused()

    def test_first_page_alone_is_insufficient(self):
        self.data["upgraded_installed_inventory"] = {"total": 250, "page_size": 100}
        self.refused()

    def test_single_package_with_and_without_catalog_checks(self):
        self.inputs["upgrade_hash"] = None
        self.refused()
        self.data["package_upgrade"] = "not tested (no second version supplied)"
        del self.data["upgraded_installed_inventory"]
        self.assertEqual(self.check(), self.report)
        self.inputs["flatpak_reads"] = False
        self.refused()
        del self.data["packaged_flatpak_updates"]
        self.assertEqual(self.check(), self.report)

    def test_requires_checks_and_exact_archive_hashes(self):
        for key in ("package_hash", "upgrade_hash"):
            with self.subTest(key=key):
                original = self.inputs[key]
                self.inputs[key] = "0" * 64
                self.refused()
                self.inputs[key] = original
        for key in ("default_user_service_health", "delegated_reader", "real_other_user_and_root_denied",
                    "ordinary_uid_no_new_privileges_seccomp", "package_upgrade", "upgraded_installed_inventory",
                    "pacman_removal", "packaged_flatpak_updates"):
            with self.subTest(key=key):
                original = self.data.pop(key)
                self.refused()
                self.data[key] = original

    def test_rejects_ambiguous_or_inconsistent_success(self):
        for section, field, value in (
            ("packaged_flatpak_updates", "cross_kind_lookup", "accepted"),
            ("packaged_flatpak_updates", "commits_unchanged", 1),
            ("packaged_flatpak_updates", "distinct_commits", 10.0),
            ("packaged_flatpak_updates", "mutations_enabled", True),
            ("packaged_flatpak_updates", "cross_scope_lookup", "accepted"),
            ("delegated_reader", "direct_launcher", "allowed"),
            ("package_upgrade", "automatic_restart", 0),
            ("package_upgrade", "api_before", True),
            ("package_upgrade", "api_after", 1),
            ("package_upgrade", "cross_version_refusal_tested", False),
            ("package_upgrade", "to", self.data["package_upgrade"]["from"]),
            ("upgraded_installed_inventory", "total", True),
            ("upgraded_installed_inventory", "page_size", 99),
            ("upgraded_installed_inventory", "pages_checked", 2),
            ("upgraded_installed_inventory", "last_page_size", 49),
            ("upgraded_installed_inventory", "matched_pacman", 1),
        ):
            with self.subTest(section=section, field=field):
                original = self.data[section][field]
                self.data[section][field] = value
                self.refused()
                self.data[section][field] = original

    def test_duplicate_fields_and_invalid_header(self):
        for record in ('{"status":"failed",' + json.dumps(self.report)[1:],
                       '{"schema_version":1,"status":"failed","observations":{"n":1,"n":2}}',
                       'null', '{}'):
            with self.assertRaises(evidence.native.ValidationError):
                evidence.parse_report(record, **self.inputs)
        self.report["schema_version"] = True
        self.refused()

    def test_preserves_guest_failure_without_allowing_contradictory_success(self):
        self.report["error"] = "service failed"
        self.refused()
        self.report.update(status="failed", observations={})
        self.assertEqual(self.check(), self.report)
