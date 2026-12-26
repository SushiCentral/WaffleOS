# SPDX-License-Identifier: Apache-2.0
"""Portable safety checks for the disposable per-user Flatpak workflow."""
from pathlib import Path
from types import SimpleNamespace
import json
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import flatpak_vm as worker
import validate_flatpak_guest as guest
import validate_system as vm


class BoundaryTests(unittest.TestCase):
    def test_real_host_and_root_refused_before_access(self):
        for platform, uid in (("win32", 10001), ("linux", 0), ("linux", 1000)):
            with self.subTest(platform=platform, uid=uid), \
                    patch.object(worker.sys, "platform", platform), \
                    patch.object(worker.os, "getuid", return_value=uid, create=True), \
                    patch.object(worker.os, "geteuid", return_value=uid, create=True), \
                    patch.object(worker.socket, "if_nameindex") as interfaces:
                with self.assertRaises(worker.Refusal):
                    worker.boundary()
                interfaces.assert_not_called()

    def test_network_or_missing_marker_fails_before_setup(self):
        for interfaces in ([(1, "lo"), (2, "eth0")], [(1, "lo")]):
            with patch.object(worker.sys, "platform", "linux"), \
                    patch.object(worker.os, "getuid", return_value=10001, create=True), \
                    patch.object(worker.os, "geteuid", return_value=10001, create=True), \
                    patch.object(worker.socket, "if_nameindex", return_value=interfaces), \
                    patch.object(Path, "exists", return_value=False), \
                    patch.object(Path, "is_file", return_value=False), \
                    patch.object(Path, "read_text", return_value="waffle.validation=1"), \
                    patch.object(Path, "lstat") as inspect:
                with self.assertRaises(worker.Refusal):
                    worker.boundary()
                inspect.assert_not_called()

    def test_guest_missing_exact_marker_never_attempts_shutdown(self):
        with patch.object(vm, "require_guest"), \
                patch.object(Path, "read_text", return_value="waffle.flatpak-test=10"), \
                patch.object(vm.subprocess, "run") as run:
            with self.assertRaisesRegex(vm.native.ValidationError, "marker"):
                guest.guest()
            run.assert_not_called()

    def test_outer_refuses_mixed_guest_modes(self):
        with patch.object(vm, "require_container"), patch.object(vm, "command") as run:
            for arguments in ({"backend_cgroup": True}, {"authorized_upgrade": True},
                              {"upgrade": Path("package.pkg.tar.zst")}):
                with self.assertRaises(vm.native.ValidationError):
                    vm.outer(None, flatpak_transactions=True, **arguments)
            with self.assertRaises(vm.native.ValidationError):
                vm.outer(Path("package.pkg.tar.zst"), flatpak_transactions=True)
            run.assert_not_called()

    def test_intent_is_exact_and_user_scoped(self):
        intent = worker.request("install")
        worker.validate(intent)
        for key, value in (("remote", "other"), ("id", "../../wrong"), ("action", "sync"),
                           ("scope", "system"), ("source", "system"), ("uid", 0)):
            with self.subTest(key=key), self.assertRaises(worker.Refusal):
                worker.validate({**intent, key: value})

    def test_unsupported_metadata_is_not_hidden(self):
        entries = {"name": "org.example.WaffleTest", "runtime": worker.RUNTIME[8:],
                   "sdk": "org.example.Sdk/x86_64/1", "command": "waffle-test"}
        for groups, keys, values in (
            (["Application", "Session Bus Policy"], [], []),
            (["Application", "Context"], ["filesystems"], ["home"]),
            (["Application", "Context"], ["shared"], ["unknown"]),
            (["Application", "Context"], ["shared"], ["ipc", "ipc"]),
        ):
            metadata = SimpleNamespace(
                get_groups=lambda: (groups, len(groups)),
                get_keys=lambda group: (list(entries), len(entries)) if group == "Application" else (keys, len(keys)),
                get_value=lambda group, key: entries[key],
                get_string_list=lambda group, key: values,
            )
            with self.assertRaises(worker.Refusal):
                worker.permission_lines(metadata, worker.APP)

    def test_guest_evidence_requires_all_phases_and_correct_operation_counts(self):
        output = "\n".join([
            *(f"phase: {name}" for name in guest.PHASES),
            *(f"Flatpak completed {n} operations, reported 0 bytes" for n in [2, 1, 1]),
            "signed_flatpak_lifecycle: PASS",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
        ])
        parse = lambda body, code=0: guest.parse_result(SimpleNamespace(stdout=body, returncode=code))
        self.assertEqual(parse(output)["operation_counts"], [2, 1, 1])
        for text in (output.replace("signed-install", "failed"),
                     output.replace("completed 2", "completed 1"),
                     output.replace("1 passed", "0 passed"), output * 2, output + "x" * 65536):
            with self.assertRaises(vm.native.ValidationError):
                parse(text)
        with self.assertRaises(vm.native.ValidationError):
            parse(output, 1)

    def test_cargo_artifact_must_be_exact_integration_test(self):
        manifest = Path("crates/waffle-transactions/Cargo.toml").resolve()
        artifact = {
            "reason": "compiler-artifact", "manifest_path": str(manifest),
            "target": {"name": "flatpak_vm", "kind": ["test"], "test": True},
            "profile": {"test": True}, "executable": "target/debug/flatpak_vm",
        }
        def select():
            return vm.cargo_test_executable(json.dumps(artifact), manifest,
                                            target_name="flatpak_vm", target_kind="test")
        self.assertEqual(select(), Path(artifact["executable"]))
        artifact["target"]["kind"] = ["bin"]
        with self.assertRaises(vm.native.ValidationError):
            select()


class RecoveryTests(unittest.TestCase):
    def setUp(self):
        self.trust = "signed"
        self.runtime = ["b" * 64, []]
        self.app = ["c" * 64, ["Context.shared=ipc"]]
        self.before = {worker.RUNTIME: self.runtime}
        self.after = {worker.RUNTIME: self.runtime, worker.APP: self.app}
        self.plan = {"basis": worker.sha([self.trust, self.before]), "changes": [
            {"reference": worker.APP, "from_commit": None, "to_commit": self.app[0],
             "permissions_before": [], "permissions_after": self.app[1]}]}

    def test_only_complete_states_can_release_quarantine(self):
        self.assertEqual(worker.compare(self.plan, self.trust, self.before), "unchanged")
        self.assertEqual(worker.compare(self.plan, self.trust, self.after), "applied")
        self.assertIsNone(worker.compare(self.plan, "other", self.after))
        for installed in ({}, {worker.APP: self.app}, {**self.after, "extra": self.runtime},
                          {**self.after, worker.RUNTIME: ["f" * 64, []]},
                          {**self.after, worker.APP: [self.app[0], ["Context.shared=network"]]}):
            self.assertIsNone(worker.compare(self.plan, self.trust, installed))

    def test_partial_install_is_neither_success_nor_rollback(self):
        self.plan["basis"] = worker.sha([self.trust, {}])
        self.plan["changes"].append({
            "reference": worker.RUNTIME, "from_commit": None, "to_commit": self.runtime[0],
            "permissions_before": [], "permissions_after": []})
        self.assertIsNone(worker.compare(self.plan, self.trust, self.before))
        self.assertEqual(worker.compare(self.plan, self.trust, {}), "unchanged")
        self.assertEqual(worker.compare(self.plan, self.trust, self.after), "applied")


if __name__ == "__main__":
    unittest.main()
