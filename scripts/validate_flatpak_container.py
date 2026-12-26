#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run the signed lifecycle in a fresh offline Docker container as the test user."""
from __future__ import annotations

import datetime as dt
import json
import os
from pathlib import Path
import stat
import subprocess
import sys

import flatpak_vm as worker
import validate_arch as native
import validate_flatpak_guest as guest
import validate_system as vm

TOOLS = Path("/opt/waffle-tests")


def preflight() -> None:
    native.require(sys.platform == "linux" and Path("/.dockerenv").is_file()
                   and os.environ.get("WAFFLE_FLATPAK_TRANSACTION_TESTS") == "1",
                   "Requires explicit transaction consent in a disposable container.")
    worker.boundary()
    native.require(not os.path.lexists(worker.ROOT), "Use a fresh container with an empty fixture home.")
    status = Path("/proc/self/status").read_text().splitlines()
    native.require("NoNewPrivs:\t1" in status and "CapEff:\t0000000000000000" in status,
                   "Run with no new privileges and dropped capabilities.")
    native.preflight(None, "user")
    tools = TOOLS.lstat()
    native.require(TOOLS.resolve(strict=True) == TOOLS and stat.S_ISDIR(tools.st_mode)
                   and tools.st_uid == 0 and not tools.st_mode & 0o022,
                   "Unexpected transaction helper directory.")
    for name in ("flatpak_vm.py", "flatpak_vm_fixture.py", "flatpak_vm_http.py"):
        helper = TOOLS / name
        info = helper.lstat()
        native.require(stat.S_ISREG(info.st_mode) and info.st_uid == info.st_gid == 0
                       and not info.st_mode & 0o022
                       and helper.read_bytes() == (native.ROOT / "scripts" / name).read_bytes(),
                       "Rebuild the image with matching root-owned transaction helpers.")


def evidence_directory() -> Path:
    evidence = native.ROOT / ".local/validation"
    try:
        evidence.mkdir(mode=0o700, parents=True, exist_ok=True)
    except PermissionError as error:
        raise native.ValidationError("A fresh writable container workspace is required.") from error
    native.require(evidence.resolve(strict=True) == evidence and os.access(evidence, os.W_OK),
                   "The validation directory must be writable and local to this workspace.")
    return evidence


def run() -> dict:
    result = vm.command([
        "cargo", "test", "--offline", "--locked", "-p", "waffle-transactions",
        "--test", "flatpak_vm", "--no-run", "--message-format=json",
    ], capture_output=True, text=True, timeout=600, cwd=native.ROOT, ok=False)
    native.require(result.returncode == 0, "Could not build the Flatpak integration test.")
    executable = vm.cargo_test_executable(
        result.stdout, native.ROOT / "crates/waffle-transactions/Cargo.toml",
        target_name="flatpak_vm", target_kind="test")
    target = native.ROOT / "target/debug/deps"
    native.require(executable.resolve(strict=True).parent == target.resolve(strict=True),
                   "Unexpected transaction test executable.")
    setup = vm.command(["/usr/bin/python", "-I", str(TOOLS / "flatpak_vm_fixture.py"), "one"],
                       capture_output=True, text=True, timeout=90, ok=False)
    native.require(setup.returncode == 0 and setup.stdout.strip() == "{}",
                   "The signed container setup failed or the installation was not empty.")
    result, _ = guest.lifecycle([str(executable), guest.TEST, "--ignored", "--exact", "--nocapture"],
                                probe_accounts=False)
    return guest.parse_result(result)


def main() -> int:
    try:
        preflight()
        evidence = evidence_directory()
        observations = run()
        report = {
            "schema_version": 1, "status": "passed", "observations": observations,
            "flatpak": native.version("flatpak"), "cargo": native.version("cargo"),
            "limitations": ["Disposable container only. Real cross-user probes require the QEMU guest."],
        }
        stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
        path = evidence / f"flatpak-transactions-{stamp}.json"
        with path.open("x", encoding="utf-8") as output:
            json.dump(report, output, indent=2)
            output.write("\n")
        print(f"Signed Flatpak lifecycle passed. Evidence in {path.relative_to(native.ROOT)}")
        return 0
    except (native.ValidationError, worker.Refusal, OSError, ValueError, subprocess.SubprocessError) as error:
        print(str(error) if isinstance(error, (native.ValidationError, worker.Refusal))
              else f"Container lifecycle stopped with {type(error).__name__}.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
