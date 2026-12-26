#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Opt-in signed HTTP-cache integration, confined to a disposable Linux container.

Uses a private per-user installation and ephemeral signing key. Loopback HTTP is
only for this synthetic fixture. No host ports, public remotes, application
installs, host packages or production signing keys are involved.
"""
from __future__ import annotations

import datetime as dt
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from threading import Thread

import validate_arch as native


def preflight() -> None:
    native.require(sys.platform == "linux", "Flatpak fixture requires Linux.")
    native.require(os.geteuid() != 0, "Run the fixture as an ordinary container user.")
    native.require(Path("/.dockerenv").is_file() and os.environ.get("WAFFLE_DISPOSABLE_FLATPAK_TESTS") == "1", "Explicit disposable-container fixture marker is required.")
    native.require(not Path("/var/run/docker.sock").exists(), "A mounted Docker socket is forbidden.")
    native.preflight(None, "user")
    for tool in ("gpg", "flatpak"):
        native.require(shutil.which(tool) is not None, "Fixture prerequisites must already be installed in the container.")


def command(arguments: list[str], *, check: bool = True) -> subprocess.CompletedProcess:
    result = subprocess.run(arguments, check=False, capture_output=True, text=True, timeout=60)
    native.require(not check or result.returncode == 0, f"Fixture command failed: {Path(arguments[0]).name}.")
    return result


def repository(work: Path) -> Path:
    keys = work / "gnupg"
    keys.mkdir(mode=0o700)
    command(["gpg", "--homedir", str(keys), "--batch", "--passphrase", "", "--quick-generate-key", "Waffle disposable fixture <fixture@example.invalid>", "ed25519", "sign", "1d"])
    listing = command(["gpg", "--homedir", str(keys), "--with-colons", "--list-keys"]).stdout
    fingerprint = next(line.split(":")[9] for line in listing.splitlines() if line.startswith("fpr:"))
    public = work / "fixture.asc"
    public.write_text(command(["gpg", "--homedir", str(keys), "--armor", "--export", fingerprint]).stdout)
    app = work / "app"
    for name in ("files/bin", "export"):
        (app / name).mkdir(parents=True)
    (app / "metadata").write_text("[Application]\nname=org.example.WaffleTest\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Sdk/x86_64/1\ncommand=waffle-test\n")
    (app / "files/bin/waffle-test").write_text("#!/bin/sh\nexit 0\n")
    (app / "files/bin/waffle-test").chmod(0o755)
    repo = work / "repo"
    command(["flatpak", "build-export", "--arch=x86_64", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo), str(app), "stable"])
    command(["flatpak", "build-update-repo", f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}", str(repo)])
    return public


class FixtureHandler(SimpleHTTPRequestHandler):
    requests = 0

    def do_GET(self) -> None:
        type(self).requests += 1
        super().do_GET()

    def log_message(self, *_args) -> None:
        # Do not put ephemeral URLs/paths into durable evidence or regular logs.
        pass


def validate(work: Path, report: dict) -> None:
    # Keep the pre-existing tool cache while isolating Flatpak's HOME/XDG state.
    os.environ.setdefault("CARGO_HOME", str(Path.home() / ".cargo"))
    for name, relative in (("HOME", "home"), ("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_RUNTIME_DIR", "runtime")):
        path = work / relative
        path.mkdir(mode=0o700)
        os.environ[name] = str(path)
    public = repository(work)
    server = ThreadingHTTPServer(("127.0.0.1", 0), partial(FixtureHandler, directory=str(work / "repo")))
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    columns = "--columns=application:full,name:full,description:full,version:full,arch:full,branch:full"
    remote = "waffle-fixture"
    try:
        command(["flatpak", "--user", "remote-add", f"--gpg-import={public}", remote, f"http://127.0.0.1:{server.server_port}"])
        before_cold = FixtureHandler.requests
        cold = command(["flatpak", "--user", "remote-ls", "--cached", "--app", columns, "--", remote], check=False)
        report["observations"]["cold_cached_exit_code"] = cold.returncode
        report["observations"]["cold_http_requests"] = FixtureHandler.requests - before_cold
        warm = command(["flatpak", "--user", "remote-ls", "--app", columns, "--", remote])
        native.require("org.example.WaffleTest" in warm.stdout, "Signed fixture catalog did not contain the synthetic application.")
        report["observations"]["warm_catalog_sha256"] = hashlib.sha256(warm.stdout.encode()).hexdigest()
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
    native.require(not thread.is_alive(), "Fixture HTTP server did not stop.")
    offline = command(["flatpak", "--user", "remote-ls", "--cached", "--app", columns, "--", remote])
    native.require("org.example.WaffleTest" in offline.stdout, "Cached catalog failed after the fixture server stopped.")
    report["observations"].update({"gpg_verification": "enabled", "scope": "user", "server_stopped_cached_read": "passed"})
    env = os.environ.copy()
    env.update({"WAFFLE_ARCH_INTEGRATION": "1", "WAFFLE_TEST_FLATPAK_REMOTE": remote, "WAFFLE_TEST_FLATPAK_SCOPE": "user"})
    native.run_check(report, "cached Flatpak adapter and metadata", ["cargo", "test", "--offline", "--locked", "-p", "waffle-package-engine", "--test", "arch_read_only", "flatpak_cached_catalog_then_metadata", "--", "--ignored", "--exact"], env=env)
    native.run_check(report, "current client and daemon build", ["cargo", "build", "--workspace", "--offline", "--locked"], env=env)
    native.smoke(report, remote, "user")
    report["observations"]["cached_client_daemon"] = "passed"


def main() -> int:
    report_path = None
    report = {"schema_version": 1, "status": "failed", "checks": [], "observations": {}, "limitations": ["Synthetic signed loopback HTTP catalog, not Flathub/public upstream compatibility.", "No application/runtime install, system Flatpak catalog, systemd session, boot or recovery validation.", "Successful offline use of this populated cache is not a general --cached offline guarantee.", "The initial cached read occurs after remote-add, which may already populate the cache."]}
    try:
        preflight()
        stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
        work = native.ROOT / ".local" / f"flatpak-cache-{stamp}"
        work.mkdir(parents=True, mode=0o700)
        report_path = work / "validation.json"
        report["versions"] = {name: native.version(name) for name in ("flatpak", "cargo")}
        validate(work, report)
        report["status"] = "passed"
        return 0
    except (native.ValidationError, OSError, subprocess.SubprocessError, ValueError, StopIteration) as error:
        summary = str(error) if isinstance(error, native.ValidationError) else f"Fixture validation stopped with {type(error).__name__}."
        report["error"] = summary
        print(summary, file=sys.stderr)
        return 1
    finally:
        if report_path is not None:
            report["finished_utc"] = dt.datetime.now(dt.timezone.utc).isoformat()
            report_path.write_text(json.dumps(report, indent=2) + "\n")
            print(f"Evidence: {report_path.relative_to(native.ROOT)}", flush=True)


if __name__ == "__main__":
    raise SystemExit(main())
