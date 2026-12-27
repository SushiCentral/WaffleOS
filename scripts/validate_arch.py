#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Read-only native validation in an existing, ordinary-user Arch environment.

Installs nothing, starts no host services, and never refreshes package databases.
Creates only its own temporary runtime and a local evidence report.
"""

from __future__ import annotations

import argparse
from collections.abc import Callable
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
MAX_RESPONSE = 1024 * 1024
MAX_UPDATES = 750
API_VERSION = 2
PAGE_SIZE = 100


class ValidationError(Exception):
    """A bounded, safe diagnostic for the validation report."""


def require(condition: bool, summary: str) -> None:
    if not condition:
        raise ValidationError(summary)


def preflight(remote: str | None, scope: str = "system") -> None:
    require(sys.platform == "linux", "Native validation requires Linux; no Windows fallback is used.")
    require(os.geteuid() != 0, "Run native validation as an ordinary user, not root.")
    require(os.getuid() == os.geteuid() and os.getgid() == os.getegid(), "Set-ID execution is refused.")
    require(scope in ("system", "user"), "Flatpak scope must be system or user.")
    require(platform.machine() == "x86_64", "This validation target is currently x86-64 only.")
    release = Path("/etc/os-release").read_text(encoding="utf-8")
    require(any(line in ("ID=arch", 'ID="arch"') for line in release.splitlines()), "Native package validation requires Arch Linux.")
    for tool in ("cargo", "rustc", "pacman", "pacman-conf", "cc"):
        require(shutil.which(tool) is not None, f"Required tool is unavailable: {tool}. No tools were installed.")
    require(Path("/usr/bin/pacman").is_file(), "The native adapter requires /usr/bin/pacman.")
    if remote is not None:
        require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}", remote) is not None, "Flatpak remote must be an existing remote name, never a path or URL.")
        require(Path("/usr/bin/flatpak").is_file(), "Optional Flatpak validation requires an existing /usr/bin/flatpak.")


def run_check(report: dict, label: str, args: list[str], *, env: dict | None = None, timeout: int = 600) -> None:
    print(f"Checking {label}...", flush=True)
    started = time.monotonic()
    result = subprocess.run(args, cwd=ROOT, env=env, timeout=timeout, check=False)
    report["checks"].append({"name": label, "exit_code": result.returncode, "seconds": round(time.monotonic() - started, 3)})
    require(result.returncode == 0, f"Validation check failed: {label}.")


def version(program: str) -> str:
    output = subprocess.run([program, "--version"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10, check=False)
    require(output.returncode == 0, "A backend/tool version query failed.")
    text = output.stdout.decode("utf-8", errors="strict").strip()
    require(len(text) <= 4096 and not any(ord(ch) < 32 and ch != "\n" for ch in text), "A tool returned invalid version text.")
    return text


def exchange(path: Path, request: bytes) -> dict:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(10)
        stream.connect(str(path))
        stream.sendall(request + b"\n")
        response = bytearray()
        while b"\n" not in response:
            part = stream.recv(min(8192, MAX_RESPONSE + 1 - len(response)))
            require(bool(part), "The service closed a request without a response.")
            response.extend(part)
            require(len(response) <= MAX_RESPONSE, "The service exceeded its response size limit.")
        return json.loads(bytes(response).split(b"\n", 1)[0])


def wait_ready(process: subprocess.Popen, path: Path) -> None:
    expires = time.monotonic() + 10
    while time.monotonic() < expires:
        require(process.poll() is None, "The daemon exited before becoming ready.")
        if path.exists():
            try:
                response = exchange(path, json.dumps({"version": API_VERSION, "id": 1, "operation": {"type": "health"}}).encode())
                if response.get("outcome", {}).get("status") == "ok":
                    return
            except (OSError, json.JSONDecodeError):
                pass
        time.sleep(0.025)
    raise ValidationError("The daemon did not become ready within ten seconds.")


def cli(binary: Path, env: dict, *args: str) -> dict:
    response = cli_response(binary, env, *args)
    require(response["outcome"]["status"] == "ok", "The real diagnostic client failed a read-only request.")
    return response["outcome"]["data"]


def cli_response(binary: Path, env: dict, *args: str) -> dict:
    """Return either typed client outcome while enforcing bounded output."""
    result = subprocess.run([str(binary), *args], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20, check=False)
    require(len(result.stdout) <= MAX_RESPONSE, "The diagnostic client returned excessive output.")
    require(len(result.stderr) <= 65536, "The diagnostic client returned excessive diagnostics.")
    response = json.loads(result.stdout)
    outcome = response.get("outcome", {})
    require(response.get("version") == API_VERSION and outcome.get("status") in ("ok", "error"), "The diagnostic client returned an invalid response.")
    if outcome["status"] == "ok":
        require(result.returncode == 0, "The diagnostic client returned success with a failing exit status.")
    else:
        require(result.returncode != 0 and isinstance(outcome.get("error"), dict), "The diagnostic client returned an invalid error response.")
    return response


def check_missing_flatpak_remote(response: dict) -> None:
    """A fresh installation has no remote and must not guess one."""
    outcome = response.get("outcome", {})
    require(response.get("version") == API_VERSION and outcome.get("status") == "error"
            and outcome.get("error", {}).get("code") == "backend_unavailable",
            "Missing configured remote should make update checks unavailable.")


def pacman_inventory(client: Path, env: dict) -> dict[str, str]:
    """Compare every API page with the local pacman database, then reuse its versions."""
    result = subprocess.run(
        ["/usr/bin/pacman", "-Q"],
        env={**env, "LC_ALL": "C"},
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=20,
        check=False,
    )
    require(result.returncode == 0 and not result.stderr, "pacman could not query installed packages.")
    return verify_inventory_pages(result.stdout, lambda *args: cli(client, env, *args))


def verify_inventory_pages(output: bytes, read: Callable[..., dict]) -> dict[str, str]:
    """Use the same independent inventory check with a native or installed client."""
    require(0 < len(output) <= 4 * MAX_RESPONSE, "pacman returned an empty or oversized inventory.")
    rows = [line.split() for line in output.decode("utf-8").splitlines()]
    require(all(len(row) == 2 for row in rows), "pacman returned an invalid installed package record.")
    versions = dict(rows)
    require(len(versions) == len(rows), "pacman returned duplicate installed package names.")
    names = sorted(versions)
    # Derive every expected offset locally. A server returning a stale or cyclic
    # next_offset cannot skip rows or keep the validator in an infinite loop.
    for offset in range(0, len(names), PAGE_SIZE):
        args = ["installed", "system"]
        if offset:
            args.append(str(offset))
        data = read(*args)
        page = data.get("results", {})
        end = offset + PAGE_SIZE
        expected = [
            {"name": name, "id": name, "version": versions[name], "origin": None,
             "scope": "system", "source": "system"}
            for name in names[offset:end]
        ]
        require(
            data.get("type") == "installed" and page == {
                "packages": expected,
                "total": len(names),
                "failures": [],
                "offset": offset,
                "next_offset": end if end < len(names) else None,
            },
            "The installed-package page differs from pacman's local inventory.",
        )
    return versions


def pacman_updates(env: dict) -> tuple[list[dict], int]:
    """Read cached upgrade candidates without refreshing package databases."""
    result = subprocess.run(
        ["/usr/bin/pacman", "-Qu"],
        env={**env, "LC_ALL": "C"},
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=20,
        check=False,
    )
    require(len(result.stdout) <= 4 * MAX_RESPONSE, "pacman returned excessive update output.")
    require(len(result.stderr) <= 65536, "pacman returned excessive diagnostic output.")
    require(not result.stderr, "pacman diagnosed a problem while querying updates.")
    if result.returncode == 1:
        require(not result.stdout, "pacman returned update records with the no-updates exit status.")
    else:
        require(result.returncode == 0, "pacman could not query available updates.")

    output = result.stdout.decode("utf-8", errors="strict")
    packages = []
    for line in output.splitlines():
        match = re.fullmatch(r"([^\s]+) ([^\s]+) -> ([^\s]+)( \[ignored\])?", line)
        require(match is not None, "pacman returned an invalid update record.")
        name, installed_version, available_version, ignored = match.groups()
        packages.append(
            {
                "name": name,
                "installed_version": installed_version,
                "available_version": available_version,
                "ignored": ignored is not None,
            }
        )
    require(len({item["name"] for item in packages}) == len(packages), "pacman returned duplicate update records.")
    packages.sort(key=lambda item: item["name"])
    return packages, result.returncode


def compare_updates(response: dict, expected: list[dict]) -> None:
    results = response.get("results", {})
    require(
        response.get("type") == "updates"
        and isinstance(results, dict)
        and results.get("packages") == expected[:MAX_UPDATES]
        and results.get("truncated") is (len(expected) > MAX_UPDATES),
        "The available-updates response differs from pacman's cached upgrade candidates.",
    )


def pacman_dbpath(env: dict) -> Path:
    result = subprocess.run(
        ["/usr/bin/pacman-conf", "DBPath"],
        env={**env, "LC_ALL": "C"},
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=10,
        check=False,
    )
    require(result.returncode == 0 and not result.stderr, "pacman-conf could not resolve the active database path.")
    raw = result.stdout.decode("utf-8", errors="strict").strip()
    path = Path(raw)
    require(bool(raw) and "\n" not in raw and len(raw) <= 4096 and path.is_absolute(), "pacman-conf returned an invalid database path.")
    path = path.resolve(strict=True)
    require(path.is_dir(), "pacman-conf returned a non-directory database path.")
    return path


def pacman_db_snapshot(dbpath: Path) -> dict[str, tuple[str, str]]:
    """Hash local/sync database bytes and symlink targets without following links."""
    snapshot = {}
    for name in ("local", "sync"):
        root = dbpath / name
        if not os.path.lexists(root):
            snapshot[name] = ("missing", "")
            continue
        if root.is_symlink():
            snapshot[name] = ("symlink", os.readlink(root))
            continue
        require(root.is_dir(), "Pacman database inventory contains a non-directory entry.")
        for current, directories, files in os.walk(root, followlinks=False):
            directories.sort()
            files.sort()
            for child_name in list(directories):
                child = Path(current) / child_name
                relative = child.relative_to(dbpath).as_posix()
                if child.is_symlink():
                    snapshot[relative] = ("symlink", os.readlink(child))
                    directories.remove(child_name)
                else:
                    snapshot[relative] = ("directory", "")
            for child_name in files:
                child = Path(current) / child_name
                relative = child.relative_to(dbpath).as_posix()
                if child.is_symlink():
                    snapshot[relative] = ("symlink", os.readlink(child))
                else:
                    metadata = child.lstat()
                    require(stat.S_ISREG(metadata.st_mode), "Pacman database inventory contains a special file.")
                    snapshot[relative] = ("file", hashlib.sha256(child.read_bytes()).hexdigest())
    return snapshot


def pacman_upgrade_print(env: dict) -> tuple[list[dict], int, bool]:
    """Use pacman's cached resolver as the add-side oracle; never refresh or log."""
    result = subprocess.run(
        ["/usr/bin/pacman", "-Sup", "--logfile", "/dev/null", "--print-format=%r/%n=%v"],
        env={**env, "LC_ALL": "C"},
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=60,
        check=False,
    )
    require(len(result.stdout) <= 4 * MAX_RESPONSE, "pacman returned excessive upgrade-preview output.")
    require(len(result.stderr) <= 65536, "pacman returned excessive upgrade-preview diagnostics.")
    if result.returncode != 0:
        return [], result.returncode, bool(result.stderr)
    require(not result.stderr, "pacman diagnosed a problem while printing upgrade targets.")
    output = result.stdout.decode("utf-8", errors="strict")
    additions = []
    for line in output.splitlines():
        match = re.fullmatch(r"([A-Za-z0-9@_+][A-Za-z0-9@._+-]{0,127})/([A-Za-z0-9@_+][A-Za-z0-9@._+-]{0,127})=([^\s]+)", line)
        require(match is not None, "pacman returned an invalid upgrade-preview row.")
        repository, name, available_version = match.groups()
        additions.append({"name": name, "available_version": available_version, "repository": repository})
    require(len({item["name"] for item in additions}) == len(additions), "pacman returned duplicate upgrade-preview rows.")
    additions.sort(key=lambda item: item["name"])
    return additions, result.returncode, False


