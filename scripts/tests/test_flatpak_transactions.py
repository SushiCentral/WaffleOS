# SPDX-License-Identifier: Apache-2.0
"""Portable safety checks for the disposable per-user Flatpak workflow."""
from pathlib import Path
from types import SimpleNamespace
import json
import tempfile
import os
import sys
import stat
import struct
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import flatpak_vm as worker
import flatpak_vm_http as transport
import validate_flatpak_guest as guest
import validate_flatpak_container as container
import validate_system as vm
import validate_flatpak_reads as readers
import flatpak_vm_fixture as fixture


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

    def test_peer_probes_fail_closed_and_require_both_identities(self):
        directory = SimpleNamespace(st_mode=stat.S_IFDIR | 0o700, st_uid=10001)
        endpoint = SimpleNamespace(st_mode=stat.S_IFSOCK | 0o600, st_uid=10001)
        for code, uid, reply, valid in [(0, 10001, b"", True), (1, 10001, b"", False),
                                        (0, 10002, b"", False), (0, 10001, b"x", False)]:
            with self.subTest(code=code, uid=uid, reply=reply), \
                    patch.object(Path, "resolve", return_value=guest.SOCKET), \
                    patch.object(Path, "lstat", side_effect=[directory, directory, endpoint]), \
                    patch.object(guest.os, "getuid", create=True, return_value=0), \
                    patch.object(guest.os, "geteuid", create=True, return_value=0), \
                    patch.object(vm, "command", return_value=SimpleNamespace(
                        returncode=code, stdout=b"", stderr=b"")) as probe, \
                    patch.object(guest.socket, "AF_UNIX", create=True, new=1), \
                    patch.object(guest.socket, "SO_PEERCRED", create=True, new=17), \
                    patch.object(guest.socket, "socket") as socket:
                stream = socket.return_value.__enter__.return_value
                stream.getsockopt.return_value = struct.pack("iII", 50, uid, 10001)
                stream.recv.return_value = reply
                if valid:
                    self.assertEqual(guest.check_peers(), {
                        "other_user": "filesystem_denied", "root": "connection_closed_before_request"})
                else:
                    with self.assertRaises(vm.native.ValidationError):
                        guest.check_peers()
                self.assertEqual(probe.call_args.kwargs["user"], 10002)
                self.assertEqual(probe.call_args.kwargs["group"], 10002)
                self.assertEqual(probe.call_args.kwargs["extra_groups"], [])
                if code:
                    socket.assert_not_called()
                stream.sendall.assert_not_called()

    def test_relaxed_socket_mode_stops_before_any_probe(self):
        directory = SimpleNamespace(st_mode=stat.S_IFDIR | 0o700, st_uid=10001)
        endpoint = SimpleNamespace(st_mode=stat.S_IFSOCK | 0o666, st_uid=10001)
        with patch.object(Path, "resolve", return_value=guest.SOCKET), \
                patch.object(Path, "lstat", side_effect=[directory, directory, endpoint]), \
                patch.object(vm, "command") as command:
            with self.assertRaises(vm.native.ValidationError):
                guest.check_peers()
            command.assert_not_called()

    def test_outer_refuses_mixed_guest_modes(self):
        with patch.object(vm, "require_container"), patch.object(vm, "command") as run:
            for arguments in ({"backend_cgroup": True}, {"authorized_upgrade": True},
                              {"upgrade": Path("package.pkg.tar.zst")}):
                with self.assertRaises(vm.native.ValidationError):
                    vm.outer(None, flatpak_transactions=True, **arguments)
            with self.assertRaises(vm.native.ValidationError):
                vm.outer(Path("package.pkg.tar.zst"), flatpak_transactions=True)
            run.assert_not_called()

    def test_packaged_reads_reject_incompatible_modes_before_provisioning(self):
        with patch.object(vm, "require_container"), patch.object(vm, "command") as run:
            for mode in ("authorized_upgrade", "polkit_upgrade", "flatpak_transactions", "backend_cgroup"):
                with self.subTest(mode=mode), self.assertRaises(vm.native.ValidationError):
                    vm.outer(Path("package.pkg.tar.zst"), flatpak_reads=True, **{mode: True})
            with self.assertRaises(vm.native.ValidationError):
                vm.outer(None, flatpak_reads=True)
            run.assert_not_called()

    def test_packaged_reads_require_guest_and_both_markers_before_any_changes(self):
        for marker in ("", "waffle.flatpak-test=1", "waffle.flatpak-reads=1"):
            with self.subTest(marker=marker), patch.object(vm, "require_guest"), \
                    patch.object(Path, "read_text", return_value=marker), patch.object(vm, "command") as run:
                with self.assertRaises(vm.native.ValidationError):
                    vm.guest(flatpak_reads=True)
                run.assert_not_called()
        with patch.object(Path, "read_text", return_value="waffle.flatpak-test=1"), \
                patch.object(fixture, "Adapter") as adapter, patch.object(fixture, "run") as run:
            with self.assertRaises(worker.Refusal):
                fixture.prepare_read_fixture()
            adapter.assert_not_called()
            run.assert_not_called()

    def test_packaged_reads_refuse_existing_installation(self):
        with patch.object(Path, "read_text", return_value="waffle.flatpak-reads=1"), \
                patch.object(fixture, "Adapter") as adapter, patch.object(fixture, "run") as run:
            adapter.return_value.snapshot.return_value = ("", "", {worker.APP: {}})
            with self.assertRaises(worker.Refusal):
                fixture.prepare_read_fixture()
            run.assert_not_called()

    def test_system_fixture_checks_guest_and_empty_installation_before_setup(self):
        with patch.object(readers, "require_markers", side_effect=vm.native.ValidationError("marker")), \
                patch.object(readers, "flatpak") as query, patch.object(fixture, "export_signed") as sign:
            with self.assertRaisesRegex(vm.native.ValidationError, "marker"):
                readers.seed_system()
            query.assert_not_called()
            sign.assert_not_called()
        for interfaces, output in (([(1, "lo"), (2, "eth0")], []),
                                   ([(1, "lo")], ["remote"]),
                                   ([(1, "lo")], ["", worker.RUNTIME])):
            with self.subTest(output=output), patch.object(readers, "require_markers"), \
                    patch.object(readers.socket, "if_nameindex", return_value=interfaces), \
                    patch.object(Path, "exists", return_value=False), \
                    patch.object(readers, "flatpak", side_effect=output), \
                    patch.object(Path, "mkdir") as mkdir, patch.object(fixture, "export_signed") as sign:
                with self.assertRaises(vm.native.ValidationError):
                    readers.seed_system()
                mkdir.assert_not_called()
                sign.assert_not_called()

    def test_scope_fixtures_reject_any_shared_commit(self):
        user = ("a" * 64, "b" * 64)
        with patch.object(readers, "require_markers"), patch.object(vm, "user_command"), \
                patch.object(readers, "native_commits", side_effect=[
                    user, ("d" * 64, "e" * 64), ("f" * 64, "0" * 64), (user[1], "c" * 64)]), \
                patch.object(readers, "configure"), patch.object(readers, "check_system_scope"), \
                patch.object(readers, "seed_system"), patch.object(readers, "check_installed_scope") as check, \
                patch("builtins.print"):
            with self.assertRaisesRegex(vm.native.ValidationError, "distinct"):
                readers.run()
            check.assert_not_called()

    def test_catalog_isolation_requires_empty_system_inventory_and_explicit_failure(self):
        empty = {"results": {"total": 0, "packages": [], "failures": []}}
        error = {"outcome": {"status": "error", "error": {"code": "backend_failure"}}}
        local = {"type": "flatpak_runtime_apps",
                 "results": {"id": worker.RUNTIME[8:], "scope": "system", "apps": [], "truncated": False}}
        with patch.object(vm, "user_cli", return_value=empty) as cli, \
                patch.object(vm, "user_command", return_value=SimpleNamespace(
                    stdout=json.dumps(error), returncode=1)) as command:
            cli.side_effect = [empty, local]
            readers.check_system_scope()
            cli.side_effect = None
            cli.return_value = {"results": {**empty["results"], "packages": [{"scope": "user"}]}}
            with self.assertRaises(vm.native.ValidationError):
                readers.check_system_scope()
            cli.return_value = empty
            command.return_value.returncode = 0
            cli.side_effect = [empty, local]
            with self.assertRaises(vm.native.ValidationError):
                readers.check_system_scope()
            cli.side_effect = [empty, local]
            command.return_value.returncode = 1
            error["outcome"]["error"]["code"] = "backend_timeout"
            command.return_value.stdout = json.dumps(error)
            with self.assertRaises(vm.native.ValidationError):
                readers.check_system_scope()

    def test_intent_is_exact_and_user_scoped(self):
        intent = worker.request("install")
        worker.validate(intent)
        for key, value in (("remote", "other"), ("id", "../../wrong"), ("action", "sync"),
                           ("scope", "system"), ("source", "system"), ("uid", 0)):
            with self.subTest(key=key), self.assertRaises(worker.Refusal):
                worker.validate({**intent, key: value})

    def test_http_repository_rejects_private_data_and_traversal(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            repo = root / "repo"
            (repo / "objects").mkdir(parents=True)
            obj = repo / "objects/abc.filez"
            obj.write_text("fixture")
            (root / "keys").write_text("private")
            (repo / "summary").write_text("ok")
            self.assertEqual(transport.public_path(repo, "/summary"), repo / "summary")
            self.assertEqual(transport.public_path(repo, "/objects/abc.filez"), obj)
            for target in ("/objects/../../keys", "/objects/%2e%2e/%2e%2e/keys", "/keys",
                           "/objects/..%5c..%5ckeys", "/objects", "/objects//abc.filez",
                           "/journal/transactions.jsonl", "/summary%00.json"):
                with self.subTest(target=target):
                    self.assertIsNone(transport.public_path(repo, target))
            if os.name == "posix":
                (repo / "objects/linked").symlink_to(root / "keys")
                self.assertIsNone(transport.public_path(repo, "/objects/linked"))

    @unittest.skipUnless(os.name == "posix", "requires Linux file locking")
    def test_shared_writer_lock_rejects_contention_and_symlinks(self):
        # CI users own their temporary files. The isolated guest keeps its fixed UID.
        self.assertEqual(worker.FIXTURE_UID, 10001)
        with tempfile.TemporaryDirectory() as directory, patch.object(worker, "ROOT", Path(directory)), \
                patch.object(worker, "FIXTURE_UID", os.geteuid()):
            with worker.exclusive():
                with self.assertRaises(BlockingIOError), worker.exclusive():
                    self.fail("concurrent writer admitted")
            lock = Path(directory) / "writer.lock"
            with patch.object(worker, "FIXTURE_UID", os.geteuid() + 1):
                with self.assertRaisesRegex(worker.Refusal, "Unsafe writer lock"), worker.exclusive():
                    self.fail("lock owned by another user admitted")
            alias = lock.with_suffix(".alias")
            alias.hardlink_to(lock)
            with self.assertRaisesRegex(worker.Refusal, "Unsafe writer lock"), worker.exclusive():
                self.fail("hard-linked lock admitted")
            alias.unlink()
            lock.rename(lock.with_suffix(".first"))
            lock.symlink_to(lock.with_suffix(".first"))
            with self.assertRaises(OSError), worker.exclusive():
                self.fail("symlink followed")

    def test_cached_deployment_matches_exact_update_except_a_warmed_download(self):
        change = {"action": "update", "reference": worker.APP, "remote": worker.REMOTE,
                  "from_commit": "1" * 64, "to_commit": "2" * 64, "download_bytes": 412000,
                  "permissions_before": ["Context.shared=ipc"],
                  "permissions_after": ["Context.shared=network"]}
        plan = {"intent": worker.request("update"), "basis": "c" * 64, "changes": [change]}
        cached = {**plan, "changes": [{**change, "download_bytes": 0}]}
        self.assertTrue(worker.cached_plan_matches(plan, plan))
        self.assertTrue(worker.cached_plan_matches(plan, cached))
        self.assertEqual(change["download_bytes"], 412000)
        for field, replacement in (("download_bytes", False), ("download_bytes", None),
                                   ("download_bytes", 1), ("download_bytes", -1), ("action", "install"),
                                   ("reference", worker.RUNTIME), ("remote", "someone-else"),
                                   ("from_commit", "3" * 64), ("to_commit", "4" * 64),
                                   ("permissions_before", []), ("permissions_after", [])):
            changed = {**cached, "changes": [{**cached["changes"][0], field: replacement}]}
            with self.subTest(field=field, value=replacement):
                self.assertFalse(worker.cached_plan_matches(plan, changed))
        for bad in ({"intent": worker.request("install")}, {"basis": "d" * 64},
                    {"changes": []}, {"changes": [change, change]}, {"other": "ignored"}):
            self.assertFalse(worker.cached_plan_matches(plan, {**cached, **bad}))

    def test_cached_install_must_cover_exactly_the_reviewed_refs(self):
        app = {"action": "install", "reference": worker.APP, "remote": worker.REMOTE,
               "from_commit": None, "to_commit": "a" * 64, "download_bytes": 512000,
               "permissions_after": ["Context.shared=network"], "permissions_before": []}
        runtime = {**app, "reference": worker.RUNTIME, "to_commit": "b" * 64, "download_bytes": 3000,
                   "permissions_after": []}
        plan = {"intent": worker.request("install"), "basis": "c" * 64, "changes": [app, runtime]}
        warm = {**app, "download_bytes": 0}
        for changes in ([warm, runtime], [warm, {**runtime, "download_bytes": 0}]):
            self.assertTrue(worker.cached_plan_matches(plan, {**plan, "changes": changes}))
        for changes in ([warm], [runtime, warm], [warm, warm], [warm, runtime, runtime],
                        [warm, {**runtime, "to_commit": "d" * 64}],
                        [warm, {**runtime, "download_bytes": 1}],
                        [warm, {**runtime, "download_bytes": False}],
                        [warm, {**runtime, "remote": "new"}],
                        [{**warm, "permissions_after": []}, runtime]):
            with self.subTest(changes=changes):
                self.assertFalse(worker.cached_plan_matches(plan, {**plan, "changes": changes}))
        repair = {**plan, "changes": [app]}
        self.assertTrue(worker.cached_plan_matches(repair, {**repair, "changes": [warm]}))

    def test_permission_review_distinguishes_types_and_sizes(self):
        self.assertNotEqual(worker.canonical({"download_bytes": 0}),
                            worker.canonical({"download_bytes": False}))
        self.assertNotEqual(worker.canonical({"download_bytes": 1}),
                            worker.canonical({"download_bytes": 1.0}))
        with self.assertRaises(ValueError):
            worker.canonical({"download_bytes": float("inf")})

    def test_permission_review_exposes_supported_files_and_bus_access(self):
        application = {"name": "org.example.WaffleTest", "runtime": worker.RUNTIME[8:],
                       "sdk": "org.example.Sdk/x86_64/1", "command": "waffle-test"}
        groups = {"Application": application, "Context": {"filesystems": ["xdg-download:ro"]},
                  "Session Bus Policy": {"org.freedesktop.Notifications": "talk"}}
        metadata = SimpleNamespace(
            get_groups=lambda: (list(groups), len(groups)),
            get_keys=lambda group: (list(groups[group]), len(groups[group])),
            get_value=lambda group, key: groups[group][key],
            get_string_list=lambda group, key: groups[group][key],
        )
        self.assertEqual(worker.permission_lines(metadata, worker.APP),
                         ["Context.filesystems=xdg-download:ro",
                          "Session Bus Policy.org.freedesktop.Notifications=talk"])
        for group, details in (
            ("Session Bus Policy", {"org.freedesktop.Notifications": "own"}),
            ("Session Bus Policy", {"org.freedesktop.*": "talk"}),
            ("Session Bus Policy", {"org.freedesktop.Notifications": "talk", "org.other.Test": "talk"}),
            ("Context", {"filesystems": ["xdg-download"]}),
            ("Context", {"filesystems": ["xdg-download:ro", "home"]}),
            ("Context", {"filesystems": ["xdg-download:ro", "xdg-download:ro"]}),
            ("System Bus Policy", {"org.freedesktop.Notifications": "talk"}),
        ):
            with self.subTest(details=details), patch.dict(groups, {group: details}):
                with self.assertRaises(worker.Refusal):
                    worker.permission_lines(metadata, worker.APP)
        with self.assertRaises(worker.Refusal):
            worker.permission_lines(metadata, worker.RUNTIME)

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
            "test signed_flatpak_lifecycle ... ",
            "signed_flatpak_lifecycle: BEGIN",
            *(f"phase: {name}" for name in guest.PHASES),
            *(f"Flatpak completed {n} operations, reported 0 bytes, served {b} bytes"
              for n, b in [(2, 400000), (1, 412345), (1, 0), (1, 0)]),
            "Flatpak payload refused by fixture",
            "live progress: event 4, operation 2, bytes 390000",
            "live progress: event 2, operation 1, bytes 10",
            "live progress: event 3, operation 1, bytes 391000",
            "live progress: event 3, operation 1, bytes 392000",
            "Flatpak staged 394000 bytes before override refusal",
            "Flatpak payload refused by fixture",
            "live progress: event 4, operation 2, bytes 1686",
            "Flatpak worker interrupted after runtime deployment",
            "live progress: event 6, operation 2, bytes 395678",
            "live progress: event 1, operation 1, bytes 0",
            "signed_flatpak_lifecycle: PASS",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
        ])
        parse = lambda body, code=0: guest.parse_result(SimpleNamespace(stdout=body, returncode=code))
        observations = parse(output)
        self.assertEqual(observations["operation_counts"], [2, 1, 1, 1])
        self.assertEqual(observations["live_progress"][-2]["transfer"], "partial_install")
        self.assertEqual(observations["live_progress"][-1]["transfer"], "repair")
        self.assertEqual(observations["repair"]["applied"], ["app"])
        self.assertTrue(observations["partial_install"]["blocked_after_restart"])
        for text in (output.replace("signed-install", "failed"),
                     output.replace("signed_flatpak_lifecycle: BEGIN", ""),
                     output.replace(": BEGIN", ": PASS"),
                     output.replace("... \nsigned_", "... signed_"),
                     output.replace("completed 2", "completed 1"),
                     output.replace("1 passed", "0 passed"), output.replace("served 400000", "served 0"),
                     output.replace("Flatpak payload refused by fixture", "", 1),
                     output.replace("phase: permission-override-refused", ""),
                     output.replace("phase: remote-change-refused", ""),
                     output.replace("phase: partial-inventory-verified", ""),
                     output.replace("phase: partial-install-quarantined", ""),
                     output.replace("phase: repair-requires-consent", ""),
                     output.replace("phase: missing-app-repaired", ""),
                     output.replace("phase: original-install-reconciled", ""),
                     output.replace("bytes 395678", "bytes 0"),
                     output.replace("served 0 bytes", "served 402468 bytes"),
                     output.replace("phase: failed-install-no-deployment", ""),
                     output.replace("phase: interrupted-after-runtime", ""),
                     output.replace("Flatpak worker interrupted after runtime deployment", ""),
                     output.replace("bytes 391000", "bytes 0"),
                     output.replace("staged 394000", "staged 0"),
                     output.replace("bytes 392000", "bytes 0"),
                     output.replace("phase: update-stopped-before-deployment", ""),
                     output.replace("event 4, operation 2, bytes 1686", ""),
                     output.replace("operation 2,", "operation 3,"), output * 2, output + "x" * 65536):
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


