#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Provision only the disposable test files and run the ordinary-user test in QEMU."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import selectors
import shutil
import socket
import stat
import struct
import subprocess
import time

import validate_arch as native
import validate_system as vm

TEST = "signed_flatpak_lifecycle"
PHASES = ("full-review-required", "client-reconnected", "signed-install",
          "permission-changes-reviewed", "permission-override-refused", "global-override-refused",
          "failed-download", "reapproved-update", "update-stopped-before-deployment",
          "verified-removal", "reconciled-journal", "external-runtime-change",
          "failed-install-no-deployment", "interrupted-after-runtime",
          "partial-inventory-verified", "partial-install-quarantined", "remote-change-refused",
          "repair-requires-consent", "missing-app-repaired", "original-install-reconciled")
TRANSFERS = ("install", "failed_update", "updated", "stopped_update", "failed_install", "partial_install", "repair")


def stage(tests: Path, workspace: Path) -> None:
    vm.require_container()
    target = workspace / "cargo-target"
    target.mkdir(mode=0o700)
    os.chown(target, 10001, 10001)
    result = vm.command([
        "runuser", "-u", "waffle", "--", "env", "CARGO_HOME=/home/waffle/.cargo",
        "CARGO_BUILD_JOBS=1", "cargo", "test", "-p", "waffle-transactions",
        "--test", "flatpak_vm", "--locked", "--no-run", "--message-format=json",
        "--target-dir", str(target),
    ], capture_output=True, text=True, timeout=900, cwd=vm.ROOT)
    executable = vm.cargo_test_executable(
        result.stdout, vm.ROOT / "crates/waffle-transactions/Cargo.toml",
        target_name="flatpak_vm", target_kind="test")
    native.require(executable.resolve(strict=True).is_relative_to(target.resolve(strict=True)),
                   "Flatpak test artifact is outside its temporary target directory.")
    vm.stage_guest_executable(executable, tests / "waffle-flatpak-tests")
    for name in ("validate_flatpak_guest.py", "flatpak_vm.py", "flatpak_vm_fixture.py", "flatpak_vm_http.py"):
        destination = tests / name
        native.require(not destination.is_symlink(), "Unsafe Flatpak guest script target.")
        shutil.copyfile(vm.ROOT / "scripts" / name, destination)
        destination.chmod(0o644)