def compare_upgrade_preview(response: dict, expected_additions: list[dict]) -> tuple[str, dict | None]:
    outcome = response["outcome"]
    if outcome["status"] == "error":
        error = outcome["error"]
        require(error.get("code") == "resolution_failed", "The upgrade preview failed outside resolver preparation.")
        return "resolution_failed", None

    data = outcome.get("data", {})
    preview = data.get("preview", {})
    actual = preview.get("additions")
    require(
        data.get("type") == "upgrade_preview"
        and isinstance(actual, list)
        and isinstance(preview.get("removals"), list)
        and isinstance(preview.get("replacements"), list),
        "The upgrade-preview response has an invalid shape.",
    )
    require(actual == expected_additions, "The upgrade-preview additions differ from pacman's cached resolver targets.")
    return "resolved", preview


def native_upgrade_preview(client: Path, env: dict, installed_versions: dict[str, str]) -> dict:
    """Compare the typed preview to pacman when resolution succeeds, with byte snapshots."""
    dbpath = pacman_dbpath(env)
    before = pacman_db_snapshot(dbpath)
    response = cli_response(client, env, "upgrade-preview")
    after = pacman_db_snapshot(dbpath)
    require(before == after, "The upgrade-preview request changed pacman database bytes.")

    outcome = response["outcome"]
    lock_exists = os.path.lexists(dbpath / "db.lck")
    if lock_exists:
        require(
            outcome["status"] == "error" and outcome["error"].get("code") == "busy",
            "The upgrade preview did not report pacman's active database lock.",
        )
        return {"status": "busy", "database_unchanged": True}

    oracle, oracle_status, has_diagnostic = pacman_upgrade_print(env)
    if oracle_status == 0:
        expected = [
            {
                "name": item["name"],
                "installed_version": installed_versions.get(item["name"]),
                "available_version": item["available_version"],
                "repository": item["repository"],
            }
            for item in oracle
        ]
        status, preview = compare_upgrade_preview(response, expected)
        if status == "resolution_failed":
            return {
                "status": status,
                "pacman_print_additions": len(oracle),
                "database_unchanged": True,
            }
        require(preview is not None, "The upgrade preview did not return a resolved plan.")
        return {
            "status": status,
            "additions": len(preview["additions"]),
            "removals": len(preview["removals"]),
            "replacements": len(preview["replacements"]),
            "database_unchanged": True,
        }

    require(has_diagnostic, "pacman failed to print upgrade targets without a resolver diagnostic.")
    status, _ = compare_upgrade_preview(response, [])
    require(status == "resolution_failed", "The upgrade preview did not report pacman's resolver failure.")
    return {"status": status, "database_unchanged": True}


