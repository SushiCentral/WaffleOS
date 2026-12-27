# SPDX-License-Identifier: Apache-2.0
"""Ensure the provisioning runner fails closed outside explicit disposable tests."""
import importlib.util
import json
from pathlib import Path
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
spec = importlib.util.spec_from_file_location("validate_system", Path(__file__).resolve().parents[1] / "validate_system.py")
validation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(validation)


class SystemRunnerSafetyTests(unittest.TestCase):
    def test_guest_memory_allows_only_the_bounded_sizes(self):
        with patch.dict(validation.os.environ, {}, clear=True):
            self.assertEqual(validation.guest_memory_mib(), 1024)
            for size in (512, 640, 768, 896, 1024):
                validation.os.environ["WAFFLE_TEST_VM_MEMORY_MIB"] = str(size)
                self.assertEqual(validation.guest_memory_mib(), size)

    def test_unknown_memory_setting_refused_before_provisioning(self):
        for value in ("0", "511", "513", "4096", "768M", "896 ", "1024 -smp 8"):
            with patch.object(validation, "require_container"), patch.object(validation.Path, "mkdir") as mkdir, \
                    patch.dict(validation.os.environ, {"WAFFLE_TEST_VM_MEMORY_MIB": value}):
                with self.assertRaisesRegex(validation.native.ValidationError, "memory"):
                    validation.outer(None, backend_cgroup=True)
                mkdir.assert_not_called()

    def test_delegation_accepts_only_the_exact_packaged_user_unit(self):
        group = "0::/user.slice/user-10001.slice/user@10001.service/app.slice/waffled.service\n"
        expected = Path("/sys/fs/cgroup/user.slice/user-10001.slice/user@10001.service/app.slice/waffled.service")
        self.assertEqual(validation.delegated_unit(group), expected)
        for wrong in ("0::/", group + group, group.replace("10001", "10002"),
                      group.replace("app.slice/", "../"), group.replace("app.slice/", "other.service/"),
                      group.replace("waffled.service", "waffled.service/child"),
                      group.replace("waffled.service", "other.service")):
            with self.assertRaises(validation.native.ValidationError):
                validation.delegated_unit(wrong)

    @staticmethod
    def health(api, version):
        return SimpleNamespace(returncode=0, stdout=json.dumps({
            "version": api, "outcome": {"status": "ok", "data": {"version": version}},
        }))

    def test_same_api_upgrade_does_not_require_new_client_refusal(self):
        old = self.health(1, "0.1.0")
        new = self.health(1, "0.1.1")
        with patch.object(validation, "user_command", side_effect=[old, new]), patch.object(
            validation, "wire_health"
        ), patch.object(validation, "unit") as restart, patch.object(validation, "wait_service"):
            report = validation.verify_upgrade_restart(Path("old"), "0.1.0", 1, "hash", {})
        restart.assert_called_once_with("restart", "waffled.service")
        self.assertFalse(report["cross_version_refusal_tested"])
        self.assertEqual(report["api_after"], 1)

    def test_api_upgrade_requires_refusals_and_checks_paged_inventory(self):
        refused = {"outcome": {"error": {"code": "unsupported_version"}}}
        accepted = {"outcome": {"status": "ok"}}
        failed = SimpleNamespace(returncode=1)
        new = self.health(2, "0.2.0")
        names = [f"pkg-{i:03}" for i in range(103)]
        query = SimpleNamespace(stdout="".join(f"{name} 1-1\n" for name in names), stderr="")

        def inventory(*args):
            offset = int(args[2]) if len(args) > 2 else 0
            return {"type": "installed", "results": {
                "packages": [{"name": name, "id": name, "version": "1-1", "origin": None,
                              "scope": "system", "source": "system"} for name in names[offset:offset + 100]],
                "total": 103, "offset": offset, "next_offset": 100 if offset == 0 else None, "failures": [],
            }}

        observed = {}
        with patch.object(validation, "user_command", side_effect=[failed, new, failed, query]) as run, patch.object(
            validation, "wire_health", side_effect=[refused, accepted, refused],
        ) as probe, patch.object(validation, "unit"), patch.object(
            validation, "wait_service"
        ), patch.object(validation, "user_cli", side_effect=inventory) as read:
            report = validation.verify_upgrade_restart(Path("old"), "0.1.1", 1, "hash", observed)
        self.assertEqual([entry.args[0] for entry in probe.call_args_list], [2, 2, 1])
        run.assert_called_with("/usr/bin/pacman", "-Q")
        self.assertEqual([call.args for call in read.call_args_list],
                         [("installed", "system"), ("installed", "system", "100")])
        self.assertTrue(report["cross_version_refusal_tested"])
        self.assertEqual(observed["upgraded_installed_inventory"], {
            "total": 103, "page_size": 100, "pages_checked": 2, "last_page_size": 3, "matched_pacman": True,
        })

    def test_guest_host_refusal_has_no_cleanup_or_process_side_effects(self):
        with patch.object(validation.sys, "platform", "win32"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaises(validation.native.ValidationError):
                validation.guest()
            execute.assert_not_called()

    def test_guest_missing_kernel_marker_never_calls_systemctl_or_pacman(self):
        with patch.object(validation.sys, "platform", "linux"), patch.object(validation.os, "geteuid", return_value=0, create=True), patch.object(validation.Path, "read_text", return_value="ordinary host boot"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "marker"):
                validation.guest()
            execute.assert_not_called()

    def test_host_provisioning_refused_before_any_command(self):
        with patch.object(validation.sys, "platform", "win32"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaises(validation.native.ValidationError):
                validation.outer(Path("untrusted.pkg.tar.zst"))
            execute.assert_not_called()

    def test_authorized_upgrade_requires_separate_guest_marker(self):
        with patch.object(validation, "require_guest"), patch.object(validation.Path, "read_text", return_value="waffle.validation=1"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "Authorized-upgrade VM marker"):
                validation.authorized_upgrade_guest()
            execute.assert_not_called()

    def test_authorized_upgrade_requires_signatures_cache_replacement_and_live_exclusion(self):
        common = {"verified_packages": 2, "native_database_check": "passed",
                  "missing_cache_refused": True, "partial_review_refused": True}
        good = {
            "signatures": {"database": "required", "package": "required",
                           "missing_and_mismatched_refused": True, "before_journal_and_progress": True},
            "cache_refusals_before_commit": ["PGPSIG", "CSIZE", "ISIZE", "ARCH", "missing-archive"],
            "dependency_install": {**common, "runtime": "waffle-runtime-legacy", "removed": None, "reviewed_rows": 4},
            "dependency_failures": ["signed-metadata-disagreement", "unsatisfied-requirement"],
            "isolated_failures": {
                "no-space": {"available_blocks": 0, "exit": 21, "progress_events": 0,
                             "journal_unchanged": True, "state_unchanged": True},
                "file-conflict": {"exit": 25, "events": ["commit_started", "recovery_required"],
                                  "journal": "failed", "database_and_files_preserved": True,
                                  "retry_blocked": True, "cli_exit": 5},
            },
            "runtime_replacement": {**common, "runtime": "waffle-runtime-current",
                                    "removed": "waffle-runtime-legacy", "reviewed_rows": 6},
            "live_commit_exclusion": {"existing_owner_alive": True, "same_lock_and_journal": True,
                                      "competing_request_exit": 25, "competing_progress_events": 0},
        }
        missing = [{key: value for key, value in good.items() if key != absent} for absent in good]
        invalid = [
            {**good, "signatures": {**good["signatures"], "database": "optional"}},
            {**good, "signatures": {**good["signatures"], "before_journal_and_progress": 1}},
            {**good, "cache_refusals_before_commit": good["cache_refusals_before_commit"][:-1]},
            {**good, "runtime_replacement": {**good["runtime_replacement"], "removed": None}},
            {**good, "isolated_failures": {**good["isolated_failures"], "no-space": {}}},
            {**good, "isolated_failures": {**good["isolated_failures"], "file-conflict": {
                **good["isolated_failures"]["file-conflict"], "retry_blocked": False}}},
            {**good, "live_commit_exclusion": {**good["live_commit_exclusion"], "competing_progress_events": False}},
        ]
        for evidence in [good, {}, *missing, *invalid]:
            expected = 0 if evidence is good else 1
            result = validation.subprocess.CompletedProcess(
                [], 0, stdout=json.dumps({"status": "passed", "observations": evidence}), stderr="")
            with self.subTest(evidence=evidence), patch.object(validation, "require_guest"), patch.object(
                validation.Path, "read_text", return_value="waffle.upgrade-test=1"
            ), patch.object(validation, "command", return_value=result), patch.object(
                validation.subprocess, "run"
            ) as poweroff, patch("builtins.print"):
                self.assertEqual(validation.authorized_upgrade_guest(), expected)
                poweroff.assert_called_once()

    def test_backend_cgroup_requires_exact_guest_marker_before_side_effects(self):
        with patch.object(validation, "require_guest"), patch.object(validation.Path, "read_text", return_value="waffle.validation=1 waffle.backend-cgroup=10"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "Backend-cgroup VM marker"):
                validation.backend_cgroup_guest()
            execute.assert_not_called()

    def test_cargo_test_executable_selects_unique_library_test_artifact(self):
        manifest = Path("/workspace/crates/waffle-package-engine/Cargo.toml")
        artifact = {
            "reason": "compiler-artifact",
            "manifest_path": str(manifest),
            "target": {"name": "waffle_package_engine", "kind": ["lib"], "test": True},
            "profile": {"test": True},
            "executable": "/tmp/cargo-target/debug/deps/waffle_package_engine-test",
        }
        dependency = {
            **artifact,
            "manifest_path": "/workspace/crates/waffle-core/Cargo.toml",
            "target": {"name": "waffle_core", "kind": ["lib"], "test": True},
            "executable": "/tmp/cargo-target/debug/deps/waffle_core-test",
        }
        output = "\n".join(json.dumps(message) for message in (dependency, artifact))
        self.assertEqual(
            validation.cargo_test_executable(output, manifest),
            Path(artifact["executable"]),
        )
        with self.assertRaisesRegex(validation.native.ValidationError, "exactly one"):
            validation.cargo_test_executable(
                "\n".join(json.dumps(message) for message in (artifact, artifact)),
                manifest,
            )

    def test_backend_cgroup_runs_only_the_exact_test_in_a_delegated_unit(self):
        result = validation.subprocess.CompletedProcess(
            args=[],
            returncode=0,
            stdout=(
                "delegated_cgroup_stops_detached_backend_descendants: PASS\n"
                "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                "37 filtered out; finished in 4.2s\n"
            ),
            stderr="",
        )
        with patch.object(validation, "require_guest"), patch.object(
            validation.Path, "read_text", return_value="waffle.backend-cgroup=1"
        ), patch.object(
            validation.Path,
            "lstat",
            return_value=SimpleNamespace(
                st_mode=validation.stat.S_IFREG | 0o755,
                st_uid=0,
                st_gid=0,
            ),
        ), patch.object(validation, "command", return_value=result) as execute, patch.object(
            validation.subprocess, "run"
        ) as poweroff, patch("builtins.print") as printed:
            self.assertEqual(validation.backend_cgroup_guest(), 0)

        argv = execute.call_args.args[0]
        self.assertEqual(argv[:4], ["systemd-run", "--wait", "--pipe", "--quiet"])
        self.assertIn("--uid=waffle", argv)
        self.assertIn("--property=Delegate=yes", argv)
        self.assertIn("--property=RuntimeMaxSec=120", argv)
        self.assertIn("--collect", argv)
        self.assertEqual(
            argv[-4:],
            [
                validation.BACKEND_CGROUP_TEST,
                "--ignored",
                "--exact",
                "--nocapture",
            ],
        )
        self.assertEqual(poweroff.call_args.args[0], ["systemctl", "poweroff"])
        report_line = printed.call_args.args[0]
        report = json.loads(report_line[len(validation.MARKER):])
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["observations"]["delegated_cgroup_test"]["status"], "passed")

    def test_missing_explicit_marker_refused(self):
        with patch.object(validation.sys, "platform", "linux"), patch.object(validation.os, "geteuid", return_value=0, create=True), patch.object(validation.Path, "is_file", return_value=True), patch.dict(validation.os.environ, {}, clear=True), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "marker"):
                validation.require_container()
            execute.assert_not_called()

    def test_docker_socket_is_forbidden(self):
        with patch.object(validation.sys, "platform", "linux"), patch.object(validation.os, "geteuid", return_value=0, create=True), patch.object(validation.Path, "is_file", return_value=True), patch.object(validation.Path, "exists", return_value=True), patch.dict(validation.os.environ, {"WAFFLE_DISPOSABLE_SYSTEM_TESTS": "1"}), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "socket"):
                validation.require_container()
            execute.assert_not_called()


if __name__ == "__main__":
    unittest.main()
