#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Exercise the VM-only authorized pacman upgrade path in an isolated guest."""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import time

import vm_upgrade_packages as packages_vm
from vm_upgrade_packages import PACKAGE, REPOSITORY


BASE = Path("/var/lib/waffle-upgrade-test")
ROOT_DIR = BASE / "root"
DBPATH = BASE / "db"
CACHEDIR = BASE / "cache"
GPGDIR = BASE / "gnupg"
SIGNER = Path("/run/waffle-upgrade-test-signer")
REPO = BASE / "repo"
CONFIG = BASE / "pacman.conf"
JOURNAL = BASE / "apply-journal"
JOURNAL_TEMP = BASE / "apply-journal.new"
LOCK = DBPATH / "db.lck"
PAUSE = BASE / "pause-in-commit"
SUDOERS_DIR = Path("/etc/sudoers.d")
SUDOERS_RULE = SUDOERS_DIR / "waffle-upgrade-test"
VM_CLI = Path("/opt/waffle-tests/wafflectl")
PACKAGE_FILE = ROOT_DIR / packages_vm.payload_path(PACKAGE)
MAX_OUTPUT = 1024 * 1024
STATUS_BUSY = 20
STATUS_UNAVAILABLE = 21
STATUS_RESOLUTION = 22
STATUS_STALE = 24
STATUS_RECOVERY_REQUIRED = 25
STATUS_FAILURE = 23


