#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Prepare a signed synthetic Flatpak fixture in an explicitly disposable container.

The default mode preserves the original signed file-remote fixture. The
opt-in --http-cache mode also serves that repository over IPv4 loopback, warms
Flatpak as UID 10001, stops the server, then probes the cached command offline.
Neither mode downloads applications, runtimes, or public remote metadata.
Generated private signing material is disposable test data; do not distribute
the private key directory with evidence.
"""
from __future__ import annotations

import argparse
import configparser
import hashlib
import json
import os
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import pwd
import socket
import stat
import subprocess
import threading
import time
from urllib.parse import unquote, urlsplit

import validate_arch as native
from validate_system import ROOT, command, require_container

LOCAL_REMOTE = "waffle-test-local"
HTTP_REMOTE = "waffle-test-http"
APP_ID = "org.example.WaffleTest"
COLUMNS = "application:full,name:full,description:full,version:full,arch:full,branch:full"
MAX_CAPTURE = 4096
MAX_HTTP_PATHS = 16


def ensure_staging(*, http_cache: bool) -> Path:
    """Create a private fixture directory and reject unsafe existing paths."""
    local = ROOT / ".local"
    if local.is_symlink():
        raise RuntimeError("Unsafe fixture staging parent: .local must not be a symlink.")
    if not local.exists():
        local.mkdir(mode=0o755)
    local_info = local.lstat()
    if not stat.S_ISDIR(local_info.st_mode) or local_info.st_uid != 0 or local_info.st_mode & 0o022:
        raise RuntimeError("Unsafe fixture staging parent: .local must be a root-owned, non-writable directory.")

    # Keep the opt-in HTTP evidence separate from the preserved file-mode path.
    work = local / ("flatpak-http-fixture" if http_cache else "flatpak-fixture")
    if work.is_symlink():
        raise RuntimeError("Unsafe fixture staging directory: symlinks are forbidden.")
    if work.exists():
        work_info = work.lstat()
        if not stat.S_ISDIR(work_info.st_mode) or work_info.st_uid != 0 or work_info.st_mode & 0o022:
            raise RuntimeError("Unsafe fixture staging directory: expected a root-owned, non-writable-by-others directory.")
        if any(work.iterdir()):
            raise RuntimeError("Fixture staging directory is not empty; use a fresh disposable checkout.")
    else:
        work.mkdir(mode=0o755)
    work.chmod(0o755)
    info = work.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != 0 or stat.S_IMODE(info.st_mode) != 0o755:
        raise RuntimeError("Fixture staging directory permissions differ from the readable mode 0755 contract.")
    return work


def _require_loopback_only() -> None:
    interfaces = {name for _index, name in socket.if_nameindex()}
    if interfaces != {"lo"}:
        raise RuntimeError("--http-cache requires a network-isolated container with only `lo` present (for example, Docker --network none).")


def _verify_readable_repo(repo: Path) -> None:
    """Prove an ordinary user can traverse the file remote without exposing keys."""
    root_info = repo.lstat()
    if not stat.S_ISDIR(root_info.st_mode) or root_info.st_uid != 0 or root_info.st_mode & 0o022 or root_info.st_mode & 0o005 != 0o005:
        raise RuntimeError("The signed file repository root is not safely readable by an ordinary user.")
    for name in ("summary", "summary.sig"):
        path = repo / name
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o022 or not info.st_mode & 0o004:
            raise RuntimeError(f"The signed file repository {name} is not safely readable by an ordinary user.")


def build_fixture(work: Path, *, register_file_remote: bool) -> tuple[Path, Path, dict]:
    keys = work / "gnupg"
    keys.mkdir(mode=0o700)
    if stat.S_IMODE(keys.lstat().st_mode) != 0o700 or keys.lstat().st_uid != 0:
        raise RuntimeError("Fixture signing-key directory must be root-owned mode 0700.")
    command(["gpg", "--homedir", str(keys), "--batch", "--passphrase", "", "--quick-generate-key", "Waffle disposable fixture <fixture@example.invalid>", "ed25519", "sign", "1d"])
    listing = command(["gpg", "--homedir", str(keys), "--with-colons", "--list-keys"], capture_output=True, text=True).stdout
    fingerprint = next(line.split(":")[9] for line in listing.splitlines() if line.startswith("fpr:"))
    public = work / "fixture.gpg"
    with public.open("xb") as output:
        command(["gpg", "--homedir", str(keys), "--export", fingerprint], stdout=output)

    app = work / "app"
    for path in ("files/bin", "files/share/metainfo", "files/share/applications", "export"):
        (app / path).mkdir(parents=True, exist_ok=True)
    (app / "metadata").write_text("[Application]\nname=org.example.WaffleTest\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Sdk/x86_64/1\ncommand=waffle-test\n", encoding="utf-8")
    (app / "files/bin/waffle-test").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    (app / "files/bin/waffle-test").chmod(0o755)
    (app / "files/share/metainfo/org.example.WaffleTest.metainfo.xml").write_text('''<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application"><id>org.example.WaffleTest</id>
<name>Waffle Fixture</name><summary>Read-only native adapter test</summary>
<metadata_license>CC0-1.0</metadata_license><project_license>Apache-2.0</project_license>
<description><p>A synthetic catalog entry for a disposable test.</p></description>
<launchable type="desktop-id">org.example.WaffleTest.desktop</launchable>
<releases><release version="1.0" date="2026-10-25"/></releases></component>
''', encoding="utf-8")
    (app / "files/share/applications/org.example.WaffleTest.desktop").write_text("[Desktop Entry]\nType=Application\nName=Waffle Fixture\nExec=waffle-test\n", encoding="utf-8")

    repo = work / "repo"
    command(["flatpak", "build-export", "--arch=x86_64", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo), str(app), "stable"])
    command(["flatpak", "build-update-repo", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo)])
    _verify_readable_repo(repo)
    report = {
        "flatpak": command(["flatpak", "--version"], capture_output=True, text=True).stdout.strip(),
        "remote": LOCAL_REMOTE if register_file_remote else HTTP_REMOTE,
        "kind": "signed synthetic catalog, real Flatpak CLI",
        "gpg_verification": "enabled (no verification bypass flags)",
        "public_key_fingerprint": fingerprint,
        "application_installation": "not attempted; only the repository and catalog were prepared/read",
    }
    if register_file_remote:
        command(["flatpak", "--system", "remote-add", f"--gpg-import={public}", LOCAL_REMOTE, repo.as_uri()])
        catalog = command(["flatpak", "--system", "remote-ls", "--app", f"--columns={COLUMNS}", "--", LOCAL_REMOTE], capture_output=True, text=True)
        (work / "catalog.tsv").write_text(catalog.stdout, encoding="utf-8")
        report["catalog_sha256"] = hashlib.sha256(catalog.stdout.encode()).hexdigest()
        report["catalog"] = catalog.stdout[:MAX_CAPTURE]
        report["remote_config_sha256"] = hashlib.sha256(Path("/var/lib/flatpak/repo/config").read_bytes()).hexdigest()
        report["limitation"] = "The file remote does not establish HTTP --cached integration success."
    return repo, public, report


class _RecordingHandler(SimpleHTTPRequestHandler):
    def __init__(self, *args, directory: str, state: dict, state_lock: threading.Lock, **kwargs):
        self._state = state
        self._state_lock = state_lock
        super().__init__(*args, directory=directory, **kwargs)

    def do_GET(self):
        with self._state_lock:
            self._state["count"] += 1
            if len(self._state["paths"]) < MAX_HTTP_PATHS:
                self._state["paths"].append(self.path[:256])
        super().do_GET()

    def log_message(self, _format: str, *args) -> None:
        # The bounded request list in the fixture report is the only HTTP log.
        return


class _LoopbackHTTPServer(ThreadingHTTPServer):
    address_family = socket.AF_INET
    daemon_threads = True
    allow_reuse_address = False


def _user_environment() -> tuple[pwd.struct_passwd, dict[str, str]]:
    user = pwd.getpwnam("waffle")
    if user.pw_uid != 10001 or Path(user.pw_dir) != Path("/home/waffle"):
        raise RuntimeError("HTTP fixture requires the disposable `waffle` account at UID 10001 with HOME=/home/waffle.")
    home = Path(user.pw_dir)
    home_info = home.lstat()
    if not stat.S_ISDIR(home_info.st_mode) or home_info.st_uid != 10001 or home_info.st_mode & 0o022:
        raise RuntimeError("UID 10001's home must be a user-owned, non-writable-by-others directory.")
    env = os.environ.copy()
    env.update({
        "HOME": str(home),
        "XDG_DATA_HOME": str(home / ".local/share"),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_RUNTIME_DIR": "/run/user/10001",
        "LANG": "C",
        "LC_ALL": "C",
    })
    # Keep XDG_CACHE_HOME unset, matching NativeRunner's HOME-based cache.
    env.pop("XDG_CACHE_HOME", None)
    return user, env


def _run_as_fixture_user(env: dict[str, str], args: list[str], timeout: int = 30) -> subprocess.CompletedProcess:
    forwarded = [f"{key}={env[key]}" for key in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "LANG", "LC_ALL")]
    return command(["runuser", "-u", "waffle", "--", "env", "-u", "XDG_CACHE_HOME", *forwarded, "flatpak", *args], timeout=timeout, ok=False, capture_output=True, text=True)


def _cache_ownership_observation(home: Path) -> dict:
    result = {}
    for relative in (".cache", ".cache/flatpak"):
        path = home / relative
        if not path.exists() and not path.is_symlink():
            result[relative] = "not created by this Flatpak build/command"
            continue
        info = path.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != 10001 or info.st_mode & 0o022:
            raise RuntimeError(f"UID 10001 cache path {relative} is not a private user-owned directory.")
        result[relative] = {"uid": info.st_uid, "mode": oct(stat.S_IMODE(info.st_mode))}
    return result


def _verify_http_remote(http_url: str) -> tuple[bool, bool | None]:
    config_path = Path("/var/lib/flatpak/repo/config")
    config = configparser.RawConfigParser(interpolation=None)
    if not config.read(config_path):
        raise RuntimeError("Could not inspect the system Flatpak remote configuration.")
    http_section = f'remote "{HTTP_REMOTE}"'
    if not config.has_section(http_section):
        raise RuntimeError("The named HTTP fixture remote is missing from the system installation.")
    configured_url = config.get(http_section, "url", fallback="")
    http_gpg_verify = config.getboolean(http_section, "gpg-verify", fallback=False)
    summary_verify = config.getboolean(http_section, "gpg-verify-summary") if config.has_option(http_section, "gpg-verify-summary") else None
    http = urlsplit(configured_url)
    if configured_url != http_url or http.scheme != "http" or http.hostname != "127.0.0.1":
        raise RuntimeError("The HTTP fixture remote must use only the IPv4 loopback server.")
    if not http_gpg_verify or summary_verify is False:
        raise RuntimeError("The HTTP fixture remote must verify signed repository objects and any configured summary signature.")
    return http_gpg_verify, summary_verify


def run_http_cache_fixture(repo: Path, public: Path, report: dict) -> None:
    user, env = _user_environment()
    home = Path(user.pw_dir)
    request_state = {"count": 0, "paths": []}
    request_lock = threading.Lock()
    handler = partial(_RecordingHandler, directory=str(repo), state=request_state, state_lock=request_lock)
    server = _LoopbackHTTPServer(("127.0.0.1", 0), handler)
    host, port = server.server_address[:2]
    if host != "127.0.0.1" or not 0 < port < 65536:
        server.server_close()
        raise RuntimeError("Fixture HTTP server did not bind an IPv4 loopback ephemeral port.")
    http_url = f"http://127.0.0.1:{port}"
    thread = threading.Thread(target=server.serve_forever, name="flatpak-loopback-fixture", daemon=True)
    thread.start()
    http_report = {
        "remote": HTTP_REMOTE,
        "url": http_url,
        "uid": user.pw_uid,
        "home": str(home),
        "cache_environment": "HOME-based defaults; XDG_CACHE_HOME unset to match NativeRunner",
        "summary_ttl": "warm-up and cached read are back-to-back; no TTL override is written",
        "application_installation": "not attempted; the fixture only adds a remote and lists its catalog",
    }
    report["http_cached_integration"] = http_report
    try:
        command(["flatpak", "--system", "remote-add", f"--gpg-import={public}", HTTP_REMOTE, http_url])
        gpg_verify, summary_verify = _verify_http_remote(http_url)
        http_report["signature_verification"] = {
            "gpg_verify": gpg_verify,
            "gpg_verify_summary": summary_verify if summary_verify is not None else "not configured",
            "bypass_flags_used": False,
        }
        report["remote_config_sha256"] = hashlib.sha256(Path("/var/lib/flatpak/repo/config").read_bytes()).hexdigest()
        common = ["--system", "remote-ls", "--app", f"--columns={COLUMNS}", "--", HTTP_REMOTE]
        before_warmup = request_state["count"]
        warmup_started = time.monotonic()
        warmup = _run_as_fixture_user(env, common, timeout=60)
        warmup_elapsed = time.monotonic() - warmup_started
        http_report["warmup"] = {
            "command": ["flatpak", *common],
            "returncode": warmup.returncode,
            "stdout_sha256": hashlib.sha256(warmup.stdout.encode()).hexdigest(),
            "stdout_excerpt": warmup.stdout[:MAX_CAPTURE],
            "stderr_excerpt": warmup.stderr[:MAX_CAPTURE],
            "elapsed_seconds": round(warmup_elapsed, 3),
        }
        if warmup.returncode != 0 or APP_ID not in warmup.stdout:
            raise RuntimeError("Signed HTTP warm-up failed or omitted the synthetic application; inspect fixture.json.")
        after_warmup = request_state["count"]
        if after_warmup <= before_warmup:
            raise RuntimeError("Signed HTTP warm-up made no request to the loopback server.")
        http_report["http_requests_during_warmup"] = after_warmup - before_warmup
        http_report["user_cache_ownership"] = _cache_ownership_observation(home)
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
    if thread.is_alive():
        raise RuntimeError("Loopback HTTP fixture server did not stop cleanly.")
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.settimeout(0.5)
        closed = probe.connect_ex(("127.0.0.1", port)) != 0
    http_report["server_stopped_before_cached_command"] = closed
    if not closed:
        raise RuntimeError("Loopback fixture port still accepts connections after server shutdown.")

    cached_args = ["--system", "remote-ls", "--cached", "--app", f"--columns={COLUMNS}", "--", HTTP_REMOTE]
    cached_started = time.monotonic()
    cached = _run_as_fixture_user(env, cached_args, timeout=15)
    http_report["cached_command"] = {
        "command": ["flatpak", *cached_args],
        "returncode": cached.returncode,
        "stdout_sha256": hashlib.sha256(cached.stdout.encode()).hexdigest(),
        "stdout_excerpt": cached.stdout[:MAX_CAPTURE],
        "stderr_excerpt": cached.stderr[:MAX_CAPTURE],
        "elapsed_seconds": round(time.monotonic() - cached_started, 3),
        "server_was_stopped": closed,
    }
    with request_lock:
        http_report["http_requests_total"] = request_state["count"]
        http_report["http_request_paths_sample"] = list(request_state["paths"])
    if cached.returncode != 0 or APP_ID not in cached.stdout:
        raise RuntimeError("Offline Flatpak --cached command failed or omitted the synthetic application; inspect fixture.json.")
    http_report["status"] = "passed"
    report["limitation"] = "Signed synthetic HTTP catalog passed warm-up and offline Flatpak --cached listing; no app/runtime was installed."


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--http-cache", action="store_true", help="Opt in to the loopback-only signed HTTP and offline --cached fixture.")
    args = parser.parse_args()
    work = None
    report = {"status": "failed", "mode": "http-cache" if args.http_cache else "local-file"}
    try:
        require_container()
        if args.http_cache:
            _require_loopback_only()
        work = ensure_staging(http_cache=args.http_cache)
        repo, public, report = build_fixture(work, register_file_remote=not args.http_cache)
        report["status"] = "passed"
        report["mode"] = "http-cache" if args.http_cache else "local-file"
        if args.http_cache:
            run_http_cache_fixture(repo, public, report)
        (work / "fixture.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(report, indent=2))
        return 0
    except (native.ValidationError, RuntimeError, OSError, ValueError, StopIteration, subprocess.SubprocessError) as error:
        report["status"] = "failed"
        report["error"] = str(error)[:1024]
        if work is not None and work.is_dir() and not work.is_symlink():
            (work / "fixture.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(report, indent=2))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
