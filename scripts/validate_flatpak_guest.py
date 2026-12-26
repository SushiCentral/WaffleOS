#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Provision only the disposable test files and run the ordinary-user test in QEMU."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess

import validate_arch as native
import validate_system as vm

TEST = "signed_flatpak_lifecycle"
PHASES = ("signed-install", "reapproved-update", "verified-removal", "reconciled-journal")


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
    for name in ("validate_flatpak_guest.py", "flatpak_vm.py", "flatpak_vm_fixture.py"):
        destination = tests / name
        native.require(not destination.is_symlink(), "Unsafe Flatpak guest script target.")
        shutil.copyfile(vm.ROOT / "scripts" / name, destination)
        destination.chmod(0o644)


def parse_result(result: subprocess.CompletedProcess) -> dict:
    text = result.stdout or ""
    native.require(len(text) <= 65536 and result.returncode == 0
                   and text.splitlines().count(f"{TEST}: PASS") == 1
                   and re.search(r"(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;", text)
                   and tuple(re.findall(r"(?m)^phase: (.+)$", text)) == PHASES,
                   "Flatpak lifecycle test did not complete all phases.")
    counts = re.findall(r"(?m)^Flatpak completed (\d+) operations, reported (\d+) bytes$", text)
    native.require([int(n) for n, _ in counts] == [2, 1, 1], "Unexpected operation counts.")
    return {"phases": list(PHASES), "scope": "user", "signature_verification": "enabled",
            "operation_counts": [int(n) for n, _ in counts],
            "reported_transferred_bytes": [int(n) for _, n in counts]}


def guest() -> int:
    vm.require_guest()
    native.require("waffle.flatpak-test=1" in Path("/proc/cmdline").read_text().split(),
                   "Flatpak VM marker is missing.")
    report = {"schema_version": 1, "status": "failed", "observations": {}}
    try:
        for name in ("flatpak_vm_fixture.py", "flatpak_vm.py", "waffle-flatpak-tests"):
            info = (Path("/opt/waffle-tests") / name).lstat()
            native.require(stat.S_ISREG(info.st_mode) and info.st_uid == 0 and info.st_gid == 0
                           and not info.st_mode & 0o022, "The guest fixture file is unsafe.")
        base = ["systemd-run", "--wait", "--pipe", "--quiet", "--uid=waffle", "--collect",
                "--property=NoNewPrivileges=yes", "--property=RuntimeMaxSec=400",
                "--property=Type=exec", "--property=KillMode=control-group"]
        print("Flatpak guest preparing signed repository", flush=True)
        setup = vm.command([*base, "--unit=waffle-flatpak-setup.service", "/usr/bin/python", "-I",
                            "/opt/waffle-tests/flatpak_vm_fixture.py", "one"],
                           capture_output=True, text=True, timeout=105, ok=False)
        native.require(setup.returncode == 0 and setup.stdout.strip() == "{}",
                       "The signed user fixture did not begin with an empty installation.")
        print("Flatpak guest starting lifecycle checks", flush=True)
        result = vm.command([*base, "--unit=waffle-flatpak-test.service",
                             "/opt/waffle-tests/waffle-flatpak-tests", TEST,
                             "--ignored", "--exact", "--nocapture"],
                            timeout=415, capture_output=True, text=True, ok=False)
        report["observations"] = {
            "phases": [line for line in PHASES if f"phase: {line}" in result.stdout.splitlines()],
            "test_exit": result.returncode,
        }
        report["observations"] = parse_result(result)
        report["flatpak"] = native.version("flatpak")
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, ValueError, subprocess.SubprocessError) as error:
        report["error"] = str(error) if isinstance(error, native.ValidationError) else type(error).__name__
        return 1
    finally:
        print(vm.MARKER + json.dumps(report, separators=(",", ":")), flush=True)
        subprocess.run(["systemctl", "poweroff"], check=False, timeout=30)
