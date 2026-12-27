#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Narrow libflatpak transaction adapter for Waffle's isolated test account.

Only a fixed signed fixture remote, app and runtime are supported. Configuration
and publishing are separate fixture steps. No client-selected paths, commands
or remote setup. This module is never loaded by the packaged daemon.
"""
from __future__ import annotations

from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import socket
import stat
import sys

FIXTURE_UID = 10001
PORT = 39681
URL = f"http://127.0.0.1:{PORT}"

APP = "app/org.example.WaffleTest/x86_64/stable"
RUNTIME = "runtime/org.example.Platform/x86_64/1"
REMOTE = "waffle-fixture"
ROOT = Path("/home/waffle/flatpak-http-test")
DATA = ROOT / "data/flatpak"
MAX_PLAN = 65536
ENV = {
    "HOME": str(ROOT / "home"),
    "XDG_CONFIG_HOME": str(ROOT / "config"),
    "XDG_DATA_HOME": str(ROOT / "data"),
    "XDG_CACHE_HOME": str(ROOT / "cache"),
    "XDG_RUNTIME_DIR": str(ROOT / "run"),
    "PATH": "/usr/bin",
    "LC_ALL": "C.UTF-8",
}


class Refusal(Exception):
    """Bounded fail-closed validation error."""


def require(condition, message: str) -> None:
    if not condition:
        raise Refusal(message)


def boundary() -> None:
    require(sys.platform == "linux" and os.getuid() == os.geteuid() == FIXTURE_UID,
            "Requires the ordinary fixture user.")
    require({name for _, name in socket.if_nameindex()} == {"lo"}
            and not Path("/var/run/docker.sock").exists(), "Requires isolated networking.")
    args = set(Path("/proc/cmdline").read_text().split())
    guest = {"waffle.validation=1", "waffle.flatpak-test=1"} <= args and Path(
        "/proc/1/comm").read_text().strip() == "systemd"
    container = (Path("/.dockerenv").is_file()
                 and os.environ.get("WAFFLE_FLATPAK_TRANSACTION_TESTS") == "1")
    require(guest or container, "Disposable Flatpak fixture marker missing.")
    home = ROOT.parent.lstat()
    require(stat.S_ISDIR(home.st_mode) and home.st_uid == FIXTURE_UID
            and not home.st_mode & 0o022 and ROOT.parent.resolve() == ROOT.parent,
            "Unsafe fixture home.")


def private(path: Path) -> None:
    info = path.lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == FIXTURE_UID
            and stat.S_IMODE(info.st_mode) == 0o700 and path.resolve() == path,
            "Unsafe fixture directory.")


def environment() -> None:
    private(ROOT)
    for name in ("home", "config", "data", "cache", "run", "journal"):
        private(ROOT / name)
    os.environ.clear()
    os.environ.update(ENV)


@contextmanager
def exclusive():
    """Serialize all Waffle fixture writers, including repository publication."""
    import fcntl

    fd = os.open(ROOT / "writer.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    try:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o600
                and info.st_uid == FIXTURE_UID and info.st_nlink == 1, "Unsafe writer lock.")
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def request(action: str) -> dict:
    require(action in ("install", "update", "remove"), "Unsupported action.")
    return {"source": "flatpak", "scope": "user", "id": APP[4:],
            "remote": REMOTE, "action": action}


def validate(intent: dict) -> None:
    require(type(intent) is dict and intent == request(intent.get("action")),
            "Unsupported transaction intent.")


def canonical(value) -> bytes:
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False).encode()


def sha(value) -> str:
    return hashlib.sha256(canonical(value)).hexdigest()


def commit(value: str) -> str:
    require(type(value) is str and len(value) == 64
            and all(c in "0123456789abcdef" for c in value), "Invalid commit.")
    return value


def keyfile_bytes(path: Path) -> bytes:
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == FIXTURE_UID and info.st_nlink == 1
            and not info.st_mode & 0o022 and 0 < info.st_size <= MAX_PLAN
            and path.resolve() == path, "Unsafe repository data.")
    return path.read_bytes()


def permission_lines(metadata, reference: str) -> list[str]:
    """Reject unknown groups and keys instead of hiding unsupported privileges."""
    require(metadata is not None, "Metadata unavailable.")
    require(reference in (APP, RUNTIME), "Unexpected metadata reference.")
    kind = "Application" if reference == APP else "Runtime"
    groups = metadata.get_groups()[0]
    require(kind in groups and len(set(groups)) == len(groups)
            and set(groups) <= ({kind, "Context", "Session Bus Policy"} if reference == APP else {kind}),
            "Unsupported metadata.")
    expected = {"name": reference.split("/")[1], "runtime": RUNTIME[8:],
                "sdk": "org.example.Sdk/x86_64/1"}
    if reference == APP:
        expected["command"] = "waffle-test"
    keys = metadata.get_keys(kind)[0]
    require(sorted(keys) == sorted(expected)
            and all(metadata.get_value(kind, k) == v for k, v in expected.items()),
            "Unexpected application or runtime metadata.")
    permissions = []
    if "Context" in groups:
        supported = {"shared": {"ipc", "network"}, "sockets": {"wayland"},
                     "filesystems": {"xdg-download:ro"}}
        context_keys = metadata.get_keys("Context")[0]
        require(len(context_keys) == len(set(context_keys)), "Duplicate context field.")
        for key in context_keys:
            require(key in supported, "Unsupported context entry.")
            values = metadata.get_string_list("Context", key)
            require(values and set(values) <= supported[key], "Unsupported permission.")
            permissions.extend(f"Context.{key}={value}" for value in values)
    if "Session Bus Policy" in groups:
        bus_keys = metadata.get_keys("Session Bus Policy")[0]
        require(list(bus_keys) == ["org.freedesktop.Notifications"]
                and metadata.get_value("Session Bus Policy", bus_keys[0]) == "talk",
                "Unsupported session bus policy.")
        permissions.append("Session Bus Policy.org.freedesktop.Notifications=talk")
    require(len(set(permissions)) == len(permissions), "Duplicate permission.")
    return sorted(permissions)


def inspect_changes(plan: dict, trust: str, installed: dict) -> list[dict] | None:
    """Return only approved refs whose exact prior or desired state is present."""
    before = dict(installed)
    observations = []
    seen = set()
    for change in plan["changes"]:
        ref = change["reference"]
        old = change["from_commit"]
        new = change["to_commit"]
        previous = None if old is None else [old, change["permissions_before"]]
        desired = None if new is None else [new, change["permissions_after"]]
        current = installed.get(ref)
        if (ref in seen or previous == desired or current not in (previous, desired)
                or (current is None and ref in installed)):
            return None
        seen.add(ref)
        observations.append({"reference": ref, "effect": "applied" if current == desired else "unchanged"})
        if previous is None:
            before.pop(ref, None)
        else:
            before[ref] = previous
    if not observations or sha([trust, before]) != plan["basis"]:
        return None
    return observations


def repairable(plan: dict, trust: str, installed: dict) -> bool:
    """Recheck both original refs against the snapshot used for planning."""
    changes = plan["changes"]
    return (plan["intent"] == request("install") and len(changes) == 2
            and all(change["action"] == "install" and change["remote"] == REMOTE
                    and change["from_commit"] is None and not change["permissions_before"]
                    and change["to_commit"] is not None for change in changes)
            and inspect_changes(plan, trust, installed) == [
                {"reference": APP, "effect": "unchanged"},
                {"reference": RUNTIME, "effect": "applied"},
            ])


def compare(plan: dict, trust: str, installed: dict) -> str | None:
    """Require a uniform result across the whole deployment for success."""
    items = inspect_changes(plan, trust, installed)
    if items and all(item["effect"] == items[0]["effect"] for item in items):
        return items[0]["effect"]
    return None


def cached_plan_matches(review: dict, local: dict) -> bool:
    """Only the cached size of each freshly downloaded ref may fall to zero."""
    action = review["intent"]["action"]
    changes = review["changes"]
    if (action not in ("install", "update") or review["intent"] != request(action)
            or len(changes) != len(local["changes"])
            or [item["reference"] for item in changes] not in (
                ([APP], [APP, RUNTIME]) if action == "install" else ([APP],))):
        return False
    adjusted = []
    for shown, resolved in zip(changes, local["changes"], strict=True):
        size = resolved["download_bytes"]
        if (shown["action"] != action or shown["remote"] != REMOTE
                or type(shown["download_bytes"]) is not int or shown["download_bytes"] < 0
                or type(size) is not int or size not in (0, shown["download_bytes"])):
            return False
        adjusted.append({**shown, "download_bytes": size})
    return canonical({**review, "changes": adjusted}) == canonical(local)


class Adapter:
    """Single-use resolver. The final decision happens in libflatpak's ready signal."""

    def __init__(self):
        import gi

        gi.require_version("Flatpak", "1.0")
        from gi.repository import Flatpak, GLib

        self.f = Flatpak
        self.glib = GLib
        self.started = False
        self.denied = False
        self.plan = None
        self.operations = []
        self.downloads = {}
        self.samples = 0

    def snapshot(self):
        installation = self.f.Installation.new_user()
        require(installation.get_is_user() and installation.get_path().get_path() == str(DATA)
                and DATA.resolve() == DATA, "Wrong installation.")
        remotes = installation.list_remotes()
        require(len(remotes) == 1 and remotes[0].get_name() == REMOTE
                and not remotes[0].get_disabled() and remotes[0].get_gpg_verify()
                and remotes[0].get_url() == URL
                and (ROOT / "repo").resolve() == ROOT / "repo", "Untrusted remote.")
        config = keyfile_bytes(DATA / "repo/config")
        settings = self.keyfile(config)
        group = f'remote "{REMOTE}"'
        require(settings.get_boolean(group, "gpg-verify")
                and settings.get_boolean(group, "gpg-verify-summary")
                and sorted(settings.get_keys(group)[0]) == ["gpg-verify", "gpg-verify-summary", "url"]
                and set(settings.get_groups()[0]) == {"core", group}, "Unsupported remote settings.")
        # Neither user nor system overrides can silently alter the review.
        # Check both the per-app and global cases before planning or recovery.
        for overrides in (DATA / "overrides", Path("/var/lib/flatpak/overrides")):
            try:
                overrides.lstat()
            except FileNotFoundError:
                continue
            raise Refusal("Overrides are unsupported.")
        trusted = keyfile_bytes(DATA / f"repo/{REMOTE}.trustedkeys.gpg")
        trust = sha([hashlib.sha256(item).hexdigest() for item in (config, trusted)])
        require(keyfile_bytes(ROOT / "trusted-state") == trust.encode(), "Trust configuration changed.")
        installed = {}
        for item in installation.list_installed_refs():
            ref = item.format_ref()
            require(ref in (APP, RUNTIME) and item.get_origin() == REMOTE
                    and ref not in installed and not item.get_subpaths(), "Unexpected installed ref.")
            metadata = self.keyfile(item.load_metadata().get_data())
            installed[ref] = [commit(item.get_commit()), permission_lines(metadata, ref)]
        return installation, trust, installed

    def keyfile(self, data: bytes):
        require(0 < len(data) <= MAX_PLAN, "Metadata exceeds the fixture limit.")
        ini = self.glib.KeyFile()
        ini.load_from_data(data.decode("utf-8"), len(data), self.glib.KeyFileFlags.NONE)
        return ini

    def resolve(self, transaction, intent, trust, installed):
        _, current_trust, current = self.snapshot()
        require((current_trust, current) == (trust, installed), "State changed during resolution.")
        types = self.f.TransactionOperationType
        actions = {types.INSTALL: "install", types.UPDATE: "update", types.UNINSTALL: "remove"}
        changes = {}
        for op in transaction.get_operations():
            ref = op.get_ref()
            action = actions.get(op.get_operation_type())
            require(ref in (APP, RUNTIME) and ref not in changes and action
                    and op.get_remote() == REMOTE and not op.get_requires_authentication()
                    and not op.get_subpaths() and not op.get_is_skipped(), "Unsupported operation.")
            require(action == (intent["action"] if ref == APP else "install")
                    and (ref == APP or intent["action"] == "install"),
                    "Unexpected dependency operation.")
            old, before = installed.get(ref, (None, []))
            new, after = None, []
            require((old is None) == (action == "install"), "Unexpected old state.")
            if action != "remove":
                new = commit(op.get_commit())
                require(new != old, "No change.")
                after = permission_lines(op.get_metadata(), ref)
            else:
                require(op.get_commit() == old, "Removal target changed.")
            changes[ref] = {
                "reference": ref, "remote": REMOTE, "action": action,
                "from_commit": old, "to_commit": new, "download_bytes": op.get_download_size(),
                "permissions_before": before, "permissions_after": after,
            }
        require(APP in changes and (intent["action"] == "remove" or RUNTIME in changes
                or RUNTIME in installed), "Incomplete resolution.")
        return {"intent": intent, "basis": sha([trust, installed]),
                "changes": [changes[k] for k in sorted(changes)]}

    def run(self, mode: str, payload: dict) -> dict:
        require(mode in ("plan", "repair", "apply", "verify"), "Invalid operation.")
        intent = payload if mode == "plan" else payload["intent"]
        validate(intent)
        installation, trust, installed = self.snapshot()
        if mode == "repair":
            # Recheck the original deployment under the same writer lock as
            # resolution. This operation never accepts libflatpak's ready signal.
            require(repairable(payload, trust, installed), "Expected the exact incomplete deployment.")
            mode = "plan"
        if mode == "verify":
            items = inspect_changes(payload, trust, installed)
            return {"result": "observed", "items": items} if items else {"result": "unknown"}
        # Fetch all reviewed refs before deploying any of them. This limits
        # partial installs on transfer errors. Deployment can still fail.
        staged = mode == "apply" and intent["action"] in ("install", "update")
        finished = self.transaction(installation, mode, intent, trust, installed, payload,
                                    download_only=staged)
        if staged and self.started:
            expected = [change["reference"] for change in payload["changes"]]
            if not finished or self.denied or sorted(self.operations) != expected:
                return {"result": "unknown"}
            try:
                installation, latest_trust, latest = self.snapshot()
            except Refusal:
                # The authorized download finished. No deployment has been
                # attempted, but an external writer may have changed state.
                return {"result": "recheck_failed"}
            if (latest_trust, latest) != (trust, installed):
                return {"result": "unknown"}
            # A fresh transaction must resolve the approved commit without
            # pulling more data. Revalidate again in that transaction's ready.
            self.plan = None
            self.operations = []
            finished = self.transaction(installation, mode, intent, trust, installed, payload,
                                        deploy_cached=True)
        _, final_trust, final = self.snapshot()
        if self.started:
            if not self.denied and finished and self.plan is not None:
                expected = [change["reference"] for change in self.plan["changes"]]
                if (sorted(self.operations) == expected
                        and compare(payload, final_trust, final) == "applied"):
                    return {"result": "verified", "operations": self.operations,
                            "transferred_bytes": sum(self.downloads.values())}
            return {"result": "unknown"}
        if self.operations or (final_trust, final) != (trust, installed):
            return {"result": "unknown"}
        if self.denied or self.plan is None or finished:
            return {"result": "refused"}
        return {"result": "plan" if mode == "plan" else "changed", "plan": self.plan}

    def transaction(self, installation, mode, intent, trust, installed, payload, *,
                    download_only=False, deploy_cached=False):
        tx = self.f.Transaction.new_for_installation(installation)
        tx.set_no_interaction(True)
        if download_only:
            tx.set_no_deploy(True)
            require(tx.get_no_deploy(), "Download-only transaction unavailable.")
        if deploy_cached:
            tx.set_no_pull(True)
            require(tx.get_no_pull(), "Cache-only transaction unavailable.")
        tx.set_disable_related(True)
        tx.set_include_unused_uninstall_ops(False)
        tx.set_disable_auto_pin(True)

        def deny(*_args):
            self.denied = True
            return False

        def choose(_tx, ref, dependency, remotes):
            if (ref, dependency, list(remotes)) == (APP, RUNTIME, [REMOTE]):
                return 0
            deny()
            return -1

        def ready(transaction):
            try:
                require(not self.denied and self.plan is None, "Invalid transaction.")
                self.plan = self.resolve(transaction, intent, trust, installed)
                if mode != "apply":
                    return False
                if deploy_cached:
                    require(cached_plan_matches(payload, self.plan), "Cached transaction differs.")
                elif canonical(self.plan) != canonical(payload):
                    return False
                self.started = True
                return True
            except Exception:
                return deny()

        def progress(_tx, op, status):
            ref = op.get_ref()
            self.operations.append(ref)
            if deploy_cached:
                # Download counters have already been reported in the first
                # transaction. Do not restart or duplicate them during deployment.
                return

            def changed(p):
                current = p.get_bytes_transferred()
                previous = self.downloads.get(ref)
                self.downloads[ref] = max(previous or 0, current)
                if (self.started and self.samples < 256 and ref == self.operations[-1]
                        and (previous is None or current > previous)):
                    self.samples += 1
                    print("progress " + json.dumps({"reference": ref, "bytes": current}), flush=True)

            changed(status)
            status.connect("changed", changed)

        def stop_after_runtime(_tx, op, _commit, _result):
            # Test-only crash at a real deployment boundary. The parent must
            # inspect the installation independently after losing the worker.
            if op.get_ref() == RUNTIME:
                os._exit(86)

        if (deploy_cached and intent["action"] == "install" and not installed
                and (ROOT / "stop-after-runtime").is_file()):
            tx.connect("operation-done", stop_after_runtime)
        tx.connect("choose-remote-for-ref", choose)
        tx.connect("add-new-remote", deny)
        tx.connect("install-authenticator", deny)
        tx.connect("ready", ready)
        tx.connect("new-operation", progress)
        tx.connect("operation-error", deny)
        if intent["action"] == "install":
            tx.add_install(REMOTE, APP, None)
        elif intent["action"] == "update":
            target = payload["changes"][0]["to_commit"] if deploy_cached else None
            tx.add_update(APP, None, target)
        else:
            tx.add_uninstall(APP)
        try:
            return tx.run(None)
        except self.glib.Error:
            return False


def main() -> int:
    adapter = None
    try:
        boundary()
        environment()
        require(len(sys.argv) == 2, "One action required.")
        data = sys.stdin.buffer.read(MAX_PLAN + 1)
        require(len(data) <= MAX_PLAN, "Request too large.")
        payload = json.loads(data)
        # The fixed loopback address is bound by this worker only while it
        # owns the writer lock. An occupied port fails before any network I/O.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from flatpak_vm_http import serve
        with exclusive(), serve() as server:
            adapter = Adapter()
            reply = adapter.run(sys.argv[1], payload)
            if reply["result"] == "verified":
                reply["payload_bytes"] = server.payload_bytes
            elif reply["result"] == "recheck_failed":
                if server.intervened.is_set() and server.payload_bytes >= 384 * 1024:
                    reply = {"result": "staged_drift", "payload_bytes": server.payload_bytes}
                else:
                    reply = {"result": "unknown"}
            elif reply["result"] == "unknown" and server.denied.is_set():
                reply = {"result": "transfer_failed"}
    except Exception:
        # Communication or result errors after ready are never a clean refusal.
        reply = {"result": "unknown" if adapter is not None and adapter.started else "refused"}
    print(json.dumps(reply, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
