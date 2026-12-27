#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Read-only packaged Flatpak checks against two disposable signed installations."""
from __future__ import annotations

import json
from pathlib import Path
import re
import socket
import time
from concurrent.futures import ThreadPoolExecutor

import flatpak_vm as worker
import flatpak_vm_fixture as fixture
import flatpak_vm_http as transport
import validate_arch as native
import validate_system as vm


def verify_update(data: dict, before: str, latest: str, scope: str = "user") -> None:
    native.require(data.get("type") == "flatpak_updates", "Missing Flatpak update response.")
    results = data["results"]
    native.require(results.get("remote") == worker.REMOTE and results.get("scope") == scope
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


def verify_info(data: dict, before: str, latest: str, scope: str = "user") -> None:
    expected = {"id": worker.APP[4:], "scope": scope, "remote": worker.REMOTE,
                "installed_commit": before, "available_commit": latest}
    native.require(data == {"type": "flatpak_update_info", "info": expected},
                   "App details differ from the independent full commit queries.")


def require_markers() -> None:
    vm.require_guest()
    args = set(Path("/proc/cmdline").read_text().split())
    native.require({"waffle.flatpak-test=1", "waffle.flatpak-reads=1"} <= args,
                   "Missing packaged Flatpak read markers.")


def configure(scope: str) -> None:
    native.require(scope in ("system", "user"), "Invalid guest read scope.")
    # Use fixed, root-owned paths in this disposable guest. Leave HOME and
    # the regular user manager's runtime directory and socket in place.
    directory = Path("/run/systemd/user/waffled.service.d")
    directory.mkdir(mode=0o755, parents=True, exist_ok=True)
    native.require(directory.resolve(strict=True) == directory and directory.stat().st_uid == 0,
                   "Unsafe validation drop-in directory.")
    config = Path(f"/run/waffle-read-{scope}.toml")
    with config.open("x", encoding="ascii") as stream:
        stream.write(f'flatpak_remote = "{worker.REMOTE}"\nflatpak_scope = "{scope}"\n'
                     'backend_timeout_ms = 15000\nrequest_timeout_ms = 40000\n')
    with (directory / f"zz-waffle-{scope}.conf").open("x", encoding="ascii") as stream:
        stream.write(f"[Service]\nExecStart=\nExecStart=/usr/bin/waffled --config {config}\n")
        for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
            stream.write(f"Environment={key}={worker.ENV[key]}\n")
    vm.unit("daemon-reload")
    vm.unit("restart", "waffled.service")
    vm.wait_service()
    native.require(vm.user_cli("health")["mutations_enabled"] is False,
                   "Read service exposed mutations.")


def flatpak(scope: str, *args: str) -> str:
    """Query through the guest account with the same environment as the packaged reader."""
    native.require(scope in ("user", "system"), "Invalid native Flatpak scope.")
    env = [f"{key}={value}" for key, value in worker.ENV.items()]
    result = vm.user_command("/usr/bin/env", "-i", *env, "/usr/bin/flatpak", f"--{scope}", *args)
    native.require(not result.stderr, "Unexpected Flatpak diagnostics.")
    return result.stdout.strip()


def seed_system() -> None:
    """Create the other installation only in a fresh, explicitly selected QEMU guest."""
    require_markers()
    native.require({name for _, name in socket.if_nameindex()} == {"lo"}
                   and not Path("/var/run/docker.sock").exists(), "System fixture requires isolated networking.")
    native.require(not flatpak("system", "remotes", "--columns=name")
                   and not flatpak("system", "list", "--columns=ref:full"),
                   "Refuse to seed an existing system installation.")
    root = transport.SYSTEM_ROOT
    native.require(root.parent.resolve(strict=True) == root.parent and root.parent.stat().st_uid == 0
                   and not root.parent.stat().st_mode & 0o022, "Unsafe system fixture directory.")
    root.mkdir(mode=0o700)
    try:
        fixture.export_signed("one", root)
        public = root / "fixture.asc"
        with transport.serve(system_fixture=True):
            fixture.run("/usr/bin/flatpak", "--system", "remote-add", f"--gpg-import={public}",
                        worker.REMOTE, transport.SYSTEM_URL)
            config = Path("/var/lib/flatpak/repo/config").read_text(encoding="utf-8")
            native.require("gpg-verify=true" in config and "gpg-verify-summary=true" in config,
                           "The signed system repository must require both verifications.")
            fixture.run("/usr/bin/flatpak", "--system", "install", "--noninteractive",
                        "--no-related", "--", worker.REMOTE, worker.APP)
        fixture.export_signed("two", root)
        # Warm the catalog under the identity that will perform the reads.
        with transport.serve(system_fixture=True):
            pending = flatpak("system", "remote-ls", "--app", "--updates", "--columns=ref:full",
                              "--", worker.REMOTE)
            native.require(pending == worker.APP, "Expected one pending system app update.")
    except worker.Refusal as error:
        raise native.ValidationError("Signed system fixture failed: " + str(error)) from error


def native_commits(scope: str) -> tuple[str, str]:
    values = []
    for args in (("info", "--show-commit"),
                 ("remote-info", "--cached", "--show-commit", worker.REMOTE)):
        value = flatpak(scope, *args, worker.APP)
        native.require(re.fullmatch("[0-9a-f]{64}", value),
                       "Invalid native Flatpak commit.")
        values.append(value)
    native.require(values[0] != values[1], "Expected one pending update.")
    return values[0], values[1]


def check_system_scope() -> None:
    inventory = vm.user_cli("installed", "flatpak")["results"]
    native.require(inventory["total"] == 0 and not inventory["failures"] and not inventory["packages"],
                   "System scope saw another installation.")
    for args in (("updates", "flatpak"), ("update-info", "flatpak", worker.APP[4:])):
        result = vm.user_command("/usr/bin/waffle-client", *args, ok=False)
        response = json.loads(result.stdout)
        native.require(result.returncode != 0 and response["outcome"]["status"] == "error"
                       and response["outcome"]["error"]["code"] == "backend_failure",
                       "Missing system remote was hidden or another scope was used.")


def check_installed_scope(scope: str, before: str, latest: str) -> None:
    inventory = vm.user_cli("installed", "flatpak")["results"]
    native.require(inventory["total"] == len(inventory["packages"]) == 1 and not inventory["failures"],
                   "Expected exactly one installed application per scope.")
    item = inventory["packages"][0]
    native.require(item.get("id") == worker.APP[4:] and item.get("scope") == scope
                   and item.get("origin") == worker.REMOTE and item.get("source") == "flatpak",
                   "Inventory returned the wrong ref, remote or scope.")
    verify_info(vm.user_cli("update-info", "flatpak", worker.APP[4:]), before, latest, scope)
    pid = int(vm.unit("show", "waffled.service", "-p", "MainPID", "--value").stdout)
    native.require(pid > 1, "Missing packaged read service.")
    parent = vm.delegated_unit(Path(f"/proc/{pid}/cgroup").read_text())
    observed = False
    with ThreadPoolExecutor(max_workers=1) as pool:
        for _ in range(3):
            request = pool.submit(vm.user_cli, "updates", "flatpak")
            while not request.done() and not observed:
                observed = vm.active_reader(parent, pid, "/usr/bin/flatpak")
                if not observed:
                    time.sleep(0.025)
            verify_update(request.result(), before, latest, scope)
            native.require(not list(parent.glob("waffle-backend-*")),
                           "App update left a delegated backend.")
            if observed:
                break
    native.require(observed and int(vm.unit("show", "waffled.service", "-p", "MainPID", "--value").stdout) == pid,
                   "No delegated Flatpak reader was seen under the same daemon.")


def run() -> dict:
    require_markers()
    print("Creating signed user app and update with the independent Flatpak CLI", flush=True)
    for action in ("one", "seed-read-update"):
        vm.user_command("/usr/bin/python", "-I", "/opt/waffle-tests/flatpak_vm_fixture.py", action)
    user = native_commits("user")
    print("Checking installed system scope without a configured system remote", flush=True)
    configure("system")
    check_system_scope()
    print("Seeding a separate signed system remote with the same name and app", flush=True)
    seed_system()
    system = native_commits("system")
    native.require(len(set(user + system)) == 4, "Scope fixtures must have distinct installed and available commits.")
    print("Inspecting the signed system update with the packaged service", flush=True)
    check_installed_scope("system", *system)
    print("Inspecting the signed user update with the packaged service", flush=True)
    configure("user")
    check_installed_scope("user", *user)
    native.require(native_commits("user") == user and native_commits("system") == system,
                   "Read-only queries changed commit identities.")
    return {"configured_remote": worker.REMOTE, "installed_user_apps": 1, "installed_system_apps": 1,
            "distinct_signed_catalogs": True, "distinct_commits": 4,
            "system_remote_missing": "refused", "matched_full_commits": True, "server_stopped": True,
            "exact_comparison": True, "cross_scope_lookup": "refused",
            "delegated_flatpak_seen": True, "children_removed": True, "commits_unchanged": True,
            "mutations_enabled": False}