class ContainerTests(unittest.TestCase):
    def test_flatpak_executable_accepts_both_cargo_debug_layouts(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory).resolve() / "target/debug"
            name = "flatpak_vm-01abcdef23456789"
            for parent in ("deps", "build/waffle-transactions/01abcdef23456789/out"):
                path = target / parent / name
                path.parent.mkdir(parents=True)
                with self.assertRaises(vm.native.ValidationError):
                    container.check_test_executable(path, target)
                path.write_bytes(b"fixture")
                path.chmod(0o755)
                container.check_test_executable(path, target)
                if os.name == "posix":
                    path.chmod(0o644)
                    with self.assertRaises(vm.native.ValidationError):
                        container.check_test_executable(path, target)
                    path.unlink()
                    path.symlink_to(Path(__file__).resolve())
                    with self.assertRaises(vm.native.ValidationError):
                        container.check_test_executable(path, target)

    def test_flatpak_executable_rejects_wrong_crate_target_and_build_id(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory).resolve() / "target/debug"
            name = "flatpak_vm-01abcdef23456789"
            for rel in ("../deps/" + name, "deps/other-01abcdef23456789",
                        "build/other/01abcdef23456789/out/" + name,
                        "build/waffle-transactions/0000000000000000/out/" + name,
                        "deps/" + name + ".d"):
                path = target / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"fixture")
                path.chmod(0o755)
                with self.subTest(rel=rel), self.assertRaises(vm.native.ValidationError):
                    container.check_test_executable(path, target)

    def test_updates_require_exact_origin_scope_commit_and_identity(self):
        before, latest = "a" * 64, "b" * 64
        item = {"id": worker.APP[4:], "installed_commit_prefix": before[:12],
                "available_commit_prefix": latest[:12]}
        result = {"scope": "user", "remote": worker.REMOTE, "truncated": False, "packages": [item]}
        data = {"type": "flatpak_updates", "results": result}
        readers.verify_update(data, before, latest)
        for invalid in ({"remote": "wrong"}, {"scope": "system"}, {"truncated": True},
                        {"packages": []}, {"packages": [item, item]},
                        {"packages": [{**item, "id": "org.wrong.Test/x86_64/stable"}]},
                        {"packages": [{**item, "installed_commit_prefix": ""}]},
                        {"packages": [{**item, "available_commit_prefix": before[:12]}]}):
            with self.subTest(invalid=invalid), self.assertRaises(vm.native.ValidationError):
                readers.verify_update({**data, "results": {**result, **invalid}}, before, latest)
        with self.assertRaises(vm.native.ValidationError):
            readers.verify_update({**data, "type": "updates"}, before, latest)

    def test_comparison_requires_full_commits_with_matching_scope_and_identity(self):
        before, latest = "a" * 64, "b" * 64
        info = {"scope": "user", "remote": worker.REMOTE, "id": worker.APP[4:],
                "installed_commit": before, "available_commit": latest}
        data = {"type": "flatpak_update_info", "info": info}
        readers.verify_info(data, before, latest)
        for invalid in ({"remote": "wrong"}, {"scope": "system"}, {"id": worker.APP},
                        {"installed_commit": before[:12]}, {"available_commit": before}):
            with self.subTest(invalid=invalid), self.assertRaises(vm.native.ValidationError):
                readers.verify_info({**data, "info": {**info, **invalid}}, before, latest)

    def test_runtime_list_requires_the_selected_scope_and_exact_declarations(self):
        results = {"scope": "user", "id": worker.RUNTIME[8:], "apps": [worker.APP[4:]], "truncated": False}
        data = {"type": "flatpak_runtime_apps", "results": results}
        readers.verify_runtime_apps(data, "user", installed=True)
        for change in ({"apps": []}, {"scope": "system"}, {"truncated": True}, {"id": worker.APP[4:]}):
            with self.subTest(change=change), self.assertRaises(vm.native.ValidationError):
                readers.verify_runtime_apps({**data, "results": {**results, **change}}, "user", installed=True)

    def test_runtime_and_app_update_results_cannot_be_substituted(self):
        before, latest = "a" * 64, "b" * 64
        item = {"id": worker.RUNTIME[8:], "installed_commit_prefix": before[:12],
                "available_commit_prefix": latest[:12]}
        data = {"type": "flatpak_runtime_updates",
                "results": {"remote": worker.REMOTE, "scope": "system", "packages": [item], "truncated": False}}
        info = {"type": "flatpak_runtime_update_info",
                "info": {"remote": worker.REMOTE, "scope": "system", "id": worker.RUNTIME[8:],
                         "installed_commit": before, "available_commit": latest}}
        for check, response in ((readers.verify_update, data), (readers.verify_info, info)):
            check(response, before, latest, "system", runtime=True)
            with self.assertRaises(vm.native.ValidationError):
                check(response, before, latest, "system")
            with self.assertRaises(vm.native.ValidationError):
                check(response, before, latest, runtime=True)
            with self.assertRaises(vm.native.ValidationError):
                check({**response, "type": response["type"].replace("_runtime", "")},
                      before, latest, "system", runtime=True)
        item["id"] = worker.APP[4:]
        info["info"]["id"] = worker.APP[4:]
        for check, response in ((readers.verify_update, data), (readers.verify_info, info)):
            with self.assertRaises(vm.native.ValidationError):
                check(response, before, latest, "system", runtime=True)

    def test_cache_consent_never_enables_transaction_work(self):
        for enabled in ("", "true", "yes", "0", "10"):
            with patch.object(container.sys, "platform", "linux"), \
                    patch.object(Path, "is_file", return_value=True), \
                    patch.dict(os.environ, {"WAFFLE_DISPOSABLE_FLATPAK_TESTS": "1",
                                           "WAFFLE_FLATPAK_TRANSACTION_TESTS": enabled}), \
                    patch.object(worker, "boundary") as boundary, \
                    patch.object(vm, "command") as command:
                with self.assertRaisesRegex(vm.native.ValidationError, "consent"):
                    container.preflight()
                boundary.assert_not_called()
                command.assert_not_called()

    def test_refuses_reuse_privileges_or_missing_container(self):
        for exists, reused, status in (
            (False, False, ""), (True, True, ""), (True, False, ""),
            (True, False, "NoNewPrivs:\t0\nCapEff:\t0000000000000000"),
            (True, False, "NoNewPrivs:\t1\nCapEff:\t0000000000000001"),
        ):
            with patch.object(container.sys, "platform", "linux"), \
                    patch.object(Path, "is_file", return_value=exists), \
                    patch.dict(os.environ, {"WAFFLE_FLATPAK_TRANSACTION_TESTS": "1"}), \
                    patch.object(worker, "boundary"), patch.object(os.path, "lexists", return_value=reused), \
                    patch.object(Path, "read_text", return_value=status), \
                    patch.object(vm.native, "preflight") as arch:
                with self.assertRaises(vm.native.ValidationError):
                    container.preflight()
                arch.assert_not_called()

    def test_evidence_directory_must_be_available_before_fixture_setup(self):
        with patch.object(container, "preflight"), \
                patch.object(Path, "mkdir", side_effect=PermissionError), \
                patch.object(container, "run") as run, patch.object(sys, "stderr"):
            self.assertEqual(container.main(), 1)
            run.assert_not_called()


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
        self.assertEqual(worker.inspect_changes(self.plan, self.trust, self.before), [
            {"reference": worker.APP, "effect": "unchanged"},
            {"reference": worker.RUNTIME, "effect": "applied"},
        ])
        self.assertIsNone(worker.inspect_changes(self.plan, "different", self.before))
        self.assertIsNone(worker.inspect_changes(self.plan, self.trust, {**self.before, "extra": self.app}))
        self.assertIsNone(worker.inspect_changes(self.plan, self.trust, {worker.RUNTIME: ["d" * 64, []]}))
        self.assertIsNone(worker.inspect_changes(self.plan, self.trust, {worker.RUNTIME: None}))
        self.assertIsNone(worker.compare(self.plan, self.trust, self.before))
        self.assertEqual(worker.compare(self.plan, self.trust, {}), "unchanged")
        self.assertEqual(worker.compare(self.plan, self.trust, self.after), "applied")

    def test_repair_requires_only_the_approved_runtime_and_unchanged_trust(self):
        change = {"action": "install", "remote": worker.REMOTE, "from_commit": None,
                  "permissions_before": []}
        app = {**change, "reference": worker.APP, "to_commit": self.app[0],
               "permissions_after": self.app[1]}
        runtime = {**change, "reference": worker.RUNTIME, "to_commit": self.runtime[0],
                   "permissions_after": []}
        plan = {"intent": worker.request("install"), "basis": worker.sha([self.trust, {}]),
                "changes": [app, runtime]}
        self.assertTrue(worker.repairable(plan, self.trust, self.before))
        self.assertFalse(worker.repairable(plan, "changed", self.before))
        for installed in ({}, self.after, {worker.APP: self.app}, {**self.before, "extra": self.app},
                          {worker.RUNTIME: ["a" * 64, []]}, {worker.RUNTIME: [self.runtime[0], ["ipc"]]}):
            self.assertFalse(worker.repairable(plan, self.trust, installed))
        for modified in ({**plan, "intent": worker.request("update")},
                         {**plan, "changes": [app]},
                         {**plan, "changes": [runtime, app]},
                         {**plan, "changes": [app, {**runtime, "remote": "other"}]},
                         {**plan, "changes": [{**app, "action": "remove"}, runtime]}):
            self.assertFalse(worker.repairable(modified, self.trust, self.before))

    def test_unexpected_permissions_duplicate_or_empty_review_hide_inspection(self):
        for current in ({**self.after, worker.APP: [self.app[0], ["Context.shared=network"]]},
                        {**self.after, worker.RUNTIME: ["d" * 64, []]}):
            self.assertIsNone(worker.inspect_changes(self.plan, self.trust, current))
        for changes in ([], self.plan["changes"] * 2):
            self.assertIsNone(worker.inspect_changes({**self.plan, "changes": changes},
                                                      self.trust, self.after))


if __name__ == "__main__":
    unittest.main()
