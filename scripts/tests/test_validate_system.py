# SPDX-License-Identifier: Apache-2.0
"""Ensure the provisioning runner fails closed outside explicit disposable tests."""
import importlib.util
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
spec = importlib.util.spec_from_file_location("validate_system", Path(__file__).resolve().parents[1] / "validate_system.py")
validation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(validation)


class SystemRunnerSafetyTests(unittest.TestCase):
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
                validation.require_container()
            execute.assert_not_called()

    def test_authorized_upgrade_requires_separate_guest_marker(self):
        with patch.object(validation, "require_guest"), patch.object(validation.Path, "read_text", return_value="waffle.validation=1"), patch.object(validation.subprocess, "run") as execute:
            with self.assertRaisesRegex(validation.native.ValidationError, "Authorized-upgrade VM marker"):
                validation.authorized_upgrade_guest()
            execute.assert_not_called()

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