def parse_result(result: subprocess.CompletedProcess) -> dict:
    text = result.stdout or ""
    native.require(len(text) <= 65536 and result.returncode == 0
                   and text.splitlines().count(f"{TEST}: BEGIN") == 1
                   and text.splitlines().count(f"{TEST}: PASS") == 1
                   and re.search(r"(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;", text)
                   and tuple(re.findall(r"(?m)^phase: (.+)$", text)) == PHASES,
                   "Flatpak lifecycle test did not complete all phases.")
    _, _, evidence = text.partition(f"{TEST}: BEGIN\n")
    evidence, end, _ = evidence.partition(f"{TEST}: PASS\n")
    native.require(end and tuple(re.findall(r"(?m)^phase: (.+)$", evidence)) == PHASES,
                   "Missing or out-of-order Flatpak lifecycle markers.")
    counts = re.findall(r"(?m)^Flatpak completed (\d+) operations, reported (\d+) bytes, served (\d+) bytes$", evidence)
    native.require([int(n) for n, _, _ in counts] == [2, 1, 1, 1], "Unexpected operation counts.")
    payloads = [int(n) for _, _, n in counts]
    native.require(payloads[0] >= 384 * 1024 and payloads[1] >= 384 * 1024 and payloads[2] == 0
                   and payloads[3] < 384 * 1024
                   and evidence.splitlines().count("Flatpak payload refused by fixture") == 2
                   and evidence.splitlines().count("Flatpak worker interrupted after runtime deployment") == 1,
                   "Missing HTTP transfer or refusal evidence.")
    staged = re.findall(r"(?m)^Flatpak staged (\d+) bytes before override refusal$", evidence)
    native.require(len(staged) == 1 and int(staged[0]) >= 384 * 1024,
                   "Missing staged download and override refusal evidence.")
    live = re.findall(r"(?m)^live progress: event (\d+), operation (\d+), bytes (\d+)$", evidence)
    native.require(len(live) == len(TRANSFERS) and all(int(seq) > 0 for seq, _, _ in live)
                   and [int(op) for _, op, _ in live] == [2, 1, 1, 1, 2, 2, 1]
                   and all(int(live[index][2]) > 0 for index in (0, 2, 3, 5)),
                   "The reconnected client did not observe live progress.")
    return {
        "phases": list(PHASES),
        "live_progress": [
            {"transfer": label, "event": int(seq), "operation": int(op), "bytes": int(size)}
            for label, (seq, op, size) in zip(TRANSFERS, live, strict=True)
        ],
        "scope": "user",
        "signature_verification": "enabled",
        "operation_counts": [int(n) for n, _, _ in counts],
        "reported_transferred_bytes": [int(n) for _, n, _ in counts],
        "served_payload_bytes": payloads,
        "refused_payloads": 2,
        "stopped_update": {"during_download": "app_override", "staged_payload_bytes": int(staged[0]),
                           "deployed": False, "verified_after_restoring_override": "unchanged"},
        "failed_install": {"deployed_refs": 0, "verified_unchanged": True, "new_consent": True},
        "partial_install": {"runtime_present": True, "app_present": False,
                            "interrupted_after_runtime": True,
                            "blocked_after_restart": True, "inspection_after_restart": "matched"},
        "repair": {"consent_after_restart": "required", "applied": ["app"],
                   "runtime": "unchanged", "original_after_restart": "reconciled_applied"},
    }


SOCKET = Path("/home/waffle/flatpak-http-test/run/transactions-test.sock")
# The probe does not read a response or send a request. Its only success path
# is a permission error on connect while running under the second guest UID.
OTHER_PROBE = """
import os, socket, sys
if os.getuid() != 10002 or os.geteuid() != 10002 or os.getgroups() or os.getegid() != 10002:
    sys.exit(2)
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
    stream.settimeout(5)
    try:
        stream.connect(sys.argv[1])
    except PermissionError:
        sys.exit(0)
    sys.exit(1)
"""


def check_peers() -> dict[str, str]:
    """Check both layers of isolation without relaxing any filesystem mode."""
    native.require(SOCKET.resolve(strict=True) == SOCKET, "Unexpected test socket path.")
    for path, mode, kind in ((SOCKET.parent.parent, 0o700, stat.S_ISDIR),
                             (SOCKET.parent, 0o700, stat.S_ISDIR),
                             (SOCKET, 0o600, stat.S_ISSOCK)):
        info = path.lstat()
        native.require(info.st_uid == 10001 and kind(info.st_mode)
                       and stat.S_IMODE(info.st_mode) == mode, "Unexpected test socket permissions.")
    # This probe needs a separate OS identity, not a PAM session. Starting
    # a second user manager on an emulated, memory-limited guest can stall.
    result = vm.command(["/usr/bin/python", "-I", "-S", "-c", OTHER_PROBE, str(SOCKET)],
                        user=10002, group=10002, extra_groups=[], timeout=40,
                        ok=False, capture_output=True)
    native.require(result.returncode == 0 and not result.stdout and not result.stderr,
                   "Second guest user was not denied by the filesystem.")
    # Root can reach the private path in the guest. The server must close the
    # socket on peer credentials alone, before reading a single request byte.
    native.require(os.getuid() == os.geteuid() == 0, "Wrong guest probe identity.")
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(5)
        stream.connect(str(SOCKET))
        peer = stream.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("iII"))
        _, uid, _ = struct.unpack("iII", peer)
        native.require(uid == 10001, "Unexpected guest socket owner.")
        native.require(stream.recv(1) == b"", "The guest accepted a root client.")
    return {"other_user": "filesystem_denied", "root": "connection_closed_before_request"}


