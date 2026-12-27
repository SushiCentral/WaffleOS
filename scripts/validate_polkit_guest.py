#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Disposable QEMU proof of a typed, system-bus-bound polkit decision.

The public package never includes this program, its policy or its test helper.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import threading

HERE = Path("/opt/waffle-tests")
if __name__ == "__main__" and Path(__file__).resolve().parent == HERE:
    # The isolated test client starts Python with -I.
    sys.path.insert(0, str(HERE))

from polkit_vm_review import ACTION, BUS_NAME, INTERFACE, OBJECT, PLAN, Refusal, Reviews

MARKERS = {"waffle.validation=1", "waffle.upgrade-test=1", "waffle.polkit-test=1"}
HELPER = HERE / "waffle-vm-upgrade"
DBUS = "org.freedesktop.DBus"
DBUS_PATH = "/org/freedesktop/DBus"
ERROR = INTERFACE + ".Error."
METHODS = f"""<node><interface name="{INTERFACE}">
  <method name="Prepare">
    <arg type="s" direction="out" name="review"/>
    <arg type="s" direction="out" name="plan"/>
  </method>
  <method name="Cancel"><arg type="s" direction="in" name="review"/></method>
  <method name="Apply">
    <arg type="s" direction="in" name="review"/>
    <arg type="s" direction="in" name="plan"/>
  </method>
</interface></node>"""

# Only staged in a dedicated offline test root. Default action policy is deny.
FILES = {
    f"etc/dbus-1/system.d/{BUS_NAME}.conf": f"""<busconfig>
  <policy user="root"><allow own="{BUS_NAME}"/></policy>
  <policy context="default">
    <allow send_destination="{BUS_NAME}" send_interface="{INTERFACE}" send_type="method_call"/>
  </policy>
</busconfig>
""",
    f"usr/share/polkit-1/actions/{ACTION}.policy": f"""<policyconfig>
  <action id="{ACTION}">
    <description>Upgrade the synthetic Waffle guest package</description>
    <message>Review the isolated guest upgrade</message>
    <defaults>
      <allow_any>no</allow_any><allow_inactive>no</allow_inactive><allow_active>no</allow_active>
    </defaults>
  </action>
</policyconfig>
""",
    "etc/polkit-1/rules.d/00-waffle-validation.rules": f"""polkit.addRule(function(action, subject) {{
    if (action.id !== "{ACTION}") return polkit.Result.NOT_HANDLED;
    if (subject.user === "waffle" &&
        action.lookup("package") === "waffle-upgrade-fixture" &&
        action.lookup("version") === "2.0-1" &&
        /^[0-9a-f]{{64}}$/.test(action.lookup("plan-digest"))) {{
        if (action.lookup("review-mode") === "dismiss")
            return polkit.Result.AUTH_SELF;
        if (action.lookup("review-mode") === "noninteractive")
            return polkit.Result.YES;
    }}
    return polkit.Result.NO;
}});
""",
}


def stage(root: Path) -> None:
    import validate_system as vm
    vm.require_container()
    vm.native.require(root.name == "root" and not root.is_symlink()
                      and root.resolve(strict=True).parent.parent == Path("/var/tmp/waffle-vm-tests"),
                      "Refusing to stage test policies outside the dedicated guest.")
    for relative, contents in FILES.items():
        target = root / relative
        vm.native.require(target.parent.resolve().is_relative_to(root) and not target.is_symlink(),
                          "Unsafe policy target in the guest.")
        target.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
        if target.exists():
            vm.native.require(target.is_file() and target.stat().st_uid == 0
                              and not target.stat().st_mode & 0o022
                              and target.read_text() == contents, "Unexpected existing guest policy.")
        else:
            with target.open("x", encoding="ascii") as stream:
                stream.write(contents)
            target.chmod(0o644)


def load_gi():
    # Only imported inside a marked VM, never during portable test discovery.
    global Gio, GLib, Polkit
    import gi
    gi.require_version("Polkit", "1.0")
    from gi.repository import Gio, GLib, Polkit