class ValidationError(Exception):
    """A bounded diagnostic for the disposable guest fixture."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValidationError(message)


def run(
    args: list[str],
    *,
    input_bytes: bytes | None = None,
    timeout: int = 60,
    env: dict[str, str] | None = None,
    user: str | None = None,
    ok: bool = True,
) -> subprocess.CompletedProcess[bytes]:
    command = list(args)
    if user is not None:
        command = ["runuser", "-u", user, "--", *command]
    result = subprocess.run(
        command,
        input=input_bytes,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=False,
        env=env or {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C"},
    )
    require(len(result.stdout) <= MAX_OUTPUT, "A guest command exceeded its output bound.")
    require(len(result.stderr) <= 65536, "A guest command exceeded its diagnostic bound.")
    if ok:
        require(result.returncode == 0, f"Guest command failed: {Path(args[0]).name} ({result.returncode}).")
    return result


def require_guest() -> None:
    require(sys.platform == "linux" and os.geteuid() == 0, "Guest fixture requires Linux root.")
    command_line = Path("/proc/cmdline").read_text(encoding="ascii").split()
    require("waffle.validation=1" in command_line, "Disposable validation marker is missing.")
    require("waffle.upgrade-test=1" in command_line, "Authorized-upgrade VM marker is missing.")
    require(Path("/proc/1/comm").read_text(encoding="ascii").strip() == "systemd", "Guest PID 1 must be systemd.")
    result = run(["/usr/bin/systemd-detect-virt", "--vm"])
    require(result.stdout.decode("ascii", errors="strict").strip() == "qemu", "Only the isolated QEMU guest is accepted.")
    release = Path("/etc/os-release").read_text(encoding="utf-8")
    require(any(line in ("ID=arch", 'ID="arch"') for line in release.splitlines()), "Authorized-upgrade fixture requires Arch Linux.")


def require_fixture_user() -> str:
    import pwd
    try:
        account = pwd.getpwnam("waffle")
    except KeyError as error:
        raise ValidationError("Disposable fixture user is missing.") from error
    require(account.pw_uid == 10001 and account.pw_uid != 0, "Disposable fixture user has an unexpected UID.")
    return account.pw_name


def require_other_user() -> str:
    import pwd
    try:
        account = pwd.getpwnam("other")
    except KeyError as error:
        raise ValidationError("Disposable unauthorized user is missing.") from error
    require(account.pw_uid == 10002 and account.pw_uid != 0, "Disposable unauthorized user has an unexpected UID.")
    return account.pw_name


def checked_helper(path: Path) -> Path:
    require(path.is_absolute(), "Helper path must be absolute.")
    require(path == Path("/opt/waffle-tests/waffle-vm-upgrade"), "Helper path differs from the fixed guest authorization target.")
    metadata = path.lstat()
    require(stat.S_ISREG(metadata.st_mode) and not path.is_symlink(), "Trusted VM helper must be a regular file.")
    require(metadata.st_uid == 0 and metadata.st_mode & 0o111 and not metadata.st_mode & 0o022, "Trusted VM helper ownership or mode is unsafe.")
    return path.resolve(strict=True)


def checked_vm_cli() -> Path:
    require(VM_CLI.is_absolute(), "VM CLI path must be absolute.")
    metadata = VM_CLI.lstat()
    require(stat.S_ISREG(metadata.st_mode) and not VM_CLI.is_symlink(), "Trusted VM CLI must be a regular file.")
    require(metadata.st_uid == 0 and metadata.st_mode & 0o111 and not metadata.st_mode & 0o022, "Trusted VM CLI ownership or mode is unsafe.")
    return VM_CLI.resolve(strict=True)


def setup_signer() -> None:
    """Generate an ephemeral test identity. Install only its public key in ALPM."""
    require_guest()
    SIGNER.mkdir(mode=0o700)
    sign = ["/usr/bin/gpg", "--homedir", str(SIGNER), "--batch"]
    run([*sign, "--pinentry-mode", "loopback", "--passphrase", "", "--quick-generate-key",
         "Waffle upgrade fixture <upgrade@example.invalid>", "ed25519", "sign", "1d"])
    listing = run([*sign, "--with-colons", "--list-keys"]).stdout.decode("ascii")
    fingerprint, = [row.split(":")[9] for row in listing.splitlines() if row.startswith("fpr:")]
    require(re.fullmatch(r"[A-F0-9]{40}", fingerprint) is not None, "Invalid fixture signing identity.")
    public = run([*sign, "--export", fingerprint]).stdout
    require(bool(public), "Missing public signing identity.")
    verify = ["/usr/bin/gpg", "--homedir", str(GPGDIR), "--batch", "--no-autostart"]
    GPGDIR.chmod(0o700)
    # Pacman checks for pubring.gpg. Select that format before the import,
    # then verify it actually contains the guest's signing identity.
    ring = GPGDIR / "pubring.gpg"
    ring.touch(mode=0o600, exist_ok=False)
    run([*verify, "--import"], input_bytes=public)
    require(ring.stat().st_size > 0 and run([*verify, "--export", fingerprint]).stdout == public,
            "Pacman public keyring differs from the guest signing identity.")
    run([*verify, "--import-ownertrust"], input_bytes=f"{fingerprint}:6:\n".encode("ascii"))
    run([*verify, "--check-trustdb"])
    for item in GPGDIR.iterdir():
        if item.is_file():
            item.chmod(0o644)
    GPGDIR.chmod(0o755)
    require(not list(GPGDIR.glob("private-keys-v1.d/*.key")), "ALPM keyring contains a private key.")


def sign_bytes(contents: bytes) -> bytes:
    signature = run(["/usr/bin/gpg", "--homedir", str(SIGNER), "--batch", "--detach-sign",
                     "--output", "-"], input_bytes=contents).stdout
    require(0 < len(signature) <= 4096, "Missing or oversized guest signature.")
    return signature


def build_package(version: str, payload: bytes, name: str = PACKAGE) -> tuple[Path, bytes, str, int]:
    raw = packages_vm.package_tar(name, version, payload)
    compressed = run(["/usr/bin/zstd", "-q", "-c"], input_bytes=raw)
    require(bool(compressed.stdout), "zstd returned an empty package archive.")
    archive_path = REPO / packages_vm.archive_name(name, version)
    archive_path.write_bytes(compressed.stdout)
    archive_path.chmod(0o644)
    signature = Path(f"{archive_path}.sig")
    signature.write_bytes(sign_bytes(compressed.stdout))
    signature.chmod(0o644)
    digest = hashlib.sha256(compressed.stdout).hexdigest()
    return archive_path, compressed.stdout, digest, len(payload)


def database_desc(version: str, archive: Path, package_bytes: bytes, digest: str, installed_size: int) -> bytes:
    require(archive.name == packages_vm.archive_name(PACKAGE, version), "Expected the fixed fixture archive.")
    return packages_vm.description(PACKAGE, version, len(package_bytes), digest, installed_size,
                                   Path(f"{archive}.sig").read_bytes())


def runtime_archive(name: str) -> Path:
    return REPO / packages_vm.archive_name(name, packages_vm.RUNTIME_VERSION)


def write_repo_database(version: str, archive: Path, package_bytes: bytes, digest: str, installed_size: int) -> None:
    contents = database_desc(version, archive, package_bytes, digest, installed_size)
    write_signed_metadata(version, contents)


def write_signed_metadata(version: str, contents: bytes, *, include_runtime: bool = True) -> None:
    runtime = packages_vm.DEPENDENCIES.get(version)
    runtime_desc = None
    if runtime and include_runtime:
        archive = runtime_archive(runtime)
        payload = archive.read_bytes()
        runtime_desc = packages_vm.description(
            runtime, packages_vm.RUNTIME_VERSION, len(payload), hashlib.sha256(payload).hexdigest(),
            len(packages_vm.RUNTIMES[runtime]), Path(f"{archive}.sig").read_bytes())
    encoded = packages_vm.database_tar(version, contents, runtime_desc)
    signed = sign_bytes(encoded)
    for directory in (REPO, DBPATH / "sync"):
        target = directory / f"{REPOSITORY}.db"
        target.write_bytes(encoded)
        target.chmod(0o644)
        signature = Path(f"{target}.sig")
        signature.write_bytes(signed)
        signature.chmod(0o644)


def write_config() -> None:
    CONFIG.write_text(
        "\n".join(
            [
                "[options]",
                f"RootDir = {ROOT_DIR}",
                f"DBPath = {DBPATH}",
                f"GPGDir = {GPGDIR}",
                f"CacheDir = {CACHEDIR}",
                "LogFile = /dev/null",
                "Architecture = x86_64",
                "SigLevel = Required TrustedOnly",
                "LocalFileSigLevel = Required TrustedOnly",
                "",
                f"[{REPOSITORY}]",
                "SigLevel = Required TrustedOnly",
                f"Server = file://{REPO}",
                "",
            ]
        ),
        encoding="utf-8",
    )
    CONFIG.chmod(0o644)


def create_fixture() -> dict[str, tuple[Path, bytes, str, int]]:
    require(not os.path.lexists(BASE), "Disposable upgrade fixture path already exists.")
    BASE.mkdir(mode=0o755)
    for directory in (ROOT_DIR, DBPATH, CACHEDIR, GPGDIR, REPO):
        directory.mkdir(mode=0o755)
    (DBPATH / "local").mkdir(mode=0o755)
    (DBPATH / "sync").mkdir(mode=0o755)
    setup_signer()
    payloads = {
        "1.0-1": b"old authorized upgrade payload\n",
        "2.0-1": b"new authorized upgrade payload\n",
        "3.0-1": b"legacy authorized upgrade payload\n",
        "4.0-1": b"backpressure authorized upgrade payload\n",
        "5.0-1": b"interrupted authorized upgrade payload\n",
        "6.0-1": b"CLI interrupted authorized upgrade payload\n",
    }
    packages = {version: build_package(version, payload) for version, payload in payloads.items()}
    runtimes = [build_package(packages_vm.RUNTIME_VERSION, payload, name)
                for name, payload in packages_vm.RUNTIMES.items()]
    write_repo_database("2.0-1", *packages["2.0-1"])
    for archive_path, package_bytes, _digest, _installed_size in (*packages.values(), *runtimes):
        # The VM helper refuses network access; ALPM must use only this trusted cache.
        cached = CACHEDIR / archive_path.name
        cached.write_bytes(package_bytes)
        cached.chmod(0o644)
        signature = Path(f"{cached}.sig")
        signature.write_bytes(Path(f"{archive_path}.sig").read_bytes())
        signature.chmod(0o644)
    write_config()
    seed_archive = packages["1.0-1"][0]
    seed = run(["/usr/bin/pacman", "--config", str(CONFIG), "-U", "--noconfirm", str(seed_archive)], timeout=120)
    require(not seed.stderr, "pacman diagnosed a problem while seeding the isolated database.")
    # Keep all preview inputs readable to UID 10001 and unwritable by it.
    for path in (BASE, ROOT_DIR, DBPATH, CACHEDIR, GPGDIR, REPO, DBPATH / "local", DBPATH / "sync"):
        path.chmod(0o755)
    return packages


def install_scoped_sudoers_rule(user: str) -> None:
    require(SUDOERS_DIR.is_dir() and not SUDOERS_DIR.is_symlink(), "Sudoers drop-in directory is unavailable or unsafe.")
    directory_metadata = SUDOERS_DIR.stat()
    require(directory_metadata.st_uid == 0 and not directory_metadata.st_mode & 0o022, "Sudoers drop-in directory ownership or mode is unsafe.")
    require(not os.path.lexists(SUDOERS_RULE), "Scoped sudoers fixture path already exists.")
    source = Path("/etc/sudoers").read_text(encoding="utf-8")
    included = re.search(r"^\s*[@#]includedir\s+/etc/sudoers\.d(?:\s|$)", source, flags=re.MULTILINE)
    require(included is not None, "Base sudoers file does not include the drop-in directory.")
    SUDOERS_RULE.write_text(
        f"{user} ALL=(root) NOPASSWD: /opt/waffle-tests/waffle-vm-upgrade --apply-approved\n"
        f"{user} ALL=(root) NOPASSWD: /opt/waffle-tests/waffle-vm-upgrade --apply-approved-with-progress\n"
        f"{user} ALL=(root) NOPASSWD: /opt/waffle-tests/waffle-vm-upgrade --transaction-status\n",
        encoding="ascii",
    )
    SUDOERS_RULE.chmod(0o440)
    require(SUDOERS_RULE.stat().st_uid == 0 and stat.S_IMODE(SUDOERS_RULE.stat().st_mode) == 0o440, "Scoped sudoers rule ownership or mode is unsafe.")
    try:
        run(["/usr/bin/visudo", "-cf", str(SUDOERS_RULE)])
        run(["/usr/bin/visudo", "-c", "-f", "/etc/sudoers"])
    except BaseException:
        SUDOERS_RULE.unlink()
        raise


def package_query() -> str:
    result = run(["/usr/bin/pacman", "--config", str(CONFIG), "-Q", PACKAGE])
    text = result.stdout.decode("utf-8", errors="strict").strip()
    match = re.fullmatch(rf"{re.escape(PACKAGE)} ([^\s]+)", text)
    require(match is not None, "Isolated pacman returned an invalid package version.")
    return match.group(1)


def snapshot(paths: tuple[Path, ...]) -> dict[str, tuple[str, str]]:
    entries: dict[str, tuple[str, str]] = {}
    for root in paths:
        if not root.exists():
            entries[root.relative_to(BASE).as_posix()] = ("missing", "")
            continue
        for path in sorted((root, *root.rglob("*"))):
            key = path.relative_to(BASE).as_posix()
            if path.is_symlink():
                entries[key] = ("symlink", os.readlink(path))
            elif path.is_dir():
                entries[key] = ("directory", "")
            else:
                metadata = path.lstat()
                require(stat.S_ISREG(metadata.st_mode), "Fixture contains an unexpected special file.")
                entries[key] = ("file", hashlib.sha256(path.read_bytes()).hexdigest())
    return entries


def approved_plan(helper: Path, user: str, from_version: str, to_version: str, expected_digest: str) -> bytes:
    result = run([str(helper), "--preview-approved"], user=user)
    require(result.returncode == 0 and not result.stderr, "Unprivileged approved-plan preview failed.")
    output = result.stdout
    require(bool(output) and len(output) <= MAX_OUTPUT and output.endswith(b"\n") and b"\r" not in output, "Approved plan output is not canonical.")
    lines = output.decode("ascii", errors="strict").splitlines()
    expected_add = f"add\t{PACKAGE}\t{from_version}\t{to_version}\t{REPOSITORY}"
    expected_hash = f"sha256\t{PACKAGE}\t{expected_digest}"
    require(lines.count(expected_add) == 1 and lines.count(expected_hash) == 1 and len(lines) == 2, "Approved plan does not match the synthetic package upgrade.")
    return output


def assert_transaction_status(
    helper: Path,
    *,
    expected_status: str,
    expected_journal: str,
    expected_lock: bool,
    user: str | None = None,
) -> None:
    before = snapshot((BASE,))
    result = run([str(helper), "--transaction-status"], user=user, ok=False)
    after = snapshot((BASE,))
    require(before == after, "Transaction-status inspection changed the isolated fixture, journal, temporary marker, or lock.")
    require(result.returncode == 0, "Transaction-status inspection failed for the root fixture user.")
    require(not result.stderr, "Transaction-status inspection wrote unexpected diagnostics.")
    output = result.stdout.decode("utf-8", errors="strict")
    require(output.endswith("\n") and output.count("\n") == 1, "Transaction-status output is not one JSON line.")
    try:
        payload = json.loads(output)
    except json.JSONDecodeError as error:
        raise ValidationError("Transaction-status output is not valid JSON.") from error
    require(isinstance(payload, dict), "Transaction-status output is not a JSON object.")
    require(
        set(payload) == {"status", "journal", "lock_present", "guidance"},
        "Transaction-status output does not match its required JSON fields.",
    )
    require(isinstance(payload["status"], str) and payload["status"] in {"idle", "committed", "busy", "recovery_required"}, "Transaction-status returned an unknown state.")
    require(isinstance(payload["journal"], str) and payload["journal"] in {"none", "committed", "in_progress", "failed", "uncertain"}, "Transaction-status returned an unknown journal state.")
    require(isinstance(payload["lock_present"], bool), "Transaction-status lock_present value is not a boolean.")
    require(isinstance(payload["guidance"], str), "Transaction-status guidance is not a string.")
    require(
        payload["status"] == expected_status
        and payload["journal"] == expected_journal
        and payload["lock_present"] is expected_lock,
        "Transaction-status reported a different journal or lock state than the fixture contains.",
    )


def assert_transaction_status_denied(helper: Path, user: str) -> None:
    before = snapshot((BASE,))
    result = run([str(helper), "--transaction-status"], user=user, ok=False)
    after = snapshot((BASE,))
    require(before == after, "Non-root transaction-status attempt changed the isolated fixture or transaction markers.")
    require(result.returncode != 0 and not result.stdout, "Non-root transaction-status inspection was not denied cleanly.")


def legacy_plan(helper: Path, user: str, from_version: str, to_version: str) -> None:
    result = run([str(helper)], user=user)
    require(result.returncode == 0 and not result.stderr, "Existing unprivileged upgrade preview failed.")
    expected = f"add\t{PACKAGE}\t{from_version}\t{to_version}\t{REPOSITORY}\n".encode("ascii")
    require(result.stdout == expected, "Default upgrade preview changed its established TSV output.")


def apply(helper: Path, approved: bytes, *, user: str = "waffle", direct: bool = False) -> subprocess.CompletedProcess[bytes]:
    command = [str(helper), "--apply-approved"] if direct else ["/usr/bin/sudo", "-n", "--", str(helper), "--apply-approved"]
    return run(command, input_bytes=approved, timeout=120, user=user, ok=False)


def apply_with_progress(
    helper: Path,
    approved: bytes,
    *,
    user: str = "waffle",
    direct: bool = False,
) -> subprocess.CompletedProcess[bytes]:
    command = (
        [str(helper), "--apply-approved-with-progress"]
        if direct
        else ["/usr/bin/sudo", "-n", "--", str(helper), "--apply-approved-with-progress"]
    )
    # run() deliberately captures stdout with subprocess.PIPE: progress mode
    # must exercise a pipe consumer, just as the supported caller does.
    return run(command, input_bytes=approved, timeout=120, user=user, ok=False)


def run_vm_cli(cli: Path, approved: bytes, *, user: str = "waffle") -> subprocess.CompletedProcess[bytes]:
    return run([str(cli), "vm-upgrade"], input_bytes=approved, timeout=120, user=user, ok=False)


def assert_vm_cli_stale_replay(cli: Path, approved: bytes, *, user: str) -> None:
    before = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    result = run_vm_cli(cli, approved, user=user)
    after = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    stderr = result.stderr.decode("utf-8", errors="replace")
    require(result.returncode != 0, "VM CLI accepted an approval that was stale after a committed upgrade.")
    require(not result.stdout, "Stale VM CLI apply wrote a success phase to stdout.")
    require("rejected as stale" in stderr.lower(), "VM CLI did not classify its stale approval on stderr.")
    require(
        "status snapshot: committed" in stderr.lower(),
        "VM CLI did not report the prior committed snapshot without treating it as this invocation's success.",
    )
    require(before == after, "Stale VM CLI apply changed the isolated package state or transaction markers.")
    require(JOURNAL.read_bytes() == b"committed\n" and not LOCK.exists(), "Stale VM CLI apply changed the prior committed journal or lock state.")


def assert_vm_cli_commit(
    cli: Path,
    helper: Path,
    approved: bytes,
    *,
    from_version: str,
    to_version: str,
    expected_payload: bytes,
    user: str,
) -> None:
    require(package_query() == from_version, "VM CLI commit started from the wrong fixture version.")
    result = run_vm_cli(cli, approved, user=user)
    expected_output = (
        "VM upgrade: starting commit.\n"
        "VM upgrade: applying packages.\n"
        "VM upgrade: committed.\n"
    ).encode("ascii")
    require(
        result.returncode == 0 and result.stdout == expected_output and not result.stderr,
        f"VM CLI commit returned {result.returncode} with unexpected output. "
        f"{result.stderr[:512].decode('ascii', errors='replace').strip()}",
    )
    require(package_query() == to_version, "VM CLI commit did not upgrade the isolated package database.")
    require(PACKAGE_FILE.read_bytes() == expected_payload, "VM CLI commit did not install the expected package payload.")
    require(JOURNAL.read_bytes() == b"committed\n" and not LOCK.exists(), "VM CLI commit did not leave a committed journal and released lock.")
    assert_transaction_status(
        helper,
        expected_status="committed",
        expected_journal="committed",
        expected_lock=False,
    )


def read_process_details(pid: int) -> tuple[int, str, int, list[str]] | None:
    process_root = Path(f"/proc/{pid}")
    try:
        status_text = (process_root / "status").read_text(encoding="ascii")
        stat_text = (process_root / "stat").read_text(encoding="ascii")
        raw_command = (process_root / "cmdline").read_bytes()
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        return None
    uid_match = re.search(r"^Uid:\s+\d+\s+(\d+)", status_text, flags=re.MULTILINE)
    closing_paren = stat_text.rfind(")")
    if uid_match is None or closing_paren < 0:
        return None
    stat_fields = stat_text[closing_paren + 2 :].split()
    if len(stat_fields) < 2:
        return None
    try:
        parent_pid = int(stat_fields[1])
        effective_uid = int(uid_match.group(1))
    except ValueError:
        return None
    command = [part.decode("utf-8", errors="replace") for part in raw_command.split(b"\0") if part]
    return parent_pid, stat_fields[0], effective_uid, command


def is_process_descendant(pid: int, ancestor: int) -> bool:
    current = pid
    visited: set[int] = set()
    while current > 1 and current not in visited:
        if current == ancestor:
            return True
        visited.add(current)
        details = read_process_details(current)
        if details is None:
            return False
        current = details[0]
    return False


def waiting_cli_helper(cli_pid: int, helper: Path) -> int | None:
    expected_command = [str(helper), "--apply-approved-with-progress"]
    matches: list[int] = []
    for process_root in Path("/proc").iterdir():
        if not process_root.name.isdigit():
            continue
        pid = int(process_root.name)
        details = read_process_details(pid)
        if details is None:
            continue
        _parent_pid, state, effective_uid, command = details
        if state == "S" and effective_uid == 0 and command == expected_command and is_process_descendant(pid, cli_pid):
            matches.append(pid)
    require(len(matches) <= 1, "More than one waiting authorized-upgrade helper belongs to the VM CLI process tree.")
    return matches[0] if matches else None


def parse_progress_events(output: bytes) -> list[str]:
    require(bool(output) and output.endswith(b"\n") and b"\r" not in output, "Progress output is not newline-delimited JSON.")
    lines = output[:-1].split(b"\n")
    require(all(lines), "Progress output contains an empty record.")
    events: list[str] = []
    allowed_events = {"commit_started", "applying", "committed", "recovery_required"}
    for line in lines:
        try:
            payload = json.loads(line.decode("utf-8", errors="strict"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise ValidationError("Progress output contains an invalid JSON record.") from error
        require(isinstance(payload, dict), "Progress record is not a JSON object.")
        require(set(payload) == {"version", "event"}, "Progress record has unexpected fields.")
        require(type(payload["version"]) is int and payload["version"] == 1, "Progress record has an unsupported protocol version.")
        require(isinstance(payload["event"], str) and payload["event"] in allowed_events, "Progress record has an unknown event.")
        events.append(payload["event"])
    return events


def assert_rejected_without_changes(
    helper: Path,
    approved: bytes,
    expected_code: int,
    *,
    user: str = "waffle",
    direct: bool = False,
) -> None:
    before = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    result = apply(helper, approved, user=user, direct=direct)
    after = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    require(
        result.returncode == expected_code,
        f"Approved apply returned {result.returncode} instead of {expected_code}. "
        f"{result.stderr[:512].decode('ascii', errors='replace').strip()}",
    )
    require(not result.stdout, "Rejected apply returned unexpected stdout.")
    require(before == after, "Rejected apply changed the isolated package state.")


def assert_progress_rejected_without_changes(
    helper: Path,
    approved: bytes,
    expected_code: int,
    *,
    user: str = "waffle",
    direct: bool = False,
) -> None:
    before = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    result = apply_with_progress(helper, approved, user=user, direct=direct)
    after = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
    require(
        result.returncode == expected_code,
        f"Progress apply returned {result.returncode} instead of {expected_code}. "
        f"{result.stderr[:512].decode('ascii', errors='replace').strip()}",
    )
    require(not result.stdout, "Rejected progress apply emitted an event.")
    if not direct:
        require(bool(result.stderr), "Rejected progress apply did not report diagnostics on stderr.")
    require(before == after, "Rejected progress apply changed the isolated package state.")


def apply_with_prefilled_progress_pipe(
    helper: Path,
    approved: bytes,
    *,
    user: str = "waffle",
) -> tuple[int, bytes, bytes, bytes]:
    read_fd, write_fd = os.pipe2(os.O_NONBLOCK | os.O_CLOEXEC)
    filled = bytearray()
    process: subprocess.Popen[bytes] | None = None
    try:
        pipe_buf = os.fpathconf(write_fd, "PC_PIPE_BUF")
        require(pipe_buf > 0, "Could not determine the progress pipe atomic-write bound.")
        chunk = b"x" * min(pipe_buf, 65536)
        while True:
            try:
                written = os.write(write_fd, chunk)
                require(written == len(chunk), "Could not atomically fill the progress pipe.")
                filled.extend(chunk)
            except BlockingIOError:
                # A PIPE_BUF-sized write can fail while a short tail remains.
                # Fill that tail one byte at a time so no progress record fits.
                try:
                    os.write(write_fd, b"x")
                    filled.extend(b"x")
                except BlockingIOError:
                    break
            require(len(filled) <= MAX_OUTPUT, "Prefilled progress pipe exceeded its output bound.")

        # Exercise a normal blocking stdout so the helper must opt out of blocking.
        os.set_blocking(write_fd, True)
        command = [
            "runuser",
            "-u",
            user,
            "--",
            "/usr/bin/sudo",
            "-n",
            "--",
            str(helper),
            "--apply-approved-with-progress",
        ]
        process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=write_fd,
            stderr=subprocess.PIPE,
            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C"},
            start_new_session=True,
        )
        os.close(write_fd)
        write_fd = -1
        try:
            _unused_stdout, stderr = process.communicate(input=approved, timeout=120)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.communicate(timeout=15)
            raise
        require(len(stderr) <= 65536, "Backpressure apply exceeded its diagnostic bound.")

        received = bytearray()
        while True:
            try:
                block = os.read(read_fd, 65536)
            except BlockingIOError:
                break
            if not block:
                break
            received.extend(block)
            require(len(received) <= MAX_OUTPUT, "Backpressure pipe exceeded its output bound.")
        return process.returncode or 0, bytes(filled), bytes(received), stderr
    finally:
        if process is not None and process.poll() is None:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                pass
        if write_fd >= 0:
            os.close(write_fd)
        os.close(read_fd)
        if process is not None and process.stderr is not None:
            process.stderr.close()
        if process is not None and process.stdin is not None and not process.stdin.closed:
            process.stdin.close()


def process_status(pid: int) -> str | None:
    try:
        return Path(f"/proc/{pid}/status").read_text(encoding="ascii")
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        return None


def verify_live_exclusion(helper: Path, approved: bytes, owner: subprocess.Popen) -> None:
    """Attempt a second authorized request during a real libalpm operation."""
    require(owner.poll() is None and LOCK.is_file() and JOURNAL.read_bytes() == b"in-progress\n",
            "The first writer must hold a live commit before testing exclusion.")
    lock_before, journal_before = LOCK.lstat(), JOURNAL.lstat()
    before = snapshot((BASE,))
    assert_transaction_status(helper, expected_status="recovery_required",
                              expected_journal="in_progress", expected_lock=True)
    assert_progress_rejected_without_changes(helper, approved, STATUS_RECOVERY_REQUIRED)
    require(owner.poll() is None and before == snapshot((BASE,))
            and os.path.samestat(lock_before, LOCK.lstat())
            and os.path.samestat(journal_before, JOURNAL.lstat()),
            "A competing writer changed the first writer's state or replaced its lock.")


def run_progress_interruption(helper: Path, approved: bytes) -> tuple[int, bytes, bytes]:
    require(not os.path.lexists(PAUSE), "Unexpected existing interruption marker.")
    with PAUSE.open("xb") as marker:
        marker.write(b"pause\n")
    PAUSE.chmod(0o600)
    process = subprocess.Popen(
        # Start the helper itself so the supervisor can kill the stopped
        # package operation, while stdout remains a live pipe consumer.
        [str(helper), "--apply-approved-with-progress"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C"},
        start_new_session=True,
    )
    try:
        require(process.stdin is not None, "Could not open approved-input pipe.")
        process.stdin.write(approved)
        process.stdin.close()
        process.stdin = None
        expires = time.monotonic() + 30
        stopped = False
        while time.monotonic() < expires:
            status = process_status(process.pid)
            if status is not None and re.search(r"^State:\s+[Tt]\s", status, flags=re.MULTILINE):
                stopped = True
                break
            require(process.poll() is None, "Apply finished before the fixture pause point.")
            time.sleep(0.02)
        require(stopped, "Helper did not pause at the package-operation event.")
        verify_live_exclusion(helper, approved, process)
        process.kill()
        stdout, stderr = process.communicate(timeout=15)
        return_code = process.returncode
        require(return_code != 0, "Interrupted apply unexpectedly reported success.")
        require(len(stdout) <= MAX_OUTPUT and len(stderr) <= 65536, "Interrupted helper exceeded its output bounds.")
        return return_code, stdout, stderr
    except BaseException:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        if process.poll() is None:
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
        raise
    finally:
        if process.stdin is not None and not process.stdin.closed:
            process.stdin.close()
        PAUSE.unlink(missing_ok=True)
        if process.stdout is not None:
            process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()


def run_vm_cli_interruption(
    cli: Path,
    helper: Path,
    approved: bytes,
    *,
    user: str,
) -> tuple[int, bytes, bytes, int]:
    require(not os.path.lexists(PAUSE), "Native pause hook already exists before the VM CLI interruption fixture.")
    PAUSE.write_bytes(b"wait\n")
    PAUSE.chmod(0o600)
    process = subprocess.Popen(
        ["runuser", "-u", user, "--", str(cli), "vm-upgrade"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C"},
        start_new_session=True,
    )
    selector = selectors.DefaultSelector()
    stdout = bytearray()
    stderr = bytearray()
    helper_pid: int | None = None
    helper_killed = False
    try:
        require(process.stdin is not None and process.stdout is not None and process.stderr is not None, "Could not open VM CLI pipes.")
        process.stdin.write(approved)
        process.stdin.close()
        process.stdin = None
        for stream in (process.stdout, process.stderr):
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ)

        def collect_ready_output() -> None:
            for key, _mask in selector.select(timeout=0.02):
                try:
                    data = os.read(key.fd, 65536)
                except BlockingIOError:
                    continue
                if not data:
                    selector.unregister(key.fileobj)
                    continue
                destination = stdout if key.fileobj is process.stdout else stderr
                destination.extend(data)
                require(
                    len(stdout) <= MAX_OUTPUT and len(stderr) <= 65536,
                    "Interrupted VM CLI exceeded its output bounds.",
                )

        applying_line = b"VM upgrade: applying packages.\n"
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            collect_ready_output()
            helper_pid = waiting_cli_helper(process.pid, helper)
            if helper_pid is not None and applying_line in stdout:
                break
            if (return_code := process.poll()) is not None:
                collect_ready_output()
                raise ValidationError(
                    f"VM CLI exited {return_code} before the helper reached the fixture pause point. "
                    f"stdout={bytes(stdout[:512])!r}, stderr={bytes(stderr[:512])!r}"
                )
        require(helper_pid is not None, "VM CLI helper did not pause at the native package-operation hook.")
        require(applying_line in stdout, "VM CLI did not flush its applying phase before the helper interruption.")
        require(b"VM upgrade: starting commit.\n" in stdout, "VM CLI did not flush its starting phase before applying.")
        os.kill(helper_pid, signal.SIGKILL)
        helper_killed = True

        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            collect_ready_output()
            if process.poll() is not None and not selector.get_map():
                break
        require(process.poll() is not None, "VM CLI did not exit after its apply helper was interrupted.")
        return process.returncode or 0, bytes(stdout), bytes(stderr), helper_pid
    except BaseException:
        if helper_pid is None:
            helper_pid = waiting_cli_helper(process.pid, helper)
        if helper_pid is not None and not helper_killed:
            try:
                os.kill(helper_pid, signal.SIGKILL)
                helper_killed = True
            except ProcessLookupError:
                pass
        if process.poll() is None:
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                # Emergency cleanup after a fixture assertion failed; the expected
                # path always interrupts only the waiting privileged helper.
                process.kill()
                process.wait(timeout=5)
        raise
    finally:
        selector.close()
        PAUSE.unlink(missing_ok=True)
        if process.stdin is not None and not process.stdin.closed:
            process.stdin.close()
        if process.stdout is not None:
            process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()


def verify_signature_refusals(helper: Path, approved: bytes, package: Path, other: Path) -> dict:
    """All test changes are to the disposable guest's own generated signatures."""
    package_sig = CACHEDIR / f"{package.name}.sig"
    database_sig = DBPATH / "sync" / f"{REPOSITORY}.db.sig"
    wrong = Path(f"{other}.sig").read_bytes()
    for path in (package_sig, database_sig):
        original = path.read_bytes()
        require(wrong != original, "Signature fixture did not change.")
        try:
            path.write_bytes(wrong)
            before = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
            rejected = apply_with_progress(helper, approved)
            require(rejected.returncode in (STATUS_UNAVAILABLE, STATUS_FAILURE)
                    and not rejected.stdout and not JOURNAL.exists() and not LOCK.exists()
                    and before == snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO)),
                    "A mismatched signature was accepted or changed package state.")
            if path == database_sig:
                preview = run([str(helper), "--preview-approved"], user="waffle", ok=False)
                require(preview.returncode != 0 and not preview.stdout,
                        "An invalid database signature yielded an approved preview.")
            path.unlink()
            before = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
            rejected = apply_with_progress(helper, approved)
            require(rejected.returncode in (STATUS_UNAVAILABLE, STATUS_FAILURE)
                    and not rejected.stdout and not JOURNAL.exists() and not LOCK.exists()
                    and before == snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO)),
                    "Missing signature did not prevent execution.")
        finally:
            path.write_bytes(original)
            path.chmod(0o644)
    require(package_query() == "1.0-1", "Signature refusal changed the installed version.")
    return {"database": "required", "package": "required", "missing_and_mismatched_refused": True,
            "before_journal_and_progress": True}


