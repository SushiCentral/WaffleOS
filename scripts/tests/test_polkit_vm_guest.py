# SPDX-License-Identifier: Apache-2.0
"""Structural checks for the guest-only polkit test. Never contact a live bus."""
import sys
from pathlib import Path
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import validate_polkit_guest as guest
import validate_system as vm


class PolkitSafetyTests(unittest.TestCase):
    def test_refuse_host_or_partial_markers_before_starting_the_guest(self):
        with patch.object(vm, "require_guest", side_effect=vm.native.ValidationError("host")), \
                patch.object(guest, "load_gi") as connect, patch.object(guest.subprocess, "run") as execute:
            with self.assertRaisesRegex(vm.native.ValidationError, "host"):
                guest.guest()
            connect.assert_not_called()
            execute.assert_not_called()
        for omitted in guest.MARKERS:
            args = " ".join(guest.MARKERS - {omitted}) + f" {omitted}0"
            with patch.object(vm, "require_guest"), patch.object(Path, "read_text", return_value=args), \
                    patch.object(guest, "load_gi") as connect, patch.object(guest.subprocess, "run") as execute:
                with self.assertRaisesRegex(vm.native.ValidationError, "markers"):
                    guest.guest()
                execute.assert_not_called()
                connect.assert_not_called()

    def test_staging_requires_container_and_disposable_root(self):
        with patch.object(vm, "require_container", side_effect=vm.native.ValidationError("host")), \
                patch.object(Path, "mkdir") as mkdir:
            with self.assertRaisesRegex(vm.native.ValidationError, "host"):
                guest.stage(Path("."))
            mkdir.assert_not_called()
        with patch.object(vm, "require_container"), patch.object(Path, "mkdir") as mkdir:
            with self.assertRaisesRegex(vm.native.ValidationError, "dedicated guest"):
                guest.stage(Path.cwd())
            mkdir.assert_not_called()

    def test_separate_guest_requires_fixed_sources(self):
        with patch.object(vm, "require_container"), patch.object(Path, "mkdir") as mkdir:
            for kwargs in ({"authorized_upgrade": True}, {"flatpak_transactions": True},
                           {"backend_cgroup": True}, {"upgrade": Path("arbitrary")}, {"archive": Path("other")}):
                with self.assertRaises(vm.native.ValidationError):
                    vm.outer(**{"archive": None, "polkit_upgrade": True, **kwargs})
            mkdir.assert_not_called()

    def test_methods_take_only_a_review_and_displayed_plan(self):
        root = ElementTree.fromstring(guest.METHODS)
        self.assertEqual([i.get("name") for i in root], [guest.INTERFACE])
        names = {m.get("name"): [(a.get("name"), a.get("type")) for a in m if a.get("direction") == "in"]
                 for m in root.findall("interface/method")}
        self.assertEqual(names, {"Prepare": [], "Apply": [("review", "s"), ("plan", "s")],
                                 "Cancel": [("review", "s")]})

    def test_one_test_action_denies_implicit_access_and_ownership_is_root_only(self):
        policy, = [data for filename, data in guest.FILES.items() if filename.endswith(".policy")]
        action, = ElementTree.fromstring(policy).findall("action")
        self.assertEqual(action.get("id"), guest.ACTION)
        self.assertEqual({a.tag: a.text for a in action.find("defaults")},
                         {"allow_any": "no", "allow_inactive": "no", "allow_active": "no"})
        config, = [data for filename, data in guest.FILES.items() if filename.endswith(".conf")]
        owners = [(p.get("user"), grant.get("own")) for p in ElementTree.fromstring(config)
                  for grant in p if "own" in grant.attrib]
        self.assertEqual(owners, [("root", guest.BUS_NAME)])
