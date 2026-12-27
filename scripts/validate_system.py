#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Explicit disposable-container/VM tests. Refuses ordinary host execution.

The outer runner provisions a private Arch root directory and an ext4 image file;
QEMU runs without privileges, networking, shared directories or host disks. The
guest exercises the reviewed package or one explicitly selected test fixture.
This is not an installer or OS image.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

import validate_arch as native

ROOT = Path(__file__).resolve().parents[1]
MARKER = "WAFFLE_VM_RESULT="
BACKEND_CGROUP_TEST = "process::tests::delegated_cgroup_stops_detached_backend_descendants"


def command(args: list[str], *, timeout: int = 120, ok: bool = True, **kwargs) -> subprocess.CompletedProcess:
    result = subprocess.run(args, check=False, timeout=timeout, **kwargs)
    if ok and result.returncode != 0:
        # These are local test logs from fixed commands, not daemon logging.
        for output in (result.stdout, result.stderr):
            if output:
                print(output[:4096].decode(errors="replace") if isinstance(output, bytes) else output[:4096], flush=True)
    native.require(not ok or result.returncode == 0, f"System validation command failed: {Path(args[0]).name}.")
    return result


def require_container() -> None:
    native.require(sys.platform == "linux" and os.geteuid() == 0, "Outer validation requires disposable Linux container root.")
    native.require(Path("/.dockerenv").is_file() and os.environ.get("WAFFLE_DISPOSABLE_SYSTEM_TESTS") == "1", "Explicit disposable-container marker is required.")
    native.require(not Path("/var/run/docker.sock").exists(), "A mounted Docker socket is forbidden.")


def user_command(*args: str, ok: bool = True) -> subprocess.CompletedProcess:
    return command(["runuser", "-u", "waffle", "--", "env", "XDG_RUNTIME_DIR=/run/user/10001", "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/10001/bus", *args], capture_output=True, text=True, ok=ok)


def stage_guest_executable(source: Path, destination: Path) -> None:
    source_info = source.lstat()
    native.require(
        stat.S_ISREG(source_info.st_mode) and source_info.st_uid == 10001
        and bool(stat.S_IMODE(source_info.st_mode) & 0o111),
        "Built guest executable is not a user-owned executable file.",
    )
    native.require(destination.parent.is_dir() and not destination.parent.is_symlink(), "Guest executable destination is unsafe.")
    if destination.exists() or destination.is_symlink():
        native.require(
            not destination.is_symlink() and stat.S_ISREG(destination.lstat().st_mode),
            "Existing guest executable destination is unsafe.",
        )

    descriptor, temporary_name = tempfile.mkstemp(prefix=".wafflectl-", dir=destination.parent)
    temporary = Path(temporary_name)
    try:
        with os.fdopen(descriptor, "wb") as output_file, source.open("rb") as input_file:
            shutil.copyfileobj(input_file, output_file)
        os.chown(temporary, 0, 0)
        temporary.chmod(0o755)
        os.replace(temporary, destination)
    finally:
        temporary.unlink(missing_ok=True)

    installed = destination.lstat()
    native.require(
        stat.S_ISREG(installed.st_mode) and installed.st_uid == 0 and installed.st_gid == 0
        and stat.S_IMODE(installed.st_mode) == 0o755,
        "Guest executable permissions differ from the fixed root-owned executable contract.",
    )


def cargo_test_executable(output: str, manifest: Path, *, target_name: str = "waffle_package_engine",
                          target_kind: str = "lib") -> Path:
    """Select one exact test artifact for a fixed guest test target."""
    manifest = manifest.resolve()
    executables: list[Path] = []
    for line in output.splitlines():
        if not line.strip():
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError as error:
            raise native.ValidationError("Cargo test output was not valid JSON.") from error
        if not isinstance(message, dict) or message.get("reason") != "compiler-artifact":
            continue
        target = message.get("target")
        profile = message.get("profile")
        if not isinstance(target, dict) or not isinstance(profile, dict):
            continue
        kind = target.get("kind")
        if not isinstance(kind, list):
            continue
        try:
            artifact_manifest = Path(message["manifest_path"]).resolve()
        except (KeyError, TypeError, OSError):
            continue
        executable = message.get("executable")
        if (
            artifact_manifest == manifest
            and target.get("name") == target_name
            and kind == [target_kind]
            and target.get("test") is True
            and profile.get("test") is True
            and isinstance(executable, str)
            and executable
        ):
            executables.append(Path(executable))
    native.require(len(executables) == 1, "Cargo did not produce exactly one matching test executable.")
    return executables[0]


def require_guest() -> None:
    native.require(sys.platform == "linux" and os.geteuid() == 0, "Guest validation requires Linux root.")
    native.require("waffle.validation=1" in Path("/proc/cmdline").read_text().split(), "Test VM kernel marker is missing.")
    native.require(Path("/proc/1/comm").read_text().strip() == "systemd", "Guest PID 1 must be systemd.")
    virt = command(["systemd-detect-virt", "--vm"], capture_output=True, text=True)
    native.require(virt.stdout.strip() == "qemu", "Only the isolated QEMU guest is accepted.")


def user_cli(*args: str) -> dict:
    result = user_command("/usr/bin/waffle-client", *args)
    response = json.loads(result.stdout)
    native.require(response.get("outcome", {}).get("status") == "ok", "Installed client returned an error.")
    return response["outcome"]["data"]


def check_app_updates_unconfigured() -> str:
    result = user_command("/usr/bin/waffle-client", "updates", "flatpak", ok=False)
    native.require(result.returncode != 0, "Unconfigured app updates should fail.")
    native.check_missing_flatpak_remote(json.loads(result.stdout))
    return "unavailable"