def verify_cache_consistency(helper: Path, approved: bytes, package: tuple, other: Path) -> list[str]:
    """Resign conflicting metadata for a real, unchanged signed archive."""
    require_guest()
    archive, payload, digest, size = package
    original = database_desc("2.0-1", *package)
    alternate = base64.b64encode(Path(f"{other}.sig").read_bytes())
    cases = {
        "PGPSIG": alternate,
        "CSIZE": str(len(payload) + 1).encode("ascii"),
        "ISIZE": str(size + 1).encode("ascii"),
        # Both x86_64 and any are accepted by this guest. Only the latter
        # matches .PKGINFO in the signed package.
        "ARCH": b"x86_64",
    }
    checked = []
    try:
        for field, replacement in cases.items():
            header = b"%" + field.encode("ascii") + b"%\n"
            require(original.count(header) == 1, "Missing package metadata fixture field.")
            prefix, _, tail = original.partition(header)
            value, _, suffix = tail.partition(b"\n")
            require(value != replacement and bool(suffix), "Invalid disagreement fixture.")
            write_signed_metadata("2.0-1", prefix + header + replacement + b"\n" + suffix)
            require(approved_plan(helper, "waffle", "1.0-1", "2.0-1", digest) == approved,
                    f"{field} mismatch changed the approval identity.")
            assert_progress_rejected_without_changes(helper, approved, STATUS_UNAVAILABLE)
            require(not any(os.path.lexists(path) for path in (JOURNAL, JOURNAL_TEMP, LOCK)),
                    f"{field} mismatch left a journal or database lock.")
            checked.append(field)
    finally:
        write_signed_metadata("2.0-1", original)

    cached = CACHEDIR / archive.name
    held = CACHEDIR / "held-archive"
    require(not os.path.lexists(held), "Unexpected temporary archive.")
    cached.rename(held)
    try:
        assert_progress_rejected_without_changes(helper, approved, STATUS_UNAVAILABLE)
        require(not any(os.path.lexists(path) for path in (JOURNAL, JOURNAL_TEMP, LOCK, cached)),
                "Missing archive triggered a fetch or left transaction state.")
        checked.append("missing-archive")
    finally:
        held.rename(cached)
    require(package_query() == "1.0-1" and cached.read_bytes() == payload,
            "Cache refusal changed package state.")
    return checked


