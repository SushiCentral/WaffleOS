# SPDX-License-Identifier: Apache-2.0
"""Ensure fixture setup cannot accidentally run as ordinary host/root work."""
import importlib.util
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
spec = importlib.util.spec_from_file_location("validate_flatpak_fixture", Path(__file__).resolve().parents[1] / "validate_flatpak_fixture.py")
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class FixtureBoundaryTests(unittest.TestCase):
    def test_non_linux_refusal_precedes_work_or_commands(self):
        with patch.object(fixture.sys, "platform", "win32"), patch.object(fixture, "command") as execute, patch.object(fixture.Path, "mkdir") as create:
            with self.assertRaisesRegex(fixture.native.ValidationError, "requires Linux"):
                fixture.preflight()
            execute.assert_not_called()
            create.assert_not_called()

    def test_root_refusal_precedes_container_inspection(self):
        with patch.object(fixture.sys, "platform", "linux"), patch.object(fixture.os, "geteuid", return_value=0, create=True), patch.object(fixture.Path, "is_file") as inspect:
            with self.assertRaisesRegex(fixture.native.ValidationError, "ordinary"):
                fixture.preflight()
            inspect.assert_not_called()

    def test_missing_marker_or_mounted_socket_refuses_before_tools(self):
        for marker, socket in ((False, False), (True, True)):
            with patch.object(fixture.sys, "platform", "linux"), patch.object(fixture.os, "geteuid", return_value=10001, create=True), patch.object(fixture.Path, "is_file", return_value=True), patch.object(fixture.Path, "exists", return_value=socket), patch.dict(fixture.os.environ, {"WAFFLE_DISPOSABLE_FLATPAK_TESTS": "1" if marker else "0"}), patch.object(fixture.native, "preflight") as native:
                with self.assertRaises(fixture.native.ValidationError):
                    fixture.preflight()
                native.assert_not_called()


if __name__ == "__main__":
    unittest.main()
