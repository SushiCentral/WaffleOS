#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Exercise real libalpm failures in private, short-lived QEMU mount namespaces."""
from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import stat
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import validate_authorized_upgrade_guest as fixture
import vm_upgrade_packages as packages

HELPER = Path("/opt/waffle-tests/waffle-vm-upgrade")
RUNNER = Path("/opt/waffle-tests/validate_upgrade_failures.py")
SHADOW = Path("/run/waffle-upgrade-shadow")
CASES = ("no-space", "file-conflict")


def rehearse(approved: bytes) -> dict:
    """The caller continues with the untouched 2.0 installation after both cases."""
    fixture.require_guest()
    fixture.require(not os.path.lexists(SHADOW) and fixture.package_query() == "2.0-1",
                    "Expected a fresh failure fixture after the first upgrade.")
    before = fixture.snapshot((fixture.BASE,))
    SHADOW.mkdir(mode=0o755)
    results = {}
    for case in CASES:
        result = fixture.run(["/usr/bin/python", "-I", str(RUNNER), case],
                             input_bytes=approved, timeout=120, ok=False)
        if result.returncode:
            lines = result.stderr.decode("utf-8", errors="replace").strip().splitlines()
            message = lines[-1][:384] if lines else f"exit {result.returncode}"
            raise fixture.ValidationError(f"Isolated {case} test failed. {message}")
        results[case] = json.loads(result.stdout)
        fixture.require(not os.path.ismount(SHADOW) and not any(SHADOW.iterdir())
                        and fixture.snapshot((fixture.BASE,)) == before,
                        "A failure rehearsal modified the original installation.")
    return results


def mount_shadow() -> None:
    """All mounts vanish with this child, including a failed transaction's journal."""
    fixture.require_guest()
    metadata = SHADOW.lstat()
    fixture.require(SHADOW.resolve(strict=True) == SHADOW and stat.S_ISDIR(metadata.st_mode)
                    and metadata.st_uid == 0 and not metadata.st_mode & 0o022
                    and not os.path.ismount(SHADOW) and not any(SHADOW.iterdir()),
                    "The private failure fixture directory is unsafe.")
    original = os.stat("/proc/self/ns/mnt").st_ino
    os.unshare(os.CLONE_NEWNS)
    fixture.require(os.stat("/proc/self/ns/mnt").st_ino != original,
                    "Missing private mount namespace.")
    fixture.run(["/usr/bin/mount", "--make-rprivate", "/"])
    fixture.run(["/usr/bin/mount", "-t", "tmpfs", "-o", "size=8M,mode=0755,nodev,nosuid,noexec",
                 "tmpfs", str(SHADOW)])
    state = SHADOW / "state"
    shutil.copytree(fixture.BASE, state, symlinks=True)
    fixture.run(["/usr/bin/mount", "--bind", str(state), str(fixture.BASE)])
    fixture.require(os.path.samefile(fixture.BASE, state) and os.path.ismount(SHADOW),
                    "The package database was not isolated.")


def no_space(helper: Path, approved: bytes) -> dict:
    # Fill only a two-MiB tmpfs. The lock and journal stay on another filesystem.
    root = fixture.ROOT_DIR
    saved = SHADOW / "original-root"
    # A bind mount and its backing path are different mount points. Never
    # rename across that boundary. Hide the original root only in this child.
    shutil.copytree(root, saved, symlinks=True)
    fixture.run(["/usr/bin/mount", "-t", "tmpfs", "-o", "size=2M,mode=0755,nodev,nosuid,noexec",
                 "tmpfs", str(root)])
    fixture.require(os.path.ismount(root) and root.stat().st_dev != fixture.BASE.stat().st_dev,
                    "Fixture payload must be on a dedicated filesystem.")
    shutil.copytree(saved, root, dirs_exist_ok=True)
    info = os.statvfs(root)
    capacity = info.f_blocks * info.f_frsize
    available = info.f_bavail * info.f_frsize
    fixture.require(0 < available <= capacity == 2 * 1024 * 1024, "Unexpected temporary filesystem size.")
    with (root / "reserved").open("xb") as output:
        os.posix_fallocate(output.fileno(), 0, available)
    fixture.require(os.statvfs(root).f_bavail == 0, "The payload filesystem still has space.")
    before = fixture.snapshot((fixture.BASE,))
    result = fixture.apply_with_progress(helper, approved)
    fixture.require(result.returncode == fixture.STATUS_UNAVAILABLE and not result.stdout
                    and b"insufficient or unavailable fixture space" in result.stderr,
                    f"No-space request had unexpected status {result.returncode} or progress.")
    fixture.require(before == fixture.snapshot((fixture.BASE,)), "No-space request altered package state.")
    fixture.assert_transaction_status(helper, expected_status="committed",
                                      expected_journal="committed", expected_lock=False)
    return {"available_blocks": 0, "exit": result.returncode, "progress_events": 0,
            "journal_unchanged": True, "state_unchanged": True}


def file_conflict(helper: Path, approved: bytes) -> dict:
    target = fixture.ROOT_DIR / packages.payload_path(packages.OLD)
    with target.open("xb") as output:
        output.write(b"unmanaged fixture file\n")
    paths = (fixture.ROOT_DIR, fixture.DBPATH, fixture.CACHEDIR, fixture.REPO)
    before = fixture.snapshot(paths)
    result = fixture.apply_with_progress(helper, approved)
    events = fixture.parse_progress_events(result.stdout)
    fixture.require(result.returncode == fixture.STATUS_RECOVERY_REQUIRED
                    and b"transaction commit failed" in result.stderr
                    and b"conflicting files" in result.stderr
                    and events == ["commit_started", "recovery_required"],
                    f"File conflict produced exit {result.returncode} and phases {events}.")
    fixture.require(before == fixture.snapshot(paths) and fixture.package_query() == "2.0-1",
                    "A file conflict changed the package database or deployed payloads.")
    fixture.assert_transaction_status(helper, expected_status="recovery_required",
                                      expected_journal="failed", expected_lock=False)
    stopped = fixture.snapshot((fixture.BASE,))
    fixture.assert_progress_rejected_without_changes(helper, approved, fixture.STATUS_RECOVERY_REQUIRED)
    replay = fixture.run_vm_cli(fixture.checked_vm_cli(), approved)
    fixture.require(replay.returncode == 5 and not replay.stdout and b"journal: failed" in replay.stderr
                    and stopped == fixture.snapshot((fixture.BASE,)),
                    "The CLI failed to preserve the failed journal on retry.")
    return {"exit": result.returncode, "events": events, "journal": "failed",
            "database_and_files_preserved": True, "retry_blocked": True, "cli_exit": replay.returncode}


def child(case: str, approved: bytes) -> dict:
    fixture.require_guest()
    fixture.require(case in CASES and 0 < len(approved) <= fixture.MAX_OUTPUT,
                    "Expected an exact failure case and bounded approval.")
    helper = fixture.checked_helper(HELPER)
    mount_shadow()
    fixture.require(fixture.package_query() == "2.0-1" and fixture.JOURNAL.read_bytes() == b"committed\n"
                    and not os.path.lexists(fixture.LOCK), "Unexpected initial transaction state.")
    return no_space(helper, approved) if case == "no-space" else file_conflict(helper, approved)


if __name__ == "__main__":
    fixture.require(len(sys.argv) == 2, "One failure case required.")
    print(json.dumps(child(sys.argv[1], sys.stdin.buffer.read(fixture.MAX_OUTPUT + 1))))