def query_bus(bus, method, kind, values, reply):
    return bus.call_sync(DBUS, DBUS_PATH, DBUS, method, GLib.Variant(kind, values),
                         GLib.VariantType.new(reply), Gio.DBusCallFlags.NO_AUTO_START,
                         10000, None).unpack()[0]


def authorization_granted(result) -> bool:
    return (result.get_is_authorized() and not result.get_is_challenge()
            and not result.get_dismissed())


class Service:
    """Single dispatcher. Neither the sender nor an approval bit is a method argument."""

    def __init__(self, fixture, helper, digest):
        self.fixture, self.helper, self.digest = fixture, helper, digest
        self.reviews = Reviews()
        self.decisions = []
        self.commits = 0
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
        self.authority = Polkit.Authority.get_sync(None)
        self.cancel_next_check = False  # Driven solely by the guest test controller.
        self.challenge_next_check = False
        self.disconnected = threading.Event()
        self.after_grant = None  # Internal test hook only, never supplied by a caller.
        node = Gio.DBusNodeInfo.new_for_xml(METHODS)
        self.registration = self.bus.register_object(OBJECT, node.interfaces[0], self.dispatch)
        self.subscription = self.bus.signal_subscribe(
            DBUS, DBUS, "NameOwnerChanged", DBUS_PATH, None, Gio.DBusSignalFlags.NONE, self.changed)
        fixture.require(query_bus(self.bus, "RequestName", "(su)", (BUS_NAME, 4), "(u)") == 1,
                        "Test bus name unavailable.")

    def close(self):
        self.bus.signal_unsubscribe(self.subscription)
        self.bus.unregister_object(self.registration)
        query_bus(self.bus, "ReleaseName", "(s)", (BUS_NAME,), "(u)")

    def changed(self, _bus, _sender, _path, _interface, _member, params, *_):
        name, old, new = params.unpack()
        if old and not new and name.startswith(":"):
            if self.reviews.discard(name):
                self.disconnected.set()

    def identity(self, sender):
        return query_bus(self.bus, "GetConnectionUnixUser", "(s)", (sender,), "(u)")

    def preview(self):
        try:
            return self.fixture.approved_plan(
                self.helper, "waffle", "1.0-1", "2.0-1", self.digest).decode("ascii")
        except self.fixture.ValidationError:
            raise Refusal("Stale") from None

    def authorize(self, review):
        subject = Polkit.SystemBusName.new(review.sender)
        details = Polkit.Details.new()
        details.insert("package", self.fixture.PACKAGE)
        details.insert("version", "2.0-1")
        details.insert("plan-digest", sha256(review.plan.encode("ascii")).hexdigest())
        challenge = self.challenge_next_check
        self.challenge_next_check = False
        details.insert("review-mode", "dismiss" if challenge else "noninteractive")
        flags = (Polkit.CheckAuthorizationFlags.ALLOW_USER_INTERACTION if challenge
                 else Polkit.CheckAuthorizationFlags.NONE)
        cancel = Gio.Cancellable.new()
        if self.cancel_next_check:
            self.cancel_next_check = False
            cancel.cancel()
        try:
            result = self.authority.check_authorization_sync(
                subject, ACTION, details, flags, cancel)
        except GLib.Error as error:
            if cancel.is_cancelled() and error.matches(Gio.io_error_quark(), Gio.IOErrorEnum.CANCELLED):
                self.decisions.append((review.uid, "cancelled"))
                raise Refusal("Cancelled") from None
            raise Refusal("Unavailable") from None
        if cancel.is_cancelled():
            raise Refusal("Unavailable")
        if challenge:
            # Even a policy error returning YES on this test must not commit.
            if not result.get_is_authorized() and result.get_dismissed():
                self.decisions.append((review.uid, "dismissed"))
                raise Refusal("Cancelled")
            raise Refusal("Unavailable")
        allowed = authorization_granted(result)
        self.decisions.append((review.uid, "allowed" if allowed else "denied"))
        if allowed and self.after_grant is not None:
            after_grant, self.after_grant = self.after_grant, None
            after_grant()
        return allowed

    def commit(self, plan):
        self.commits += 1
        result = self.fixture.run([str(self.helper), "--apply-approved"],
                                  input_bytes=plan.encode("ascii"), timeout=120, ok=False)
        if result.returncode or result.stdout:
            raise Refusal("Commit")

    def dispatch(self, _bus, sender, path, interface, method, params, request):
        try:
            if path != OBJECT or interface != INTERFACE or sender != request.get_sender():
                raise Refusal("Caller")
            args = params.unpack()
            if method == "Prepare":
                record = self.reviews.reserve(sender, self.identity(sender), self.preview)
                request.return_value(GLib.Variant("(ss)", (record.token, record.plan)))
                return
            if method == "Cancel":
                self.reviews.consume(sender, self.identity(sender), *args)
            elif method == "Apply":
                self.reviews.apply(sender, *args, self.identity, self.preview, self.authorize, self.commit)
            else:
                raise Refusal("Method")
            request.return_value(GLib.Variant("()", ()))
        except Refusal as error:
            request.return_dbus_error(ERROR + str(error), "Review refused.")
        except Exception:
            # Do not return paths, identifiers, native output or policy diagnostics.
            request.return_dbus_error(ERROR + "Unavailable", "Service unavailable.")


