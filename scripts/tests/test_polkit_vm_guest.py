# SPDX-License-Identifier: Apache-2.0
"""Structural checks for the guest-only polkit test. Never contact a live bus."""
import sys
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import validate_polkit_guest as guest
import polkit_vm_dismiss as agent
from types import SimpleNamespace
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

    def test_positive_policy_result_is_not_sufficient_evidence(self):
        report = {
            "subject": "system-bus-unique-name",
            "decisions": ["denied", "cancelled", "dismissed", "allowed", "allowed"],
            "denial_and_cancellation_unchanged": True,
            "refusals": ["root", "other-user", "same-uid-other-connection", "duplicate",
                         "wrong-signature", "unknown-method", "altered-plan",
                         "signed-repository-change", "cancelled", "replay"],
            "disconnect": "discarded",
            "after_grant": {"changed_signed_database": "stale", "commits": 0, "replay": "unknown"},
            "overlapping_reviews": {"connections": 2, "commits": 1, "policy_checks": 1,
                                    "second": "stale", "replay": "unknown"},
            "commits": 1, "package": "waffle-upgrade-fixture", "installed": "2.0-1",
            "journal": "committed", "challenge": "process-scoped-agent-dismissed",
            "interactive_authentication": False, "credentials_requested": False,
        }
        vm.check_polkit_evidence(report)
        for name in report:
            with self.subTest(missing=name), self.assertRaises(vm.native.ValidationError):
                vm.check_polkit_evidence({k: v for k, v in report.items() if k != name})
        for field, value in (
            ("commits", True), ("credentials_requested", 0), ("decisions", report["decisions"][:-1]),
            ("after_grant", dict(report["after_grant"], commits=False)),
            ("overlapping_reviews", dict(report["overlapping_reviews"], policy_checks=2)),
        ):
            with self.subTest(field=field), self.assertRaises(vm.native.ValidationError):
                vm.check_polkit_evidence({**report, field: value})

    def test_drift_restores_both_signed_databases_even_when_client_fails(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            fixture = SimpleNamespace(BASE=base, REPO=base / "repo", REPOSITORY="signed",
                                      DBPATH=base / "db", require=self.assertTrue)
            targets = []
            for directory in (fixture.REPO, fixture.DBPATH / "sync"):
                directory.mkdir(parents=True)
                for name in ("signed.db", "signed.db.sig"):
                    path = directory / name
                    path.write_bytes(str(len(targets)).encode("ascii"))
                    targets.append(path)

            def change(version):
                for path in targets:
                    path.write_bytes(version.encode("ascii"))

            fixture.write_repo_database = change
            fixture.snapshot = lambda _: [path.read_bytes() for path in targets]
            before = fixture.snapshot(None)
            with self.assertRaisesRegex(RuntimeError, "client"):
                with guest.changed_repository(fixture, {"3.0-1": ()}):
                    self.assertEqual(fixture.snapshot(None), [b"3.0-1"] * 4)
                    raise RuntimeError("client")
            self.assertEqual(fixture.snapshot(None), before)

    def test_methods_take_only_a_review_and_displayed_plan(self):
        root = ElementTree.fromstring(guest.METHODS)
        self.assertEqual([i.get("name") for i in root], [guest.INTERFACE])
        names = {m.get("name"): [(a.get("name"), a.get("type")) for a in m if a.get("direction") == "in"]
                 for m in root.findall("interface/method")}
        self.assertEqual(names, {"Prepare": [], "Apply": [("review", "s"), ("plan", "s")],
                                 "Cancel": [("review", "s")]})

    def test_dismissal_does_not_grant_authorization_even_with_conflicting_flags(self):
        for allowed in (False, True):
            for challenge in (False, True):
                for dismissed in (False, True):
                    result = SimpleNamespace(get_is_authorized=lambda: allowed, get_is_challenge=lambda: challenge,
                                             get_dismissed=lambda: dismissed)
                    self.assertEqual(guest.authorization_granted(result),
                                     allowed and not (challenge or dismissed))

    def test_dismissing_agent_accepts_one_known_prompt_from_the_authority(self):
        args = [guest.ACTION, "message", "", {}, "nonce", [("unix-user", {"uid": 10001})]]
        envelope = [":1.23", ":1.23", agent.OBJECT, agent.AGENT, "BeginAuthentication", args]
        self.assertTrue(agent.valid_prompt(*envelope))
        for i, value in enumerate(["", ":1.24", "/", guest.INTERFACE, "Other", ()]):
            with self.subTest(index=i):
                message = list(envelope)
                message[i] = value
                self.assertFalse(agent.valid_prompt(*message))
        for i, value in [(0, guest.ACTION + ".other"), (4, ""), (4, "x" * 4097),
                         (5, []), (5, [("unix-user", {"uid": 0})]),
                         (5, [*args[-1], ("unix-user", {"uid": 10002})])]:
            with self.subTest(index=i):
                prompt = list(args)
                prompt[i] = value
                self.assertFalse(agent.valid_prompt(*envelope[:-1], prompt))

    def test_dismissing_agent_has_no_response_or_authentication_method(self):
        interface, = ElementTree.fromstring(agent.INTERFACE)
        self.assertEqual(interface.get("name"), agent.AGENT)
        self.assertEqual({m.get("name"): [a.get("type") for a in m] for m in interface}, {
            "BeginAuthentication": ["s", "s", "s", "a{ss}", "s", "a(sa{sv})"],
            "CancelAuthentication": ["s"]})

    def test_dismissing_agent_refuses_host_and_root_before_access_to_gi(self):
        for uid, markers in [(0, guest.MARKERS), (10002, guest.MARKERS), (10001, guest.MARKERS - {"waffle.polkit-test=1"})]:
            with patch.object(agent.os, "getuid", return_value=uid, create=True), \
                    patch.object(agent.os, "geteuid", return_value=uid, create=True), \
                    patch.object(Path, "read_text", return_value=" ".join(markers)):
                with self.assertRaisesRegex(RuntimeError, "Markers"):
                    agent.dismiss(guest, lambda: self.fail("Unmarked client started"))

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