def wire_health(version: int) -> dict:
    """Probe protocol refusal independently of the matching client's decoder."""
    probe = """import json, socket, sys
with socket.socket(socket.AF_UNIX) as connection:
    connection.settimeout(20)
    connection.connect('/run/user/10001/waffle/waffled.sock')
    connection.sendall((json.dumps({'version': int(sys.argv[1]), 'id': 71, 'operation': {'type': 'health'}}) + '\\n').encode())
    with connection.makefile('rb') as response:
        print(response.readline(1048576).decode(), end='')
"""
    return json.loads(user_command("python", "-c", probe, str(version)).stdout)


def unit(*args: str, ok: bool = True) -> subprocess.CompletedProcess:
    # TCG makes a full test lifecycle fit inside systemd's real 60-second
    # start-limit window. Clear only the disposable user's test counter before
    # explicit starts so lifecycle coverage is independent of emulator speed;
    # the packaged unit and its production start limit remain unchanged.
    if args and args[0] in ("start", "restart"):
        user_command("systemctl", "--user", "reset-failed", "waffled.service", ok=False)
    return user_command("systemctl", "--user", *args, ok=ok)


def wait_service() -> None:
    expires = time.monotonic() + 20
    while time.monotonic() < expires:
        if user_command("/usr/bin/waffle-client", "health", ok=False).returncode == 0:
            return
        time.sleep(0.1)
    raise native.ValidationError("Installed service did not become ready.")


def verify_upgrade_restart(previous_client: Path, before: str, old_api: int,
                           expected_upgrade: str, observations: dict) -> dict:
    """Check both same-protocol upgrades and the transition from API 1 to 2."""
    # The pre-restart client may fail because the new binary is incompatible.
    # Check after the restart, when its actual protocol is known.
    new_client = user_command("/usr/bin/waffle-client", "health", ok=False)
    before_restart = wire_health(native.API_VERSION)
    unit("restart", "waffled.service")
    wait_service()
    current = json.loads(user_command("/usr/bin/waffle-client", "health").stdout)
    new_api = current["version"]
    after = current["outcome"]["data"]["version"]
    native.require(after != before, "Restart did not load the upgraded binary version.")
    changed = new_api != old_api
    if changed:
        native.require(old_api == 1 and new_api == native.API_VERSION, "Unexpected API transition.")
        native.require(
            new_client.returncode != 0
            and before_restart["outcome"]["error"]["code"] == "unsupported_version",
            "API 1 daemon accepted API 2 before restart.",
        )
        native.require(wire_health(new_api)["outcome"]["status"] == "ok", "API 2 service did not answer after restart.")
        native.require(wire_health(old_api)["outcome"]["error"]["code"] == "unsupported_version", "API 2 daemon accepted API 1 after restart.")
        native.require(user_command(str(previous_client), "health", ok=False).returncode != 0, "Old client accepted the upgraded API.")
    else:
        native.require(
            new_client.returncode == 0
            and json.loads(new_client.stdout)["outcome"]["data"]["version"] == before,
            "Same-API client could not query the previous service before restart.",
        )
    if new_api == native.API_VERSION:
        query = user_command("/usr/bin/pacman", "-Q")
        native.require(not query.stderr, "The upgraded inventory query produced a diagnostic.")
        total = len(native.verify_inventory_pages(query.stdout.encode("utf-8"), user_cli))
        pages, remainder = divmod(total, native.PAGE_SIZE)
        observations["upgraded_installed_inventory"] = {
            "total": total, "page_size": min(total, native.PAGE_SIZE),
            "pages_checked": pages + int(bool(remainder)),
            "last_page_size": remainder or native.PAGE_SIZE, "matched_pacman": True,
        }
    return {
        "from": before, "to": after, "sha256": expected_upgrade, "automatic_restart": False,
        "api_before": old_api, "api_after": new_api, "cross_version_refusal_tested": changed,
    }


def delegated_unit(raw: str) -> Path:
    """Only inspect the disposable user's exact service cgroup."""
    match = re.fullmatch(
        r"0::(/user\.slice/user-10001\.slice/user@10001\.service/"
        r"(?:[a-zA-Z0-9_@.-]+\.slice/)*waffled\.service)\n?", raw)
    native.require(match is not None, "Unexpected packaged service cgroup.")
    return Path("/sys/fs/cgroup") / match[1][1:]


def active_reader(parent: Path, pid: int, executable: str) -> bool:
    """A worker may exit between directory enumeration and reading procfs."""
    for group in parent.glob(f"waffle-backend-{pid}-*"):
        native.require(re.fullmatch(rf"waffle-backend-{pid}-[1-9][0-9]*", group.name)
                       and not group.is_symlink(), "Unexpected service child.")
        try:
            members = (group / "cgroup.procs").read_text().splitlines()
        except FileNotFoundError:
            continue
        for value in members:
            native.require(value.isdecimal() and int(value) > 1 and int(value) != pid,
                           "Unexpected service child member.")
            proc = Path("/proc") / value
            try:
                if (proc / "exe").readlink() != Path(executable):
                    continue
                uid = (proc / "status").read_text()
                membership = (proc / "cgroup").read_text().strip()
            except (FileNotFoundError, ProcessLookupError):
                continue
            native.require("Uid:\t10001\t10001\t10001\t10001" in uid and "NoNewPrivs:\t1" in uid
                           and membership == f"0::/{group.relative_to('/sys/fs/cgroup')}",
                           "Backend escaped the delegated user context.")
            return True
    return False