def connect():
    address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SYSTEM, None)
    flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
    return Gio.DBusConnection.new_for_address_sync(address, flags, None, None)


def call(bus, method, kind="()", args=(), *, refusal=None):
    try:
        answer = bus.call_sync(BUS_NAME, OBJECT, INTERFACE, method, GLib.Variant(kind, args),
                               None, Gio.DBusCallFlags.NO_AUTO_START, 160000, None)
    except GLib.Error as error:
        code = Gio.DBusError.get_remote_error(error)
        if refusal and code == refusal:
            return
        known = {ERROR + name for name in ("Caller", "Stale", "Denied", "Cancelled",
                                           "Unknown", "Unavailable", "Commit", "Busy", "Expired")}
        diagnostic = code if code in known else "transport"
        raise RuntimeError(f"{method} returned {diagnostic}") from None
    if refusal:
        raise RuntimeError(f"{method} unexpectedly succeeded")
    return answer.unpack()


def client(case):
    if not MARKERS.issubset(Path("/proc/cmdline").read_text().split()):
        raise RuntimeError("Missing guest markers")
    load_gi()
    bus = connect()
    try:
        if case == "root":
            call(bus, "Prepare", refusal=ERROR + "Caller")
            return
        token, plan = call(bus, "Prepare")
        if not PLAN.fullmatch(plan) or len(token) != 48:
            raise RuntimeError("Invalid preview")
        args = (token, plan)
        if case == "disconnect":
            return
        if case == "cancel":
            call(bus, "Prepare", refusal=ERROR + "Busy")
            other = connect()
            try:
                call(other, "Apply", "(ss)", args, refusal=ERROR + "Unknown")
                call(other, "Cancel", "(s)", (token,), refusal=ERROR + "Unknown")
            finally:
                other.close_sync(None)
            call(bus, "Apply", "(ssub)", (*args, 10001, True),
                 refusal=DBUS + ".Error.InvalidArgs")
            call(bus, "Execute", "(s)", ("/bin/false",), refusal=DBUS + ".Error.UnknownMethod")
            call(bus, "Cancel", "(s)", (token,))
        elif case == "altered":
            call(bus, "Apply", "(ss)", (token, plan + "approved=true"), refusal=ERROR + "Stale")
        elif case == "denied":
            call(bus, "Apply", "(ss)", args, refusal=ERROR + "Denied")
        elif case == "cancel-check":
            call(bus, "Apply", "(ss)", args, refusal=ERROR + "Cancelled")
        elif case == "dismiss":
            from polkit_vm_dismiss import dismiss
            dismiss(sys.modules[__name__],
                    lambda: call(bus, "Apply", "(ss)", args, refusal=ERROR + "Cancelled"))
        elif case == "drift":
            print("prepared", flush=True)
            if sys.stdin.readline(16) != "continue\n":
                raise RuntimeError("Missing fixture signal")
            call(bus, "Apply", "(ss)", args, refusal=ERROR + "Stale")
        elif case == "drift-after-grant":
            call(bus, "Apply", "(ss)", args, refusal=ERROR + "Stale")
        elif case == "approve":
            # Both connections review the same state before the first commits.
            other = connect()
            try:
                pending = call(other, "Prepare")
                if pending[0] == token or pending[1] != plan:
                    raise RuntimeError("Expected distinct tokens for the same plan")
                call(bus, "Apply", "(ss)", args)
                call(other, "Apply", "(ss)", pending, refusal=ERROR + "Stale")
                call(other, "Apply", "(ss)", pending, refusal=ERROR + "Unknown")
            finally:
                other.close_sync(None)
        else:
            raise RuntimeError("Unknown test")
        call(bus, "Apply", "(ss)", args, refusal=ERROR + "Unknown")
    finally:
        bus.close_sync(None)


