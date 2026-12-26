#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Read-only native validation in an existing, ordinary-user Arch environment.

Installs nothing, starts no host services, and never refreshes package databases.
Creates only its own temporary runtime and a local evidence report.
"""

from __future__ import annotations

import argparse
import datetime as dt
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
API_VERSION = 2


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
    for tool in ("cargo", "rustc", "pacman"):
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
    result = subprocess.run([str(binary), *args], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20, check=False)
    require(result.returncode == 0, "The real diagnostic client failed a read-only request.")
    require(len(result.stdout) <= MAX_RESPONSE, "The diagnostic client returned excessive output.")
    response = json.loads(result.stdout)
    require(response.get("version") == API_VERSION and response.get("outcome", {}).get("status") == "ok", "The diagnostic client returned a failed or invalid response.")
    return response["outcome"]["data"]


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
                inventory = cli(client, env, "installed", "system")["results"]
                require(bool(inventory["packages"]) and inventory["total"] >= len(inventory["packages"]) and not inventory["failures"], "Native installed inventory was empty or failed.")
                require(all(item["scope"] == "system" and item["origin"] is None and "/" not in item["id"] for item in inventory["packages"]), "Installed pacman identities invented repository information.")
                if inventory["next_offset"] is not None:
                    page = cli(client, env, "installed", "system", str(inventory["next_offset"]))["results"]
                    require(bool(page["packages"]) and not ({item["id"] for item in page["packages"]} & {item["id"] for item in inventory["packages"]}), "Installed inventory paging overlapped or lost the next page.")
                report["observations"]["installed_inventory"] = {"status": "passed", "count": inventory["total"], "first_page": len(inventory["packages"])}
                if Path("/usr/bin/flatpak").is_file():
                    flatpak_inventory = cli(client, env, "installed", "flatpak")["results"]
                    expected_scope = scope
                    require(all(item["scope"] == expected_scope for item in flatpak_inventory["packages"]), "Flatpak inventory crossed installation scopes.")
                    report["observations"]["flatpak_installed_inventory"] = {"scope": expected_scope, "count": flatpak_inventory["total"]}
                report["observations"].update({"native_client_daemon": "passed", "system_package": package["id"], "socket_mode": "0600", "directory_mode": "0700"})
                if remote:
                    matches = cli(client, env, "search", "flatpak", "org")["results"]["candidates"]
                    require(bool(matches), "The existing Flatpak catalog contained no matching application.")
                    item = cli(client, env, "metadata", "flatpak", matches[0]["id"])["package"]
                    require(item["origin"] == remote, "Flatpak returned an unexpected origin.")
                    require(item["scope"] == scope, "Flatpak returned an unexpected installation scope.")
                    cli(client, env, "installed", "flatpak")
                    report["observations"]["flatpak_package"] = item["id"]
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
        integration_env = os.environ.copy()
        integration_env["WAFFLE_ARCH_INTEGRATION"] = "1"
        run_check(report, "native pacman", ["cargo", "test", "-p", "waffle-package-engine", "--locked", "--test", "arch_read_only", "pacman_search_then_exact_metadata", "--", "--ignored", "--exact"], env=integration_env)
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