def lifecycle(command: list[str], *, probe_accounts: bool) -> tuple[subprocess.CompletedProcess, dict[str, str]]:
    """Report allowlisted progress only. Never echo raw diagnostics or secrets."""
    # A 512 MiB TCG guest can take over 13 minutes to execute all 20
    # phases, including the deliberately interrupted and repaired installs.
    deadline = time.monotonic() + 1520
    peers = {}
    capture = bytearray()
    announced = set()
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          stdin=subprocess.DEVNULL, bufsize=0) as process:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                while True:
                    remaining = deadline - time.monotonic()
                    native.require(remaining > 0 and selector.select(remaining),
                                   "The Flatpak test service timed out.")
                    block = process.stdout.read(4096)
                    if not block:
                        break
                    capture.extend(block)
                    native.require(len(capture) <= 65536, "Flatpak test output exceeded its limit.")
                    for phase in PHASES:
                        if phase not in announced and f"phase: {phase}\n".encode() in capture:
                            if probe_accounts and phase == "client-reconnected":
                                peers = check_peers()
                                print("Flatpak guest verified isolation from other accounts", flush=True)
                            print(f"Flatpak lifecycle completed {phase}", flush=True)
                            announced.add(phase)
            status = process.wait(timeout=max(1, deadline - time.monotonic()))
            return subprocess.CompletedProcess(command, status, capture.decode("utf-8")), peers
        finally:
            # Stop only our test process. The guest unit has its own cgroup
            # and timeout. Container runs have a disposable PID namespace.
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)


def guest() -> int:
    vm.require_guest()
    native.require("waffle.flatpak-test=1" in Path("/proc/cmdline").read_text().split(),
                   "Flatpak VM marker is missing.")
    report = {"schema_version": 1, "status": "failed", "observations": {}}
    try:
        for name in ("flatpak_vm_fixture.py", "flatpak_vm.py", "flatpak_vm_http.py", "waffle-flatpak-tests"):
            info = (Path("/opt/waffle-tests") / name).lstat()
            native.require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_gid == 0
                           and not info.st_mode & 0o022, "The guest fixture file is unsafe.")
        base = ["systemd-run", "--wait", "--pipe", "--quiet", "--uid=waffle", "--collect",
                "--property=NoNewPrivileges=yes", "--property=RuntimeMaxSec=1500",
                "--property=Type=exec", "--property=KillMode=control-group"]
        print("Flatpak guest preparing signed repository", flush=True)
        setup = vm.command([*base, "--unit=waffle-flatpak-setup.service", "/usr/bin/python", "-I",
                            "/opt/waffle-tests/flatpak_vm_fixture.py", "one"],
                           capture_output=True, text=True, timeout=105, ok=False)
        native.require(setup.returncode == 0 and setup.stdout.strip() == "{}",
                       "The signed user fixture did not begin with an empty installation.")
        print("Flatpak guest starting lifecycle checks", flush=True)
        result, peers = lifecycle([
            *base, "--unit=waffle-flatpak-test.service", "/opt/waffle-tests/waffle-flatpak-tests",
            TEST, "--ignored", "--exact", "--nocapture",
        ], probe_accounts=True)
        report["observations"] = {
            "phases": [line for line in PHASES if f"phase: {line}" in result.stdout.splitlines()],
            "test_exit": result.returncode,
        }
        report["observations"] = parse_result(result)
        native.require(len(peers) == 2, "Missing guest account isolation evidence.")
        report["observations"]["peer_checks"] = peers
        report["flatpak"] = native.version("flatpak")
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, ValueError, subprocess.SubprocessError) as error:
        report["error"] = str(error) if isinstance(error, native.ValidationError) else type(error).__name__
        return 1
    finally:
        print(vm.MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)