def client_command(case):
    return ["/usr/bin/python", "-I", str(HERE / "validate_polkit_guest.py"), "--client", case]


@contextmanager
def changed_repository(fixture, packages):
    """Keep both signed databases changed through refusal and replay."""
    db = fixture.REPOSITORY + ".db"
    targets = [directory / (db + suffix) for directory in (fixture.REPO, fixture.DBPATH / "sync")
               for suffix in ("", ".sig")]
    originals = {path: path.read_bytes() for path in targets}
    try:
        fixture.write_repo_database("3.0-1", *packages["3.0-1"])
        fixture.require(all(path.read_bytes() != data for path, data in originals.items()),
                        "The signed repository did not change.")
        changed = fixture.snapshot((fixture.BASE,))
        yield
        fixture.require(changed == fixture.snapshot((fixture.BASE,)),
                        "Refusing a stale plan changed the fixture.")
    finally:
        for path, contents in originals.items():
            path.write_bytes(contents)


def test_drift(fixture, packages):
    """Change the signed repository after Prepare, leaving the cached plan untouched."""
    import selectors
    with subprocess.Popen(["/usr/bin/runuser", "-u", "waffle", "--", *client_command("drift")],
                          env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(child.stdout, selectors.EVENT_READ)
                fixture.require(selector.select(80) and child.stdout.readline(16) == b"prepared\n",
                                "Guest did not receive a reviewed plan.")
            with changed_repository(fixture, packages):
                out, err = child.communicate(b"continue\n", timeout=120)
                fixture.require(child.returncode == 0 and not out and not err,
                                "Signed repository change was not refused cleanly.")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)