def start_daemon(binary: Path, config: Path, env: dict, log) -> subprocess.Popen:
    return subprocess.Popen([str(binary), "--config", str(config)], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log)


def stop_daemon(process: subprocess.Popen, stop_signal: int) -> None:
    if process.poll() is None:
        process.send_signal(stop_signal)
    require(process.wait(timeout=10) == 0, "The daemon did not shut down cleanly.")


def cleanup_daemon(process: subprocess.Popen | None) -> None:
    """Bound cleanup even if a startup/shutdown assertion fails."""
    if process is not None and process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def expect_startup_refusal(binary: Path, config: Path, env: dict, log) -> None:
    process = start_daemon(binary, config, env, log)
    try:
        require(process.wait(timeout=10) != 0, "The daemon unexpectedly accepted an unsafe or occupied runtime.")
    finally:
        cleanup_daemon(process)


def smoke(report: dict, remote: str | None, scope: str = "system") -> None:
    daemon = ROOT / "target/debug/waffled"
    client = ROOT / "target/debug/waffle-client"
    require(daemon.is_file() and client.is_file(), "The validation build did not produce both binaries.")
    with tempfile.TemporaryDirectory(prefix="waffle-native-") as temporary:
        base = Path(temporary).resolve()
        base.chmod(0o700)
        runtime = base / "runtime"
        runtime.mkdir(mode=0o700)
        config = base / "waffled.toml"
        config.write_text(f'backend_timeout_ms = 5000\nrequest_timeout_ms = 15000\nflatpak_scope = "{scope}"\n' + (f'flatpak_remote = "{remote}"\n' if remote else ""), encoding="utf-8")
        env = os.environ.copy()
        env["XDG_RUNTIME_DIR"] = str(runtime)
        path = runtime / "waffle/waffled.sock"
        process = None
        with (base / "daemon.jsonl").open("wb") as log:
            try:
                process = start_daemon(daemon, config, env, log)
                wait_ready(process, path)
                require(stat.S_IMODE(path.stat().st_mode) == 0o600, "Socket permissions are not 0600.")
                require(stat.S_IMODE(path.parent.stat().st_mode) == 0o700, "Runtime child permissions are not 0700.")
                require(path.stat().st_uid == os.geteuid(), "Socket owner differs from the ordinary test user.")
                health = cli(client, env, "health")
                require(health.get("mutations_enabled") is False, "The service advertised mutations.")
                info = cli(client, env, "system-info")
                require(info.get("os") == "linux" and info.get("architecture") == "x86_64", "System information did not match the native test target.")
                results = cli(client, env, "search", "system", "bash")["results"]
                candidates = [item for item in results["candidates"] if item["name"] == "bash"]
                require(bool(candidates), "Existing pacman databases did not contain bash.")
                package = cli(client, env, "metadata", "system", candidates[0]["id"])["package"]
                require(package["id"] == candidates[0]["id"], "Package metadata identity did not match search.")
                require(package["scope"] == "system", "Pacman metadata returned an invalid scope.")
                installed = pacman_inventory(client, env)
                if Path("/usr/bin/flatpak").is_file():
                    declarations = cli(client, env, "runtime-apps", "flatpak", "org.example.Platform/x86_64/1")
                    require(declarations["type"] == "flatpak_runtime_apps"
                            and declarations["results"]["scope"] == scope,
                            "Runtime declaration lookup returned the wrong installation.")
                    report["observations"]["flatpak_declarations_scope"] = scope
                    flatpak_inventory = cli(client, env, "installed", "flatpak")["results"]
                    require(
                        not flatpak_inventory["failures"]
                        and all(item["scope"] == scope and item["source"] == "flatpak"
                                for item in flatpak_inventory["packages"]),
                        "Flatpak inventory failed or crossed installation scopes.",
                    )
                    report["observations"]["flatpak_installed_inventory"] = {"scope": scope, "count": flatpak_inventory["total"]}
                available_updates, updates_exit_code = pacman_updates(env)
                updates = cli(client, env, "updates")
                compare_updates(updates, available_updates)
                upgrade_preview = native_upgrade_preview(
                    client,
                    env,
                    installed,
                )
                report["observations"].update(
                    {
                        "native_client_daemon": "passed",
                        "system_package": package["id"],
                        "installed_packages": len(installed),
                        "installed_inventory": {
                            "status": "passed",
                            "count": len(installed),
                            "first_page": min(len(installed), PAGE_SIZE),
                        },
                        "available_updates": len(available_updates),
                        "available_updates_truncated": updates["results"]["truncated"],
                        "pacman_updates_exit_code": updates_exit_code,
                        "upgrade_preview": upgrade_preview,
                        "socket_mode": "0600",
                        "directory_mode": "0700",
                    }
                )
                if remote:
                    matches = cli(client, env, "search", "flatpak", "org")["results"]["candidates"]
                    require(bool(matches), "The existing Flatpak catalog contained no matching application.")
                    item = cli(client, env, "metadata", "flatpak", matches[0]["id"])["package"]
                    require(item["origin"] == remote, "Flatpak returned an unexpected origin.")
                    require(item["scope"] == scope, "Flatpak returned an unexpected installation scope.")
                    report["observations"]["flatpak_package"] = item["id"]
                    available = cli(client, env, "updates", "flatpak")
                    result = available["results"]
                    require(available["type"] == "flatpak_updates" and result["scope"] == scope
                            and result["remote"] == remote and isinstance(result["packages"], list),
                            "The Flatpak updates response has the wrong source.")
                    runtimes = cli(client, env, "updates", "flatpak", "runtime")
                    runtime_results = runtimes["results"]
                    require(runtimes["type"] == "flatpak_runtime_updates" and runtime_results["scope"] == scope
                            and runtime_results["remote"] == remote and isinstance(runtime_results["packages"], list),
                            "The Flatpak runtime response has the wrong source.")
                    report["observations"]["flatpak_cached_runtime_updates"] = {
                        "scope": scope, "count": len(runtime_results["packages"]),
                        "truncated": runtime_results["truncated"],
                    }
                    report["observations"]["flatpak_cached_updates"] = {
                        "scope": scope, "count": len(result["packages"]), "truncated": result["truncated"],
                    }
                else:
                    check_missing_flatpak_remote(cli_response(client, env, "updates", "flatpak"))
                    check_missing_flatpak_remote(cli_response(
                        client, env, "update-info", "flatpak", "org.example.Test/x86_64/stable"))
                    for args in (("updates", "flatpak", "runtime"),
                                 ("update-info", "flatpak", "runtime", "org.example.Platform/x86_64/1")):
                        check_missing_flatpak_remote(cli_response(client, env, *args))
                    report["observations"]["flatpak_runtime_updates_without_remote"] = "unavailable"
                    report["observations"]["flatpak_updates_without_remote"] = "unavailable"
                for payload, code in [
                    (b"not-json", "malformed_request"),
                    (b'{"version":99,"id":7,"operation":{"type":"health"}}', "unsupported_version"),
                    (b'{"version":1,"id":7,"operation":{"type":"health"}}', "unsupported_version"),
                    (b'{"version":2,"id":7,"operation":{"type":"install"}}', "unsupported_operation"),
                    (b'{"version":2,"id":7,"operation":{"type":"health","username":"root"}}', "unsupported_operation"),
                    (b"x" * 16384, "invalid_input"),
                ]:
                    outcome = exchange(path, payload).get("outcome", {})
                    require(outcome.get("status") == "error" and outcome.get("error", {}).get("code") == code, "Native malformed-input rejection failed.")
                before = path.stat().st_ino
                expect_startup_refusal(daemon, config, env, log)
                require(path.stat().st_ino == before, "Duplicate startup changed the original socket.")
                cli(client, env, "health")
                stop_daemon(process, signal.SIGTERM)
                process = None
                require(not path.exists(), "SIGTERM did not clean up the socket.")
                process = start_daemon(daemon, config, env, log)
                wait_ready(process, path)
                stop_daemon(process, signal.SIGINT)
                process = None
                require(not path.exists(), "SIGINT did not clean up the socket.")
                # Only our own temporary file is created/removed; existing paths must survive.
                path.write_bytes(b"do not replace")
                expect_startup_refusal(daemon, config, env, log)
                require(path.read_bytes() == b"do not replace", "The daemon modified a pre-existing path.")
                path.unlink()
                runtime.chmod(0o755)
                expect_startup_refusal(daemon, config, env, log)
                runtime.chmod(0o700)
                report["observations"].update({"malformed_protocol": "passed", "duplicate_start": "passed", "sigterm_sigint_cleanup": "passed", "path_collision_preserved": "passed", "unsafe_runtime_refused": "passed"})
            finally:
                cleanup_daemon(process)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--flatpak-remote", help="An existing remote in the selected scope; never added by this runner.")
    parser.add_argument("--flatpak-scope", choices=("system", "user"), default="system", help="Flatpak installation namespace; default system.")
    args = parser.parse_args()
    report = {"schema_version": 1, "started_utc": dt.datetime.now(dt.timezone.utc).isoformat(), "status": "failed", "checks": [], "observations": {}, "limitations": ["Container runs do not validate VM boot, systemd, cross-user credentials or recovery.", "Flatpak catalog reads are tested only when an existing remote is explicitly selected; local inventory is checked separately when the tool exists."]}
    report_path = None
    try:
        preflight(args.flatpak_remote, args.flatpak_scope)
        evidence = ROOT / ".local/validation"
        try:
            evidence.mkdir(parents=True, exist_ok=True, mode=0o700)
        except PermissionError as error:
            raise ValidationError("The test user cannot create evidence in the source workspace. Check workspace ownership.") from error
        stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
        report_path = evidence / f"arch-{stamp}.json"
        report["versions"] = {name: version(name) for name in ("rustc", "cargo", "pacman")}
        if Path("/usr/bin/flatpak").is_file():
            report["versions"]["flatpak"] = version("flatpak")
        checks = [
            ("runner safety", [sys.executable, "-m", "unittest", "discover", "-s", "scripts/tests", "-v"]),
            ("formatting", ["cargo", "fmt", "--all", "--", "--check"]),
            ("clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"]),
            ("locked build", ["cargo", "build", "--workspace", "--locked"]),
            ("unit and protocol tests", ["cargo", "test", "--workspace", "--locked"]),
        ]
        for label, command in checks:
            run_check(report, label, command)
            if label == "locked build":
                run_check(report, "offline upgrade-preview ALPM fixtures", [sys.executable, "scripts/validate_upgrade_preview_fixture.py"])
        integration_env = os.environ.copy()
        integration_env["WAFFLE_ARCH_INTEGRATION"] = "1"
        run_check(report, "native pacman", ["cargo", "test", "-p", "waffle-package-engine", "--locked", "--test", "arch_read_only", "pacman_", "--", "--ignored"], env=integration_env)
        if Path("/usr/bin/flatpak").is_file():
            run_check(report, "native Flatpak installed scopes", ["cargo", "test", "-p", "waffle-package-engine", "--locked", "--test", "arch_read_only", "flatpak_installed_scopes", "--", "--ignored", "--exact"], env=integration_env)
        if args.flatpak_remote:
            integration_env["WAFFLE_TEST_FLATPAK_REMOTE"] = args.flatpak_remote
            integration_env["WAFFLE_TEST_FLATPAK_SCOPE"] = args.flatpak_scope
            run_check(report, "native Flatpak", ["cargo", "test", "-p", "waffle-package-engine", "--locked", "--test", "arch_read_only", "flatpak_cached_catalog_then_metadata", "--", "--ignored", "--exact"], env=integration_env)
        print("Checking real client, daemon, permissions, protocol and shutdown...", flush=True)
        smoke(report, args.flatpak_remote, args.flatpak_scope)
        report["status"] = "passed"
        return 0
    except (ValidationError, OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
        # Avoid echoing subprocess output, request payloads, environment values or paths.
        summary = str(error) if isinstance(error, ValidationError) else f"Validation stopped with {type(error).__name__}; inspect local check output."
        report["error"] = summary
        print(summary, file=sys.stderr)
        return 1
    finally:
        if report_path is not None:
            report["finished_utc"] = dt.datetime.now(dt.timezone.utc).isoformat()
            with report_path.open("x", encoding="utf-8") as output:
                json.dump(report, output, indent=2)
                output.write("\n")
            print(f"Evidence saved: {report_path.name}", flush=True)


if __name__ == "__main__":
    raise SystemExit(main())