def guest(helper_arg: Path) -> dict:
    require_guest()
    user = require_fixture_user()
    other = require_other_user()
    helper = checked_helper(helper_arg)
    cli = checked_vm_cli()
    require(shutil.which("/usr/bin/sudo") is not None and shutil.which("/usr/bin/pacman") is not None, "Guest pacman or sudo is unavailable.")
    require(shutil.which("/usr/bin/zstd") is not None and shutil.which("runuser") is not None, "Guest archive or user tooling is unavailable.")
    require(shutil.which("/usr/bin/visudo") is not None, "Guest sudo policy validator is unavailable.")
    packages = create_fixture()
    install_scoped_sudoers_rule(user)
    version2 = packages["2.0-1"]
    version3 = packages["3.0-1"]
    version4 = packages["4.0-1"]
    version5 = packages["5.0-1"]
    version6 = packages["6.0-1"]

    observations: dict = {"scoped_sudoers_rule": "passed"}
    try:
        legacy_plan(helper, user, "1.0-1", "2.0-1")
        approved_v2 = approved_plan(helper, user, "1.0-1", "2.0-1", version2[2])
        assert_transaction_status(
            helper,
            expected_status="idle",
            expected_journal="none",
            expected_lock=False,
        )
        assert_transaction_status_denied(helper, user)
        observations["transaction_status_nonroot_denied"] = "passed"
        assert_rejected_without_changes(helper, approved_v2, STATUS_FAILURE, direct=True)
        assert_progress_rejected_without_changes(helper, approved_v2, STATUS_FAILURE, direct=True)
        before_unauthorized = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
        unauthorized = apply(helper, approved_v2, user=other)
        unauthorized_progress = apply_with_progress(helper, approved_v2, user=other)
        after_unauthorized = snapshot((ROOT_DIR, DBPATH, CACHEDIR, REPO))
        require(unauthorized.returncode != 0 and not unauthorized.stdout, "Unauthorized fixture user received sudo access.")
        require(
            unauthorized_progress.returncode != 0
            and not unauthorized_progress.stdout
            and unauthorized_progress.stderr,
            "Unauthorized fixture user received progress-mode sudo access.",
        )
        require(before_unauthorized == after_unauthorized and not JOURNAL.exists(), "Unauthorized sudo attempt changed package state.")
        observations["nonroot_apply_denied"] = "passed"
        observations["other_user_sudo_denied"] = "passed"
        observations["other_user_progress_sudo_denied"] = "passed"
        observations["signatures"] = verify_signature_refusals(helper, approved_v2, version2[0], version3[0])

        observations["cache_refusals_before_commit"] = verify_cache_consistency(
            helper, approved_v2, version2, version3[0])

        wrong_digest_lines = approved_v2.decode("ascii").splitlines()
        digest_row = next(line for line in wrong_digest_lines if line.startswith(f"sha256\t{PACKAGE}\t"))
        digest = digest_row.rsplit("\t", 1)[1]
        wrong_digest = ("0" if digest[0] != "0" else "1") + digest[1:]
        tampered_v2 = approved_v2.replace(digest.encode("ascii"), wrong_digest.encode("ascii"), 1)
        assert_rejected_without_changes(helper, tampered_v2, STATUS_STALE)
        require(not JOURNAL.exists(), "Wrong digest plan created an apply journal.")
        observations["same_plan_wrong_digest_rejected"] = "passed"

        wrong_repo_digest = ("0" if version2[2][0] != "0" else "1") + version2[2][1:]
        write_repo_database("2.0-1", version2[0], version2[1], wrong_repo_digest, version2[3])
        assert_rejected_without_changes(helper, approved_v2, STATUS_STALE)
        require(not JOURNAL.exists(), "Changed repository digest created an apply journal.")
        observations["same_version_changed_repository_digest_rejected"] = "passed"
        write_repo_database("2.0-1", *version2)

        write_repo_database("3.0-1", *version3)
        assert_rejected_without_changes(helper, approved_v2, STATUS_STALE)
        assert_progress_rejected_without_changes(helper, approved_v2, STATUS_STALE)
        require(not JOURNAL.exists(), "Stale plan created an apply journal.")
        observations["stale_plan_rejected"] = "passed"
        observations["progress_stale_plan_rejected_without_events"] = "passed"

        write_repo_database("2.0-1", *version2)
        legacy_plan(helper, user, "1.0-1", "2.0-1")
        approved_v2 = approved_plan(helper, user, "1.0-1", "2.0-1", version2[2])
        lock_bytes = b"external pacman lock sentinel\n"
        with LOCK.open("xb") as lock:
            lock.write(lock_bytes)
        try:
            assert_transaction_status(
                helper,
                expected_status="busy",
                expected_journal="none",
                expected_lock=True,
            )
            assert_rejected_without_changes(helper, approved_v2, STATUS_BUSY)
            require(LOCK.read_bytes() == lock_bytes, "Apply changed the externally created database lock.")
            require(not JOURNAL.exists(), "Busy apply created an apply journal.")
        finally:
            require(LOCK.is_file() and LOCK.read_bytes() == lock_bytes, "External lock was lost before fixture cleanup.")
            LOCK.unlink()
        observations["external_lock_preserved"] = "passed"

        progress_result = apply_with_progress(helper, approved_v2, user=user)
        require(
            progress_result.returncode == 0 and not progress_result.stderr,
            f"Progress-mode VM apply returned {progress_result.returncode}. "
            f"{progress_result.stderr[:512].decode('ascii', errors='replace').strip()}",
        )
        progress_events = parse_progress_events(progress_result.stdout)
        require(
            progress_events == ["commit_started", "applying", "committed"],
            f"Progress-mode apply emitted an unexpected event order: {progress_events!r}.",
        )
        require(package_query() == "2.0-1", "Progress-mode apply did not upgrade the isolated package database.")
        require(PACKAGE_FILE.read_bytes() == b"new authorized upgrade payload\n", "Progress-mode apply did not install the new package payload.")
        require(JOURNAL.read_bytes() == b"committed\n", "Progress-mode apply did not commit its durable journal state.")
        require(not LOCK.exists(), "Successful progress-mode apply left the isolated pacman database locked.")
        observations["progress_authorized_upgrade"] = {
            "from": "1.0-1",
            "to": "2.0-1",
            "events": progress_events,
            "sha256": version2[2],
        }

        assert_vm_cli_stale_replay(cli, approved_v2, user=user)
        observations["vm_cli_stale_replay_after_committed_journal"] = {
            "approval_from": "1.0-1",
            "current_version": "2.0-1",
            "prior_journal": "committed",
            "status_fallback": "committed",
        }

        import validate_upgrade_dependencies as dependencies
        approved_v3 = dependencies.prepare(sys.modules[__name__], helper, "3.0-1", version3)
        import validate_upgrade_failures as failures
        observations["isolated_failures"] = failures.rehearse(approved_v3)
        result = apply(helper, approved_v3, user=user)
        require(
            result.returncode == 0 and not result.stdout,
            f"Legacy explicitly approved VM apply returned {result.returncode}. "
            f"{result.stderr[:512].decode('ascii', errors='replace').strip()}",
        )
        require(package_query() == "3.0-1", "Legacy authorized apply did not upgrade the isolated package database.")
        require(PACKAGE_FILE.read_bytes() == b"legacy authorized upgrade payload\n", "Legacy authorized apply did not install its package payload.")
        require(JOURNAL.read_bytes() == b"committed\n", "Legacy successful apply did not commit its durable journal state.")
        require(not LOCK.exists(), "Legacy successful apply left the isolated pacman database locked.")
        assert_transaction_status(
            helper,
            expected_status="committed",
            expected_journal="committed",
            expected_lock=False,
        )
        observations["dependency_install"] = dependencies.verify(sys.modules[__name__], "3.0-1")
        observations["dependency_failures"] = ["signed-metadata-disagreement", "unsatisfied-requirement"]
        observations["legacy_authorized_upgrade"] = {"from": "2.0-1", "to": "3.0-1", "sha256": version3[2], "journal": "committed"}

        approved_v4 = dependencies.prepare(sys.modules[__name__], helper, "4.0-1", version4)
        backpressure_status, prefilled, pipe_after_apply, backpressure_stderr = apply_with_prefilled_progress_pipe(
            helper,
            approved_v4,
            user=user,
        )
        require(
            backpressure_status == 0 and not backpressure_stderr,
            f"Progress apply with a full stdout pipe returned {backpressure_status}. "
            f"{backpressure_stderr[:512].decode('ascii', errors='replace').strip()}",
        )
        require(prefilled and pipe_after_apply == prefilled, "Backpressure apply wrote progress bytes into the full pipe.")
        require(package_query() == "4.0-1", "Full-pipe progress backpressure cancelled the package upgrade.")
        require(PACKAGE_FILE.read_bytes() == b"backpressure authorized upgrade payload\n", "Backpressure apply did not install its package payload.")
        require(JOURNAL.read_bytes() == b"committed\n", "Backpressure apply did not commit its durable journal state.")
        require(not LOCK.exists(), "Backpressure apply left the isolated pacman database locked.")
        assert_transaction_status(
            helper,
            expected_status="committed",
            expected_journal="committed",
            expected_lock=False,
        )
        observations["runtime_replacement"] = dependencies.verify(sys.modules[__name__], "4.0-1")
        observations["progress_backpressure_did_not_cancel_commit"] = {
            "pipe_prefilled_bytes": len(prefilled),
            "package_version": "4.0-1",
            "journal": "committed",
            "lock_released": True,
        }

        write_repo_database("5.0-1", *version5)
        approved_v5 = approved_plan(helper, user, "4.0-1", "5.0-1", version5[2])
        interruption_status, interrupted_stdout, _interrupted_stderr = run_progress_interruption(helper, approved_v5)
        require(interruption_status != 0, "Interrupted apply unexpectedly succeeded.")
        interrupted_events = parse_progress_events(interrupted_stdout)
        require(
            interrupted_events == ["commit_started", "applying"]
            and "committed" not in interrupted_events
            and "recovery_required" not in interrupted_events,
            f"Interrupted progress stream was not a partial applying stream: {interrupted_events!r}.",
        )
        require(JOURNAL.read_bytes() == b"in-progress\n", "Interrupted apply did not retain its in-progress journal state.")
        require(LOCK.is_file(), "Interrupted apply did not preserve the outstanding package-manager lock.")
        assert_transaction_status(
            helper,
            expected_status="recovery_required",
            expected_journal="in_progress",
            expected_lock=True,
        )
        assert_rejected_without_changes(helper, approved_v5, STATUS_RECOVERY_REQUIRED)
        require(JOURNAL.read_bytes() == b"in-progress\n" and LOCK.is_file(), "Recovery-required retry altered the interrupted transaction markers.")
        observations["live_commit_exclusion"] = {
            "existing_owner_alive": True, "same_lock_and_journal": True,
            "competing_request_exit": STATUS_RECOVERY_REQUIRED, "competing_progress_events": 0,
        }
        observations["progress_interruption_and_recovery_gate"] = {
            "events": interrupted_events,
            "journal": "in-progress",
            "lock_preserved": True,
            "retry_exit_code": STATUS_RECOVERY_REQUIRED,
        }

        require(not os.path.lexists(JOURNAL_TEMP), "Temporary journal marker already exists before its status fixture.")
        partial_marker = b"incomplete journal write\n"
        with JOURNAL_TEMP.open("xb") as marker:
            marker.write(partial_marker)
        JOURNAL_TEMP.chmod(0o600)
        try:
            assert_transaction_status(
                helper,
                expected_status="recovery_required",
                expected_journal="uncertain",
                expected_lock=True,
            )
        finally:
            try:
                require(
                    JOURNAL_TEMP.is_file()
                    and not JOURNAL_TEMP.is_symlink()
                    and JOURNAL_TEMP.read_bytes() == partial_marker,
                    "Transaction-status inspection altered the temporary journal marker.",
                )
            finally:
                JOURNAL_TEMP.unlink(missing_ok=True)
        require(not os.path.lexists(JOURNAL_TEMP), "Temporary journal marker cleanup did not complete.")
        observations["partial_journal_status_read_only"] = "passed"

        require(package_query() == "4.0-1", "Direct-helper interruption changed the package version before fixture reset.")
        require(PACKAGE_FILE.read_bytes() == b"backpressure authorized upgrade payload\n", "Direct-helper interruption changed the installed payload before fixture reset.")
        require(JOURNAL.is_file() and not JOURNAL.is_symlink() and JOURNAL.read_bytes() == b"in-progress\n", "Direct-helper interruption journal changed before fixture reset.")
        require(LOCK.is_file() and not LOCK.is_symlink(), "Direct-helper interruption lock changed before fixture reset.")
        JOURNAL.unlink()
        LOCK.unlink()
        assert_transaction_status(
            helper,
            expected_status="idle",
            expected_journal="none",
            expected_lock=False,
        )
        observations["direct_interruption_fixture_reset"] = "passed"

        assert_vm_cli_commit(
            cli,
            helper,
            approved_v5,
            from_version="4.0-1",
            to_version="5.0-1",
            expected_payload=b"interrupted authorized upgrade payload\n",
            user=user,
        )
        observations["vm_cli_confirmed_commit"] = {
            "from": "4.0-1",
            "to": "5.0-1",
            "sha256": version5[2],
            "journal": "committed",
        }

        write_repo_database("6.0-1", *version6)
        approved_v6 = approved_plan(helper, user, "5.0-1", "6.0-1", version6[2])
        cli_interruption_code, cli_interruption_stdout, cli_interruption_stderr, interrupted_helper_pid = run_vm_cli_interruption(
            cli,
            helper,
            approved_v6,
            user=user,
        )
        cli_stderr_text = cli_interruption_stderr.decode("utf-8", errors="replace").lower()
        cli_stdout_lines = cli_interruption_stdout.decode("utf-8", errors="strict").splitlines()
        require(cli_interruption_code == 5, "Interrupted VM CLI did not exit with the recovery-required code.")
        require(
            cli_stdout_lines[:2] == ["VM upgrade: starting commit.", "VM upgrade: applying packages."]
            and "VM upgrade: committed." not in cli_stdout_lines,
            f"VM CLI did not preserve its partial phase stream after helper interruption: {cli_stdout_lines!r}.",
        )
        require(
            "status snapshot: recovery_required" in cli_stderr_text
            and "journal: in_progress" in cli_stderr_text
            and "database lock present" in cli_stderr_text,
            "VM CLI did not report the scoped status fallback after helper interruption.",
        )
        require(JOURNAL.read_bytes() == b"in-progress\n" and LOCK.is_file(), "Interrupted VM CLI apply did not preserve recovery markers.")
        assert_transaction_status(
            helper,
            expected_status="recovery_required",
            expected_journal="in_progress",
            expected_lock=True,
        )
        assert_rejected_without_changes(helper, approved_v6, STATUS_RECOVERY_REQUIRED)
        require(JOURNAL.read_bytes() == b"in-progress\n" and LOCK.is_file(), "Recovery-required helper retry altered the VM CLI transaction markers.")
        observations["vm_cli_interruption_and_recovery"] = {
            "events_before_interruption": cli_stdout_lines,
            "helper_pid_interrupted": interrupted_helper_pid,
            "journal": "in-progress",
            "lock_preserved": True,
            "status_fallback": "recovery_required",
            "retry_exit_code": STATUS_RECOVERY_REQUIRED,
        }
        return {"schema_version": 1, "status": "passed", "observations": observations}
    finally:
        SUDOERS_RULE.unlink()
        run(["/usr/bin/visudo", "-c", "-f", "/etc/sudoers"])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--guest", action="store_true", required=True)
    parser.add_argument("--helper", type=Path, required=True)
    args = parser.parse_args()
    report: dict = {"schema_version": 1, "status": "failed", "observations": {}}
    try:
        report = guest(args.helper)
        return 0
    except (ValidationError, OSError, ValueError, subprocess.SubprocessError, tarfile.TarError) as error:
        report["error"] = str(error) if isinstance(error, ValidationError) else f"Guest fixture stopped with {type(error).__name__}."
        print(report["error"], file=sys.stderr)
        return 1
    except Exception as error:
        report["error"] = f"Unexpected guest fixture failure ({type(error).__name__})."
        return 1
    finally:
        print(json.dumps(report, separators=(",", ":")), flush=True)


if __name__ == "__main__":
    # Child runners import this file by name. Keep one ValidationError type
    # so their controlled diagnostics survive the guest report boundary.
    sys.modules["validate_authorized_upgrade_guest"] = sys.modules[__name__]
    raise SystemExit(main())