def exercise(service, fixture, packages):
    before = fixture.snapshot((fixture.BASE,))

    def attempt(case, user="waffle"):
        result = fixture.run(client_command(case), user=user, ok=False, timeout=180)
        if result.returncode or result.stdout or result.stderr:
            # Do not forward subprocess text, submitted approvals or bus identifiers.
            reasons = {"Caller", "Stale", "Denied", "Cancelled", "Unavailable", "Unknown",
                       "Busy", "Expired", "Commit", "transport", "unexpected-success", "client",
                       "Markers", "Registration", "Prompt", "Unregister"}
            reason = result.stderr.decode("ascii", "replace").strip()
            reason = reason if reason in reasons else "client"
            raise fixture.ValidationError(f"Polkit case {case} failed ({reason}).")
        if case not in ("approve", "drift-after-grant"):
            fixture.require(before == fixture.snapshot((fixture.BASE,)) and not service.commits,
                            f"Polkit case {case} unexpectedly changed state.")

    attempt("root", None)
    attempt("cancel")
    attempt("altered")
    attempt("disconnect")
    fixture.require(service.disconnected.wait(15), "Disconnected review was not discarded.")
    test_drift(fixture, packages)
    fixture.require(not service.decisions and not service.commits and before == fixture.snapshot((fixture.BASE,)),
                    "Invalid reviews reached authorization or changed state.")
    attempt("denied", "other")
    service.cancel_next_check = True
    attempt("cancel-check")
    fixture.require(service.decisions == [(10002, "denied"), (10001, "cancelled")],
                    "Missing denial or cancelled authority request.")
    service.challenge_next_check = True
    attempt("dismiss")
    expected = [(10002, "denied"), (10001, "cancelled"), (10001, "dismissed")]
    fixture.require(service.decisions == expected, "No dismissed authorization challenge was observed.")
    # The dispatcher changes signed metadata only after the authority returns
    # YES. Keep it changed until the synchronous client has also tested replay.
    with ExitStack() as stack:
        service.after_grant = lambda: stack.enter_context(changed_repository(fixture, packages))
        attempt("drift-after-grant")
        fixture.require(service.after_grant is None, "No live policy grant was revalidated.")
    expected.append((10001, "allowed"))
    fixture.require(service.decisions == expected and not service.commits
                    and before == fixture.snapshot((fixture.BASE,)),
                    "A positive policy result bypassed plan revalidation.")
    attempt("approve")
    fixture.require(service.decisions == expected + [(10001, "allowed")]
                    and service.commits == 1 and fixture.package_query() == "2.0-1"
                    and fixture.PACKAGE_FILE.read_bytes() == b"new authorized upgrade payload\n",
                    "Authorized transaction was not committed exactly once.")
    fixture.assert_transaction_status(service.helper, expected_status="committed",
                                      expected_journal="committed", expected_lock=False)
    return {
        "subject": "system-bus-unique-name",
        "decisions": [decision for _, decision in service.decisions],
        "denial_and_cancellation_unchanged": True,
        "refusals": ["root", "other-user", "same-uid-other-connection", "duplicate", "wrong-signature",
                     "unknown-method", "altered-plan", "signed-repository-change", "cancelled", "replay"],
        "disconnect": "discarded",
        "after_grant": {"changed_signed_database": "stale", "commits": 0, "replay": "unknown"},
        "overlapping_reviews": {"connections": 2, "commits": 1, "policy_checks": 1,
                                "second": "stale", "replay": "unknown"},
        "commits": service.commits,
        "package": fixture.PACKAGE,
        "installed": "2.0-1",
        "journal": "committed",
        "challenge": "process-scoped-agent-dismissed",
        "interactive_authentication": False,
        "credentials_requested": False,
    }


def guest():
    import validate_system as vm
    vm.require_guest()
    vm.native.require(MARKERS.issubset(Path("/proc/cmdline").read_text().split()),
                      "Missing authorization test markers.")
    report = {"schema_version": 1, "status": "failed", "observations": {}}
    step = "setup"
    try:
        import validate_authorized_upgrade_guest as fixture
        fixture.require_guest()
        fixture.require_fixture_user()
        fixture.require_other_user()
        fixture.require(not fixture.SUDOERS_RULE.exists(), "Unexpected test sudo rule.")
        helper = fixture.checked_helper(HELPER)
        load_gi()
        step = "signed-setup"
        packages = fixture.create_fixture()
        step = "bus-registration"
        service = Service(fixture, helper, packages["2.0-1"][2])
        loop = GLib.MainLoop.new(None, False)
        try:
            step = "requests"
            with ThreadPoolExecutor(max_workers=1) as executor:
                future = executor.submit(exercise, service, fixture, packages)
                future.add_done_callback(lambda _: GLib.idle_add(loop.quit))
                loop.run()
                report["observations"] = future.result()
                vm.check_polkit_evidence(report["observations"])
        finally:
            service.close()
        report["status"] = "passed"
        return 0
    except Exception as error:
        report["error"] = f"Guest polkit {step} failed ({type(error).__name__})."
        if isinstance(error, getattr(sys.modules.get("validate_authorized_upgrade_guest"), "ValidationError", ())):
            report["error"] = str(error)
        return 1
    finally:
        print(vm.MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)


if __name__ == "__main__":
    if (len(sys.argv) != 3 or sys.argv[1] != "--client"
            or Path(__file__).resolve().parent != HERE or sys.platform != "linux"):
        raise SystemExit(2)
    try:
        client(sys.argv[2])
    except RuntimeError as failure:
        reason = str(failure).split(".")[-1].split()[-1]
        print("unexpected-success" if reason == "succeeded" else reason, file=sys.stderr)
        raise SystemExit(1) from None