def verify_delegated_reader() -> dict:
    """Observe a real pacman process in a short-lived service child."""
    pid = int(unit("show", "waffled.service", "-p", "MainPID", "--value").stdout)
    native.require(pid > 1, "Missing service process.")
    parent = delegated_unit(Path(f"/proc/{pid}/cgroup").read_text())
    native.require(parent.resolve(strict=True) == parent
                   and unit("show", "waffled.service", "-p", "Delegate", "--value").stdout.strip() == "yes",
                   "The installed service lacks cgroup delegation.")
    native.require(not list(parent.glob("waffle-backend-*")), "A child remains before a read.")
    # The search scans extra.db and lasts long enough to observe under TCG.
    # Retry only this read if the tool exits before the first sample.
    observed = False
    with ThreadPoolExecutor(max_workers=1) as pool:
        for _ in range(3):
            request = pool.submit(user_cli, "search", "system", "bash")
            while not request.done() and not observed:
                observed = active_reader(parent, pid, "/usr/bin/pacman")
                if not observed:
                    time.sleep(0.025)
            native.require(bool(request.result()["results"]["candidates"]),
                           "Delegated native search returned no results.")
            native.require(not list(parent.glob("waffle-backend-*")),
                           "Read returned before its cgroup was removed.")
            if observed:
                break
    native.require(observed, "Could not observe pacman inside the delegated child.")
    native.require(delegated_unit(Path(f"/proc/{pid}/cgroup").read_text()) == parent,
                   "The reader moved the daemon itself.")
    # Invoking the internal child entry point outside the unit cannot place
    # a process or supply an executable, even from the same ordinary account.
    refused = user_command("/usr/bin/waffled", "--delegated-read", "waffle-backend-1-1",
                           "1", '{"Read":"PacmanInstalled"}', ok=False)
    native.require(refused.returncode == 125 and not refused.stdout and not refused.stderr,
                   "The private launcher did not reject a direct invocation.")
    user_cli("health")
    return {"pacman_observed": True, "no_new_privileges": True, "child_removed": True,
            "same_daemon": True, "direct_launcher": "refused"}


def guest(*, check_upgrade: bool = False, flatpak_reads: bool = False) -> int:
    # Refusals must not enter cleanup/report paths that invoke guest tools.
    require_guest()
    if flatpak_reads:
        import validate_flatpak_reads
        validate_flatpak_reads.require_markers()
    report = {"schema_version": 1, "status": "failed", "observations": {}, "limitations": ["Direct-kernel QEMU boot, ext4 test disk: no GRUB, Btrfs recovery, desktop, installer or distribution upgrade validation.", "Local development archive uses normal pacman local-file policy; it is not a signed release repository."]}
    try:
        archive = Path("/opt/waffle-tests/package.pkg.tar.zst")
        expected = Path("/opt/waffle-tests/package.sha256").read_text().strip()
        native.require(hashlib.sha256(archive.read_bytes()).hexdigest() == expected, "Guest package checksum mismatch.")
        observations = report["observations"]
        report["versions"] = {name: native.version(name) for name in ("pacman", "systemctl")}
        observations["kernel"] = os.uname().release
        observations["package_sha256"] = expected
        command(["pacman", "-U", "--noconfirm", str(archive)])
        command(["pacman", "-Qkk", "waffle-foundation"])
        command(["loginctl", "enable-linger", "waffle"])
        command(["systemctl", "start", "user@10001.service"])
        native.require(unit("is-enabled", "waffled.service", ok=False).stdout.strip() == "disabled", "Package unexpectedly enabled its user service.")
        native.require(unit("is-active", "waffled.service", ok=False).returncode != 0, "Package unexpectedly started its user service.")
        observations["install_no_automatic_start_or_enable"] = "passed"
        unit("start", "waffled.service")
        wait_service()
        health = user_cli("health")
        native.require(health["mutations_enabled"] is False, "Service advertised mutations.")
        observations["default_user_service_health"] = "passed"
        # Software emulation makes a whole extra.db scan much slower than native
        # execution. Keep product defaults unchanged and explicitly configure the
        # test user before testing the emulated backend reads.
        config = Path("/home/waffle/waffled-validation.toml")
        config.write_text("backend_timeout_ms = 15000\nrequest_timeout_ms = 40000\n")
        os.chown(config, 10001, 10001)
        dropin = Path("/home/waffle/.config/systemd/user/waffled.service.d")
        dropin.mkdir(parents=True)
        (dropin / "validation.conf").write_text("[Service]\nExecStart=\nExecStart=/usr/bin/waffled --config /home/waffle/waffled-validation.toml\n")
        for directory in (dropin, dropin.parent, dropin.parent.parent, dropin.parent.parent.parent):
            os.chown(directory, 10001, 10001)
        os.chown(dropin / "validation.conf", 10001, 10001)
        unit("daemon-reload")
        unit("restart", "waffled.service")
        wait_service()
        observations["tcg_read_deadlines"] = {"backend_ms": 15000, "request_ms": 40000, "product_defaults_changed": False}
        native.require(user_cli("metadata", "system", "core/bash")["package"]["id"] == "core/bash", "Native metadata mismatch.")
        if check_upgrade:
            # Pre-upgrade packages can predate delegation.
            native.require(bool(user_cli("search", "system", "bash")["results"]["candidates"]),
                           "Native search returned no results.")
        else:
            observations["delegated_reader"] = verify_delegated_reader()
            observations["app_updates_without_remote"] = check_app_updates_unconfigured()
        observations["installed_systemd_user_service_and_reads"] = "passed"
        pid = int(unit("show", "waffled.service", "-p", "MainPID", "--value").stdout)
        status = Path(f"/proc/{pid}/status").read_text()
        native.require("Uid:\t10001\t10001\t10001\t10001" in status, "Service did not run as the ordinary test user.")
        native.require("NoNewPrivs:\t1" in status and "Seccomp:\t2" in status, "User manager did not apply privilege/syscall restrictions.")
        observations["ordinary_uid_no_new_privileges_seccomp"] = "passed"
        runtime = Path("/run/user/10001")
        path = runtime / "waffle/waffled.sock"
        native.require(stat.S_IMODE(runtime.stat().st_mode) == 0o700 and stat.S_IMODE(path.parent.stat().st_mode) == 0o700 and stat.S_IMODE(path.stat().st_mode) == 0o600, "Installed service permissions differ from contract.")
        # First test actual filesystem isolation, then expose this test-only socket
        # briefly to exercise kernel peer credentials independently of path access.
        probe = str(Path(__file__).with_name("probe_peer.py"))
        for user in ("other", "root"):
            result = command(["runuser", "-u", user, "--", "python", probe, str(path)], capture_output=True, text=True)
            native.require(json.loads(result.stdout)["result"] in ("filesystem_denied", "peer_denied"), "Unauthorized caller was accepted.")
        try:
            runtime.chmod(0o711)
            path.parent.chmod(0o711)
            path.chmod(0o666)
            for user in ("other", "root"):
                result = command(["runuser", "-u", user, "--", "python", probe, str(path)], capture_output=True, text=True)
                native.require(json.loads(result.stdout)["result"] == "peer_denied", "Kernel peer authorization failed.")
        finally:
            path.chmod(0o600)
            path.parent.chmod(0o700)
            runtime.chmod(0o700)
        user_cli("health")
        observations["real_other_user_and_root_denied"] = "passed"
        refusal = command(["/usr/bin/waffled"], ok=False, capture_output=True)
        native.require(refusal.returncode != 0, "Daemon accepted root execution.")
        lock = Path("/var/lib/pacman/db.lck")
        with lock.open("xb"):
            try:
                user_cli("metadata", "system", "core/bash")
                native.require(lock.is_file(), "Read-only service altered an external database lock.")
            finally:
                lock.unlink()
        observations["external_database_lock_preserved"] = "passed (read only; no active transaction simulated)"
        unit("enable", "waffled.service")
        native.require(unit("is-enabled", "waffled.service").stdout.strip() == "enabled", "Explicit user enablement failed.")
        unit("restart", "waffled.service")
        wait_service()
        unit("stop", "waffled.service")
        native.require(not path.exists(), "systemd stop left the service socket.")
        unit("start", "waffled.service")
        wait_service()
        # Reinstall uses the exact checksum-verified package; no fake version bump.
        command(["pacman", "-U", "--noconfirm", str(archive)])
        user_cli("health")
        command(["pacman", "-Qkk", "waffle-foundation"])
        upgrade = Path("/opt/waffle-tests/upgrade.pkg.tar.zst")
        # A prepared root may still contain a previous upgrade fixture.
        # Only install an upgrade explicitly requested for this boot.
        if check_upgrade:
            expected_upgrade = upgrade.with_suffix(".sha256").read_text().strip()
            native.require(hashlib.sha256(upgrade.read_bytes()).hexdigest() == expected_upgrade, "Upgrade package checksum mismatch.")
            before = user_cli("health")["version"]
            # Preserve the old matching client: an API-version upgrade can replace
            # the on-disk client while the old daemon deliberately keeps running.
            previous_client = Path("/opt/waffle-tests/client-before-upgrade")
            native.require(not previous_client.exists(), "Previous-client fixture already exists.")
            shutil.copy2("/usr/bin/waffle-client", previous_client)
            command(["pacman", "-U", "--noconfirm", str(upgrade)])
            command(["pacman", "-Qkk", "waffle-foundation"])
            # The existing process remains alive until the user's explicit
            # restart; the package has no implicit service-restart hook.
            previous_health = json.loads(user_command(str(previous_client), "health").stdout)
            native.require(previous_health["outcome"]["data"]["version"] == before, "Upgrade unexpectedly restarted the user's service.")
            old_api = previous_health["version"]
            observations["package_upgrade"] = verify_upgrade_restart(
                previous_client, before, old_api, expected_upgrade, observations,
            )
            observations["delegated_reader"] = verify_delegated_reader()
            observations["app_updates_without_remote"] = check_app_updates_unconfigured()
        else:
            observations["package_upgrade"] = "not tested (no second version supplied)"
        if flatpak_reads:
            observations["packaged_flatpak_updates"] = validate_flatpak_reads.run()
        unit("stop", "waffled.service")
        unit("disable", "waffled.service")
        native.require(not path.exists(), "Final stop left the service socket.")
        observations["enable_restart_stop_start_disable_and_reinstall"] = "passed"
        command(["pacman", "-R", "--noconfirm", "waffle-foundation"])
        native.require(not Path("/usr/bin/waffled").exists() and not Path("/usr/bin/waffle-client").exists() and not Path("/usr/bin/waffle-upgrade-preview").exists() and not Path("/usr/lib/systemd/user/waffled.service").exists(), "Package removal left managed executable/unit files.")
        native.require(command(["pacman", "-Q", "waffle-foundation"], ok=False, capture_output=True).returncode != 0, "Removed package still registered.")
        unit("daemon-reload")
        command(["loginctl", "disable-linger", "waffle"])
        observations["pacman_removal"] = "passed"
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        command(["journalctl", "--no-pager", "-n", "80"], ok=False)
        return 1
    finally:
        print(MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)


