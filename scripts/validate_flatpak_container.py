#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run the signed lifecycle in a fresh offline Docker container as the test user."""
from __future__ import annotations

import datetime as dt
import json
import os
import re
import signal
import tempfile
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


def update_candidate() -> dict:
    """Compare the public API with independent full commit queries, offline."""
    worker.boundary()
    cli = native.ROOT / "target/debug/waffle-client"
    daemon = native.ROOT / "target/debug/waffled"
    env = dict(worker.ENV)
    # Never mutate the caller's HOME or XDG state. These subprocesses only
    # see the dedicated disposable installation.
    def commit(remote):
        args = (["remote-info", "--cached", "--show-commit", worker.REMOTE]
                if remote else ["info", "--show-commit"])
        result = vm.command(["/usr/bin/flatpak", "--user", *args, worker.APP],
                            env=env, timeout=20, capture_output=True, text=True)
        value = result.stdout.strip()
        native.require(re.fullmatch("[0-9a-f]{64}", value) is not None,
                       "Expected a full native Flatpak commit.")
        return value

    before = commit(False)
    latest = commit(True)
    native.require(before != latest, "Missing signed update candidate.")
    with tempfile.TemporaryDirectory(dir=worker.ROOT, prefix="read-") as temp:
        base = Path(temp)
        env["XDG_RUNTIME_DIR"] = str(base)
        config = base / "waffled.toml"
        config.write_text(f'flatpak_remote = "{worker.REMOTE}"\nflatpak_scope = "user"\n'
                          'backend_timeout_ms = 5000\nrequest_timeout_ms = 15000\n', encoding="ascii")
        path = base / "waffle/waffled.sock"
        with (base / "read.log").open("wb") as log:
            process = native.start_daemon(daemon, config, env, log)
            try:
                native.wait_ready(process, path)
                data = native.cli(cli, env, "updates", "flatpak")
                verify_update(data, before, latest)
                native.require(native.cli(cli, env, "health")["mutations_enabled"] is False,
                               "Public daemon exposed mutations.")
                native.stop_daemon(process, signal.SIGTERM)
                native.require(not path.exists(), "App update test socket was left behind.")
            finally:
                native.cleanup_daemon(process)
    native.require((before, latest) == (commit(False), commit(True)),
                   "Checking updates changed active or available commits.")
    return {"scope": "user", "configured_remote": worker.REMOTE, "packages": 1,
            "server_stopped": True, "matched_full_commits": True, "installed_unchanged": True}


def verify_update(data: dict, before: str, latest: str) -> None:
    native.require(data.get("type") == "flatpak_updates", "Missing Flatpak update response.")
    results = data["results"]
    native.require(results.get("remote") == worker.REMOTE and results.get("scope") == "user"
                   and results.get("truncated") is False and len(results.get("packages", [])) == 1,
                   "Flatpak update response has the wrong source or count.")
    item = results["packages"][0]
    native.require(item.get("id") == worker.APP[4:], "Wrong app update identity.")
    for key, full in (("installed_commit_prefix", before), ("available_commit_prefix", latest)):
        prefix = item.get(key)
        native.require(isinstance(prefix, str) and 12 <= len(prefix) <= 64 and full.startswith(prefix),
                       "Unexpected Flatpak update commit prefix.")
    native.require(item["installed_commit_prefix"] != item["available_commit_prefix"],
                   "Indistinguishable Flatpak update commits.")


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
    observations = guest.parse_result(result)
    build = vm.command(["cargo", "build", "--offline", "--locked", "-p", "waffle-client", "-p", "waffled"],
                       capture_output=True, text=True, timeout=600, cwd=native.ROOT, ok=False)
    native.require(build.returncode == 0, "Could not build the read-only app update client and daemon.")
    published = vm.command(["/usr/bin/python", "-I", str(TOOLS / "flatpak_vm_fixture.py"),
                            "publish-next-update"], capture_output=True, text=True, timeout=105, ok=False)
    native.require(published.returncode == 0, "Could not prepare a new signed application update.")
    observations["cached_update_read"] = update_candidate()
    return observations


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
