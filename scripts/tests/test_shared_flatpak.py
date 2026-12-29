# SPDX-License-Identifier: Apache-2.0
"""Guard the distinction between app declarations and deployed runtimes."""
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import flatpak_vm as worker
import flatpak_vm_fixture as fixture
import validate_flatpak_reads as readers


class SharedRuntimeTests(unittest.TestCase):
    APP = fixture.USER_APP[4:]
    RUNTIME = fixture.SHARED_RUNTIME[8:]
    COMMITS = ("a" * 64, "b" * 64)

    def test_initial_export_uses_same_key_for_commits_and_public_key(self):
        fingerprint = "F" * 40
        def answer(*args):
            if "--list-keys" in args:
                return "fpr:::::::::" + fingerprint + ":\n"
            return "test public key" if "--export" in args else ""
        with tempfile.TemporaryDirectory() as directory, patch.object(fixture, "run", side_effect=answer) as run:
            root = Path(directory)
            fixture.export_signed("one", root)
            self.assertEqual((root / "fixture.asc").read_text(), "test public key")
            signed = [call.args for call in run.call_args_list if call.args[0] == "flatpak"]
            self.assertEqual(len(signed), 3)
            for command in signed:
                self.assertIn("--gpg-sign=" + fingerprint, command)
            self.assertEqual(run.call_args.args[-2:], ("--export", fingerprint))

    def test_guest_marker_precedes_build_or_repo_access(self):
        with patch.object(Path, "read_text", return_value="waffle.flatpak-test=1"), \
                patch.object(fixture, "run") as command, patch.object(Path, "mkdir") as mkdir:
            for system in (True, False):
                with self.assertRaises(worker.Refusal):
                    fixture.export_shared_ref(Path("unused"), system=system)
            command.assert_not_called()
            mkdir.assert_not_called()

    def observations(self):
        app, runtime = self.COMMITS
        return [self.APP + "\n" + worker.APP[4:], worker.RUNTIME[8:], worker.APP[4:],
                self.RUNTIME + "\n" + worker.RUNTIME[8:], self.RUNTIME,
                app, worker.REMOTE, app, runtime, worker.REMOTE, runtime]

    def test_native_inventory_proves_the_app_and_runtime_are_separate(self):
        with patch.object(readers, "flatpak", side_effect=self.observations()) as read:
            self.assertEqual(readers.shared_state(), self.COMMITS)
        self.assertEqual(read.call_args_list[4].args, ("user", "info", "--show-runtime", "--", fixture.USER_APP))
        self.assertEqual(read.call_args_list[-1].args, (
            "system", "remote-info", "--cached", "--show-commit", worker.REMOTE, fixture.SHARED_RUNTIME))

    def test_wrong_placement_or_identity_refused(self):
        for index, change in ((0, worker.APP[4:]), (1, worker.RUNTIME[8:] + "\n" + self.RUNTIME),
                              (2, self.APP), (3, worker.RUNTIME[8:]), (4, worker.RUNTIME[8:]),
                              (5, "a" * 12), (6, "other"), (7, "f" * 64), (9, "other"), (10, "e" * 64)):
            values = self.observations()
            values[index] = change
            with self.subTest(index=index), patch.object(readers, "flatpak", side_effect=values):
                with self.assertRaises(readers.native.ValidationError):
                    readers.shared_state()

    def declaration(self, scope):
        return {"type": "flatpak_runtime_apps", "results": {
            "id": self.RUNTIME, "scope": scope, "truncated": False,
            "apps": [self.APP] if scope == "user" else [],
        }}

    def test_user_declaration_must_not_leak_to_system_or_disappear(self):
        for scope in ("user", "system"):
            valid = self.declaration(scope)
            readers.verify_shared_declarations(valid, scope)
            other = "user" if scope == "system" else "system"
            for change in ({"scope": other}, {"apps": self.declaration(other)["results"]["apps"]},
                           {"id": worker.RUNTIME[8:]}, {"truncated": True}, {"apps": [self.APP, self.APP]}):
                with self.subTest(scope=scope, change=change), self.assertRaises(readers.native.ValidationError):
                    readers.verify_shared_declarations({**valid, "results": {**valid["results"], **change}}, scope)

    def test_each_scope_requires_a_successful_match_and_a_refused_opposite_lookup(self):
        error = {"outcome": {"status": "error", "error": {"code": "backend_failure"}}}
        rejected = SimpleNamespace(returncode=1, stdout=json.dumps(error))
        for scope in ("user", "system"):
            user = scope == "user"
            commit = self.COMMITS[0 if user else 1]
            info = {"type": "flatpak_update_info" if user else "flatpak_runtime_update_info", "info": {
                "id": self.APP if user else self.RUNTIME, "scope": scope, "remote": worker.REMOTE,
                "installed_commit": commit, "available_commit": commit}}
            for result in (rejected, SimpleNamespace(returncode=0, stdout="{}")):
                with self.subTest(scope=scope), \
                        patch.object(readers.vm, "user_cli", side_effect=[self.declaration(scope), info]) as cli, \
                        patch.object(readers.vm, "user_command", return_value=result) as other:
                    if result is rejected:
                        readers.check_shared_scope(scope, self.COMMITS)
                    else:
                        with self.assertRaises(readers.native.ValidationError):
                            readers.check_shared_scope(scope, self.COMMITS)
                    match = (self.APP,) if user else ("runtime", self.RUNTIME)
                    opposite = ("runtime", self.RUNTIME) if user else (self.APP,)
                    self.assertEqual(cli.call_args.args, ("update-info", "flatpak", *match))
                    other.assert_called_once_with("/usr/bin/waffle-client", "update-info", "flatpak",
                                                  *opposite, ok=False)