def check_polkit_evidence(observations: dict) -> None:
    """Verify the decision order and both stale paths, including JSON types."""
    expected = {
        "subject": "system-bus-unique-name",
        "decisions": ["denied", "cancelled", "dismissed", "allowed", "allowed"],
        "denial_and_cancellation_unchanged": True,
        "refusals": ["root", "other-user", "same-uid-other-connection", "duplicate", "wrong-signature",
                     "unknown-method", "altered-plan", "signed-repository-change", "cancelled", "replay"],
        "disconnect": "discarded",
        "after_grant": {"changed_signed_database": "stale", "commits": 0, "replay": "unknown"},
        "overlapping_reviews": {"connections": 2, "commits": 1, "policy_checks": 1,
                                "second": "stale", "replay": "unknown"},
        "commits": 1, "package": "waffle-upgrade-fixture", "installed": "2.0-1",
        "journal": "committed", "challenge": "process-scoped-agent-dismissed",
        "interactive_authentication": False, "credentials_requested": False,
    }
    native.require(json.dumps(observations, sort_keys=True) == json.dumps(expected, sort_keys=True),
                   "Missing or invalid polkit evidence.")


def check_upgrade_evidence(observations: dict) -> None:
    """Reject stale or partial guest output even if a process returns success."""
    common = {"verified_packages": 2, "native_database_check": "passed",
              "missing_cache_refused": True, "partial_review_refused": True}
    required = {
        "signatures": {"database": "required", "package": "required",
                       "missing_and_mismatched_refused": True, "before_journal_and_progress": True},
        "cache_refusals_before_commit": ["PGPSIG", "CSIZE", "ISIZE", "ARCH", "missing-archive"],
        "dependency_install": {**common, "runtime": "waffle-runtime-legacy",
                               "removed": None, "reviewed_rows": 4},
        "dependency_failures": ["signed-metadata-disagreement", "unsatisfied-requirement"],
        "isolated_failures": {
            "no-space": {"available_blocks": 0, "exit": 21, "progress_events": 0,
                         "journal_unchanged": True, "state_unchanged": True},
            "file-conflict": {"exit": 25, "events": ["commit_started", "recovery_required"],
                              "journal": "failed", "database_and_files_preserved": True,
                              "retry_blocked": True, "cli_exit": 5},
        },
        "runtime_replacement": {**common, "runtime": "waffle-runtime-current",
                                "removed": "waffle-runtime-legacy", "reviewed_rows": 6},
        "live_commit_exclusion": {"existing_owner_alive": True, "same_lock_and_journal": True,
                                  "competing_request_exit": 25, "competing_progress_events": 0},
    }
    for name, expected in required.items():
        # Python equality accepts True as 1 and False as 0. This check
        # requires the exact JSON types for counters and boolean outcomes.
        native.require(json.dumps(observations.get(name), sort_keys=True)
                       == json.dumps(expected, sort_keys=True),
                       f"Missing or invalid {name} evidence.")


