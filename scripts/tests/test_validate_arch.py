# SPDX-License-Identifier: Apache-2.0
"""Portable failure-safety tests, not evidence of native Arch behavior."""
import importlib.util
from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location("validate_arch", Path(__file__).resolve().parents[1] / "validate_arch.py")
validation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(validation)


class RunnerSafetyTests(unittest.TestCase):
    def test_pacman_updates_match_sorted_positive_fixture(self):
        pacman = Mock(
            returncode=0,
            stdout=b"zlib 1.3.1-1 -> 1.3.2-1 [ignored]\nbash 5.2.037-1 -> 5.2.037-2\n",
            stderr=b"",
        )
        with patch.object(validation.subprocess, "run", return_value=pacman) as execute:
            expected, status = validation.pacman_updates({})

        self.assertEqual(status, 0)
        self.assertEqual(
            expected,
            [
                {"name": "bash", "installed_version": "5.2.037-1", "available_version": "5.2.037-2", "ignored": False},
                {"name": "zlib", "installed_version": "1.3.1-1", "available_version": "1.3.2-1", "ignored": True},
            ],
        )
        response = {"type": "updates", "results": {"packages": expected, "truncated": False}}
        validation.compare_updates(response, expected)
        self.assertEqual(execute.call_args.args[0], ["/usr/bin/pacman", "-Qu"])
        self.assertEqual(execute.call_args.kwargs["env"]["LC_ALL"], "C")

    def test_pacman_updates_accept_clean_no_updates_exit_status(self):
        pacman = Mock(returncode=1, stdout=b"", stderr=b"")
        with patch.object(validation.subprocess, "run", return_value=pacman):
            expected, status = validation.pacman_updates({})

        self.assertEqual(expected, [])
        self.assertEqual(status, 1)
        validation.compare_updates(
            {"type": "updates", "results": {"packages": [], "truncated": False}},
            expected,
        )

    def test_pacman_updates_reject_missing_sync_database_diagnostic(self):
        pacman = Mock(
            returncode=1,
            stdout=b"",
            stderr=b"warning: database file for 'core' does not exist (use '-Sy' to download)\n",
        )
        with patch.object(validation.subprocess, "run", return_value=pacman):
            with self.assertRaisesRegex(validation.ValidationError, "diagnosed a problem"):
                validation.pacman_updates({})

    def test_updates_truncation_uses_750_item_cap(self):
        expected = [
            {"name": f"package-{index:04d}", "installed_version": "1", "available_version": "2", "ignored": False}
            for index in range(751)
        ]
        response = {
            "type": "updates",
            "results": {"packages": expected[:750], "truncated": True},
        }

        validation.compare_updates(response, expected)

    def test_non_linux_preflight_has_no_process_or_evidence_side_effects(self):
        with patch.object(validation.sys, "platform", "win32"), patch.object(validation.subprocess, "run") as execute, patch.object(validation.Path, "mkdir") as create:
            with self.assertRaisesRegex(validation.ValidationError, "requires Linux"):
                validation.preflight(None)
            execute.assert_not_called()
            create.assert_not_called()

    def test_root_is_refused_before_reading_os_or_running_tools(self):
        with patch.object(validation.sys, "platform", "linux"), patch.object(validation.os, "geteuid", return_value=0, create=True), patch.object(validation.Path, "read_text") as read, patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.ValidationError, "not root"):
                validation.preflight(None)
            read.assert_not_called()
            execute.assert_not_called()

    def test_failed_startup_terminates_and_reaps_child(self):
        process = Mock()
        process.poll.return_value = None
        process.wait.side_effect = [subprocess.TimeoutExpired("test daemon", 10), 0]
        with patch.object(validation, "start_daemon", return_value=process):
            with self.assertRaises(subprocess.TimeoutExpired):
                validation.expect_startup_refusal(Path("daemon"), Path("config"), {}, None)
        process.terminate.assert_called_once()
        self.assertEqual(process.wait.call_count, 2)

    def test_stubborn_child_is_killed_and_reaped_after_grace_period(self):
        process = Mock()
        process.poll.return_value = None
        process.wait.side_effect = [subprocess.TimeoutExpired("test daemon", 5), 0]
        validation.cleanup_daemon(process)
        process.terminate.assert_called_once()
        process.kill.assert_called_once()
        self.assertEqual(process.wait.call_count, 2)

    def test_occupied_runtime_refusal_never_kills_an_exited_child(self):
        process = Mock()
        process.wait.return_value = 1
        process.poll.return_value = 1
        with patch.object(validation, "start_daemon", return_value=process):
            validation.expect_startup_refusal(Path("daemon"), Path("config"), {}, None)
        process.terminate.assert_not_called()
        process.kill.assert_not_called()


if __name__ == "__main__":
    unittest.main()