def authorized_upgrade_guest() -> int:
    require_guest()
    native.require("waffle.upgrade-test=1" in Path("/proc/cmdline").read_text().split(),
                   "Authorized-upgrade VM marker is missing.")
    report = {"schema_version": 1, "status": "failed", "observations": {}}
    try:
        result = command([
            sys.executable, "/opt/waffle-tests/validate_authorized_upgrade_guest.py",
            "--guest", "--helper", "/opt/waffle-tests/waffle-vm-upgrade",
        ], timeout=820, capture_output=True, text=True, ok=False)
        native.require(len(result.stdout) <= 65536, "The guest fixture report is too large.")
        fixture = json.loads(result.stdout)
        native.require(isinstance(fixture, dict), "The guest fixture report has an invalid shape.")
        native.require(
            result.returncode == 0 and fixture.get("status") == "passed"
            and isinstance(fixture.get("observations"), dict),
            str(fixture.get("error", "The authorized-upgrade guest fixture failed.")),
        )
        check_upgrade_evidence(fixture["observations"])
        report["observations"] = fixture["observations"]
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, ValueError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        return 1
    finally:
        print(MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)


def backend_cgroup_guest() -> int:
    require_guest()
    native.require(
        "waffle.backend-cgroup=1" in Path("/proc/cmdline").read_text().split(),
        "Backend-cgroup VM marker is missing.",
    )
    report = {"schema_version": 1, "status": "failed", "observations": {}}
    try:
        executable = Path("/opt/waffle-tests/waffle-package-engine-tests")
        executable_info = executable.lstat()
        native.require(
            stat.S_ISREG(executable_info.st_mode)
            and executable_info.st_uid == 0
            and executable_info.st_gid == 0
            and stat.S_IMODE(executable_info.st_mode) == 0o755,
            "Staged package-engine test executable differs from the root-owned contract.",
        )
        result = command(
            [
                "systemd-run", "--wait", "--pipe", "--quiet",
                "--uid=waffle", "--property=Delegate=yes",
                "--property=Type=exec", "--property=RuntimeMaxSec=120",
                "--unit=waffle-backend-cgroup-test.service",
                "--collect",
                str(executable), BACKEND_CGROUP_TEST,
                "--ignored", "--exact", "--nocapture",
            ],
            timeout=300,
            capture_output=True,
            text=True,
            ok=False,
        )
        stdout = result.stdout or ""
        stderr = result.stderr or ""
        captured = f"stdout:\n{stdout}\nstderr:\n{stderr}"
        captured_bytes = captured.encode("utf-8", errors="replace")
        observations = report["observations"]
        observations["delegated_cgroup_test"] = {
            "test": BACKEND_CGROUP_TEST,
            "unit": "waffle-backend-cgroup-test.service",
            "exit_code": result.returncode,
            "output": captured_bytes[-8192:].decode("utf-8", errors="replace"),
            "output_truncated": len(captured_bytes) > 8192,
        }
        native.require(len(captured_bytes) <= 65536, "Delegated-cgroup test output exceeded the fixed capture limit.")
        passed_summary = re.search(
            r"(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in [0-9.]+s\s*$",
            captured,
        )
        native.require(
            result.returncode == 0 and passed_summary is not None
            and "delegated_cgroup_stops_detached_backend_descendants: PASS" in stdout,
            "Delegated-cgroup test did not report a completed fixture and exactly one passed test.",
        )
        observations["delegated_cgroup_test"]["status"] = "passed"
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, ValueError, subprocess.SubprocessError) as error:
        report["error"] = str(error)
        return 1
    finally:
        print(MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)


def guest_memory_mib() -> int:
    """Parse a bounded numeric setting without accepting extra QEMU arguments."""
    memory = os.environ.get("WAFFLE_TEST_VM_MEMORY_MIB", "1024")
    native.require(memory in {"512", "640", "768", "896", "1024"}, "Unsupported VM memory setting.")
    return int(memory)


def outer(
    archive: Path | None,
    upgrade: Path | None = None,
    *,
    authorized_upgrade: bool = False,
    polkit_upgrade: bool = False,
    backend_cgroup: bool = False,
    flatpak_transactions: bool = False,
    flatpak_reads: bool = False,
) -> int:
    require_container()
    guest_memory = guest_memory_mib()
    special = sum((authorized_upgrade, polkit_upgrade, backend_cgroup, flatpak_transactions))
    native.require(special <= 1, "Select only one special VM fixture.")
    native.require(not flatpak_reads or (archive is not None and not special),
                   "Flatpak read validation requires a package boot.")
    use_flatpak = flatpak_transactions or flatpak_reads
    if special:
        native.require(archive is None and upgrade is None, "Special fixtures use fixed sources.")
    else:
        native.require(archive is not None and archive.is_file() and archive.name.endswith(".pkg.tar.zst"),
                       "Supply a local development package.")
    native.require(upgrade is None or (upgrade.is_file() and upgrade.name.endswith(".pkg.tar.zst")), "Supply a second local development package for upgrade testing.")
    # Keep downloads outside the test user's private home so pacman's separate
    # download UID can traverse the path without weakening home permissions.
    workspace = Path("/var/tmp/waffle-vm-tests") / dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    # libalpm's unprivileged downloader needs traversal during provisioning.
    # Every run gets a fresh directory; partially provisioned roots are preserved.
    workspace.mkdir(mode=0o755, parents=True)
    print(f"VM evidence directory: {workspace}", flush=True)
    # The ordinary-user cgroup test uses the same base packages as a package
    # boot. Only the explicit CLI fixture needs sudo. Never stage the guest
    # polkit policy into the template used for any other boot.
    upgrade_fixture = authorized_upgrade or polkit_upgrade
    checkpoint = ROOT / ".local" / (
        "prepared-flatpak-vm-root.json" if use_flatpak
        else "prepared-polkit-vm-root.json" if polkit_upgrade
        else "prepared-upgrade-vm-root.json" if authorized_upgrade else "prepared-vm-root.json"
    )
    if checkpoint.exists():
        native.require(not checkpoint.is_symlink() and checkpoint.stat().st_uid == 0 and not checkpoint.stat().st_mode & 0o022, "Unsafe prepared-root checkpoint.")
        saved = json.loads(checkpoint.read_text())
        rootfs = Path(saved["root"]).resolve(strict=True)
        native.require(rootfs.name == "root" and rootfs.parent.parent == Path("/var/tmp/waffle-vm-tests") and rootfs.stat().st_uid == 0, "Prepared root is outside disposable test storage.")
        native.require(saved["kernel_sha256"] == hashlib.sha256(next(Path("/usr/lib/modules").glob("*/vmlinuz")).read_bytes()).hexdigest(), "Prepared-root kernel differs from the test image.")
        # A root template is never booted: only an image populated from it is.
        # Retain reports while reclaiming an exact superseded failed-test disk.
        previous = rootfs.parent / "root.ext4"
        previous_report = rootfs.parent / "validation.json"
        if previous.exists() and previous_report.exists() and json.loads(previous_report.read_text())["status"] == "failed":
            native.require(stat.S_ISREG(previous.lstat().st_mode) and previous.stat().st_uid == 10001, "Unsafe superseded disk path.")
            previous.unlink()
    else:
        rootfs = workspace / "root"
        rootfs.mkdir()
        for name in ("var/lib/pacman", "var/cache/pacman/pkg", "dev", "proc", "sys", "run", "tmp"):
            (rootfs / name).mkdir(parents=True, exist_ok=True)
        (rootfs / "tmp").chmod(0o1777)
        os.mknod(rootfs / "dev/null", stat.S_IFCHR | 0o666, os.makedev(1, 3))
        # Container preservation rules must not omit the new guest's config.
        provision_config = workspace / "pacman-provision.conf"
        provision_config.write_text("\n".join(line for line in Path("/etc/pacman.conf").read_text().splitlines() if not (line.lstrip().startswith("NoExtract") and ("etc/pacman.conf" in line or "etc/pacman.d/mirrorlist" in line))) + "\n")
        # Container images may retain public trust data while stripping the
        # disposable local master secret. Initialize only this container's
        # keyring and import the image's packaged Arch trust roots. Signature
        # verification stays enabled; no keyserver or host keyring is used.
        command(["pacman-key", "--init"])
        command(["pacman-key", "--populate", "archlinux"])
        packages = ["base", "linux", "python"]
        if use_flatpak:
            packages.extend(["flatpak", "python-gobject", "gnupg"])
        if authorized_upgrade:
            packages.extend(["sudo", "zstd", "gnupg"])
        if polkit_upgrade:
            packages.extend(["polkit", "python-gobject", "zstd", "gnupg"])
        command(["pacman", "--config", str(provision_config), "--root", str(rootfs), "--dbpath", str(rootfs / "var/lib/pacman"), "--cachedir", "/var/cache/pacman/pkg", "--gpgdir", "/etc/pacman.d/gnupg", "-Sy", "--noconfirm", *packages], timeout=900)
        command(["chroot", str(rootfs), "systemd-sysusers"])
        (rootfs / "etc/waffle-empty-skel").mkdir()
        for user, uid in (("waffle", 10001), ("other", 10002)):
            command(["chroot", str(rootfs), "useradd", "--create-home", "--skel", "/etc/waffle-empty-skel", "--uid", str(uid), user])
    native.require((rootfs / "etc/pacman.conf").is_file() and (rootfs / "etc/pacman.d/mirrorlist").is_file(), "Guest package-manager configuration was not installed.")
    tests = rootfs / "opt/waffle-tests"
    tests.mkdir(parents=True, exist_ok=True)
    test_scripts = ["validate_arch.py", "validate_system.py", "probe_peer.py"]
    if flatpak_reads:
        test_scripts.extend(["validate_flatpak_reads.py", "flatpak_vm.py",
                             "flatpak_vm_fixture.py", "flatpak_vm_http.py"])
    if upgrade_fixture:
        test_scripts.extend(["validate_authorized_upgrade_guest.py", "vm_upgrade_packages.py"])
    if authorized_upgrade:
        test_scripts.extend(["validate_upgrade_dependencies.py", "validate_upgrade_failures.py"])
    if polkit_upgrade:
        import validate_polkit_guest
        validate_polkit_guest.stage(rootfs)
        test_scripts.extend(["validate_polkit_guest.py", "polkit_vm_review.py", "polkit_vm_dismiss.py"])
    for name in test_scripts:
        shutil.copyfile(ROOT / "scripts" / name, tests / name)
    if flatpak_transactions:
        import validate_flatpak_guest
        validate_flatpak_guest.stage(tests, workspace)
    if authorized_upgrade:
        cargo_target = workspace / "cargo-target"
        cargo_target.mkdir(mode=0o700)
        os.chown(cargo_target, 10001, 10001)
        command([
            "runuser", "-u", "waffle", "--", "env", "CARGO_HOME=/home/waffle/.cargo",
            "cargo", "build", "--manifest-path", str(ROOT / "crates/waffle-client/Cargo.toml"),
            "--locked", "--features", "vm-upgrade-cli", "--bin", "wafflectl",
            "--target-dir", str(cargo_target),
        ], timeout=900, capture_output=True, text=True, cwd=ROOT)
        stage_guest_executable(cargo_target / "debug/wafflectl", tests / "wafflectl")

    if upgrade_fixture:
        helper = tests / "waffle-vm-upgrade"
        command([
            "/usr/bin/cc", "-std=c17", "-Wall", "-Wextra", "-Werror", "-O2",
            "-DWAFFLE_VM_UPGRADE=1",
            '-DWAFFLE_PACMAN_CONF="/var/lib/waffle-upgrade-test/pacman.conf"',
            str(ROOT / "crates/waffle-package-engine/native/upgrade_preview.c"),
            "-o", str(helper), "-lalpm",
        ], capture_output=True, text=True)
        helper.chmod(0o755)
    if backend_cgroup:
        cargo_target = workspace / "cargo-target"
        cargo_target.mkdir(mode=0o700)
        os.chown(cargo_target, 10001, 10001)
        build = command(
            [
                "runuser", "-u", "waffle", "--", "env",
                "CARGO_HOME=/home/waffle/.cargo",
                "cargo", "test", "-p", "waffle-package-engine", "--lib",
                "--locked", "--no-run", "--message-format=json",
                "--target-dir", str(cargo_target),
            ],
            timeout=900,
            capture_output=True,
            text=True,
            cwd=ROOT,
        )
        executable = cargo_test_executable(
            build.stdout,
            ROOT / "crates/waffle-package-engine/Cargo.toml",
        )
        native.require(
            executable.resolve(strict=True).is_relative_to(cargo_target.resolve(strict=True)),
            "Cargo test executable is outside the private target directory.",
        )
        stage_guest_executable(executable, tests / "waffle-package-engine-tests")
    package_hash = upgrade_hash = None
    if archive is not None:
        package_hash = hashlib.sha256(archive.read_bytes()).hexdigest()
        shutil.copyfile(archive, tests / "package.pkg.tar.zst")
        (tests / "package.sha256").write_text(package_hash + "\n")
    if upgrade is not None:
        upgrade_hash = hashlib.sha256(upgrade.read_bytes()).hexdigest()
        shutil.copyfile(upgrade, tests / "upgrade.pkg.tar.zst")
        (tests / "upgrade.pkg.tar.sha256").write_text(upgrade_hash + "\n")
    unit_path = rootfs / "etc/systemd/system/waffle-validation.service"
    guest_mode = (
        "--guest-flatpak-transactions" if flatpak_transactions
        else "--guest-authorized-upgrade" if authorized_upgrade
        else "--guest-polkit-upgrade" if polkit_upgrade
        else "--guest-backend-cgroup" if backend_cgroup
        else "--guest --check-upgrade" if upgrade is not None
        else "--guest"
    )
    if flatpak_reads:
        guest_mode += " --flatpak-reads"
    service_limit = 1680 if flatpak_transactions else 960 if use_flatpak or upgrade_fixture else 600
    unit_path.write_text("[Unit]\nDescription=Disposable Waffle validation\nWants=systemd-logind.service\nAfter=systemd-logind.service\n[Service]\nType=oneshot\n"
                         f"ExecStart=/usr/bin/python -u /opt/waffle-tests/validate_system.py {guest_mode}\n"
                         f"TimeoutStartSec={service_limit}\nStandardOutput=journal+console\nStandardError=journal+console\n[Install]\nWantedBy=multi-user.target\n")
    wants = rootfs / "etc/systemd/system/multi-user.target.wants"
    wants.mkdir(parents=True, exist_ok=True)
    if not (wants / unit_path.name).exists():
        (wants / unit_path.name).symlink_to("../" + unit_path.name)
    (rootfs / "etc/machine-id").write_text("")
    (rootfs / "etc/hostname").write_text("waffle-validation\n")
    kernel = next(Path("/usr/lib/modules").glob("*/vmlinuz"))
    shutil.copyfile(kernel, workspace / "vmlinuz")
    checkpoint.parent.mkdir(parents=True, exist_ok=True)
    checkpoint.write_text(json.dumps({"root": str(rootfs), "kernel_sha256": hashlib.sha256(kernel.read_bytes()).hexdigest()}) + "\n")
    config = workspace / "mkinitcpio.conf"
    config.write_text('MODULES=(virtio_pci virtio_blk ext4)\nBINARIES=()\nFILES=()\nHOOKS=(base udev modconf block filesystems)\nCOMPRESSION="zstd"\n')
    command(["mkinitcpio", "-c", str(config), "-k", kernel.parent.name, "-g", str(workspace / "initramfs.img")], timeout=180)
    (workspace / "initramfs.img").chmod(0o644)
    disk = workspace / "root.ext4"
    with disk.open("xb") as output:
        output.truncate(3 * 1024 ** 3)
    command(["mke2fs", "-q", "-t", "ext4", "-F", "-d", str(rootfs), str(disk)], timeout=180)
    for path in (workspace, disk):
        os.chown(path, 10001, 10001)
    workspace.chmod(0o700)
    # Drop supplementary groups and IDs before emulation. TCG needs no /dev/kvm,
    # host device, privileged container, bind mount, network or forwarded port.
    kernel_args = "root=/dev/vda rw console=ttyS0 panic=-1 waffle.validation=1 systemd.show_status=1"
    if upgrade_fixture:
        kernel_args += " waffle.upgrade-test=1"
    if polkit_upgrade:
        kernel_args += " waffle.polkit-test=1"
    if backend_cgroup:
        kernel_args += " waffle.backend-cgroup=1"
    if use_flatpak:
        kernel_args += " waffle.flatpak-test=1"
    if flatpak_reads:
        kernel_args += " waffle.flatpak-reads=1"
    with (workspace / "serial.log").open("wb") as log:
        # A small guest alone does not bound QEMU's dynamic translation
        # cache. Limit both for low-memory laptops and yield to other work.
        result = command(["/usr/bin/nice", "-n", "15", "qemu-system-x86_64", "-machine", "q35",
                          "-accel", "tcg,tb-size=128", "-cpu", "max", "-m", str(guest_memory), "-smp", "2",
                          "-nodefaults", "-no-reboot", "-display", "none", "-serial", "stdio",
                          "-monitor", "none", "-nic", "none", "-kernel", str(workspace / "vmlinuz"),
                          "-initrd", str(workspace / "initramfs.img"), "-append", kernel_args,
                          "-drive", f"file={disk},format=raw,if=virtio"],
                         timeout=service_limit + 300,
                         user=10001, group=10001, extra_groups=[], stdout=log,
                         stderr=subprocess.STDOUT, ok=False)
    serial = (workspace / "serial.log").read_text(errors="replace")
    records = [line.split(MARKER, 1)[1] for line in serial.splitlines() if MARKER in line]
    native.require(result.returncode == 0 and len(records) == 1, "VM did not complete exactly one validation report; inspect serial.log.")
    if package_hash is not None:
        import package_vm_evidence
        report = package_vm_evidence.parse_report(
            records[0], package_hash=package_hash, upgrade_hash=upgrade_hash, flatpak_reads=flatpak_reads,
        )
    else:
        report = json.loads(records[0])
    if authorized_upgrade or polkit_upgrade:
        native.require(isinstance(report, dict) and type(report.get("schema_version")) is int
                       and report["schema_version"] == 1 and isinstance(report.get("observations"), dict),
                       "Invalid upgrade guest report.")
        if report.get("status") == "passed":
            check = check_polkit_evidence if polkit_upgrade else check_upgrade_evidence
            check(report["observations"])
    report["guest_memory_mib"] = guest_memory
    report["translation_cache_mib"] = 128
    report["qemu"] = command(["qemu-system-x86_64", "--version"], capture_output=True, text=True).stdout.strip()
    (workspace / "validation.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2), flush=True)
    return 0 if report["status"] == "passed" else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--guest", action="store_true")
    target.add_argument("--guest-authorized-upgrade", action="store_true", help=argparse.SUPPRESS)
    target.add_argument("--guest-polkit-upgrade", action="store_true", help=argparse.SUPPRESS)
    target.add_argument("--polkit-upgrade", action="store_true", help="Test consent and caller identity in an isolated signed-upgrade guest.")
    target.add_argument("--guest-flatpak-transactions", action="store_true", help=argparse.SUPPRESS)
    target.add_argument("--flatpak-transactions", action="store_true", help="Run the signed per-user Flatpak lifecycle in QEMU.")
    target.add_argument("--guest-backend-cgroup", action="store_true", help=argparse.SUPPRESS)
    target.add_argument("--authorized-upgrade", action="store_true", help="Run the upgrade fixture in an isolated QEMU guest.")
    target.add_argument("--backend-cgroup", action="store_true", help="Run the delegated-backend-cgroup test in an isolated QEMU guest.")
    target.add_argument("--package", type=Path)
    parser.add_argument("--flatpak-reads", action="store_true",
                        help="Exercise app updates and user/system separation with a local package.")
    parser.add_argument("--check-upgrade", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--upgrade", type=Path, help="Optional second reviewed local package, for real version-upgrade testing.")
    args = parser.parse_args()
    try:
        native.require(not args.flatpak_reads or args.guest or args.package is not None,
                       "--flatpak-reads requires --package.")
        native.require(args.guest or not args.check_upgrade, "--check-upgrade requires the package guest.")
        if args.guest:
            native.require(args.upgrade is None, "Guest package paths are fixed by the outer runner.")
            return guest(check_upgrade=args.check_upgrade, flatpak_reads=args.flatpak_reads)
        if args.guest_authorized_upgrade or args.authorized_upgrade:
            native.require(args.upgrade is None, "Authorized-upgrade fixtures use fixed package sources.")
            if args.guest_authorized_upgrade:
                return authorized_upgrade_guest()
            return outer(None, authorized_upgrade=True)
        if args.guest_polkit_upgrade or args.polkit_upgrade:
            native.require(args.upgrade is None, "Polkit tests use fixed guest sources.")
            if args.guest_polkit_upgrade:
                import validate_polkit_guest
                return validate_polkit_guest.guest()
            return outer(None, polkit_upgrade=True)
        if args.guest_flatpak_transactions or args.flatpak_transactions:
            native.require(args.upgrade is None, "Flatpak tests use fixed guest sources.")
            if args.guest_flatpak_transactions:
                import validate_flatpak_guest
                return validate_flatpak_guest.guest()
            return outer(None, flatpak_transactions=True)
        if args.guest_backend_cgroup:
            native.require(args.upgrade is None, "Backend-cgroup fixtures use fixed test sources.")
            return backend_cgroup_guest()
        if args.backend_cgroup:
            native.require(args.upgrade is None, "Backend-cgroup fixtures use fixed test sources.")
            return outer(None, backend_cgroup=True)
        return outer(args.package.resolve(), args.upgrade.resolve() if args.upgrade else None,
                     flatpak_reads=args.flatpak_reads)
    except (native.ValidationError, OSError, ValueError, StopIteration, subprocess.SubprocessError) as error:
        print(str(error), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
