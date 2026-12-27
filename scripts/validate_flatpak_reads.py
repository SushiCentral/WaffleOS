#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Read-only packaged Flatpak checks against one disposable signed user remote."""
from __future__ import annotations

import json
from pathlib import Path
import re
import time
from concurrent.futures import ThreadPoolExecutor

import flatpak_vm as worker
import validate_arch as native
import validate_system as vm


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


def native_commits() -> tuple[str, str]:
    values = []
    for args in (("info", "--show-commit"),
                 ("remote-info", "--cached", "--show-commit", worker.REMOTE)):
        env = [f"{key}={value}" for key, value in worker.ENV.items()]
        result = vm.user_command("/usr/bin/env", "-i", *env, "/usr/bin/flatpak", "--user",
                                 *args, worker.APP)
        value = result.stdout.strip()
        native.require(re.fullmatch("[0-9a-f]{64}", value) and not result.stderr,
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


def check_user_scope(before: str, latest: str) -> None:
    inventory = vm.user_cli("installed", "flatpak")["results"]
    native.require(inventory["total"] == len(inventory["packages"]) == 1 and not inventory["failures"],
                   "Expected exactly one installed user application.")
    item = inventory["packages"][0]
    native.require(item.get("id") == worker.APP[4:] and item.get("scope") == "user"
                   and item.get("origin") == worker.REMOTE and item.get("source") == "flatpak",
                   "User inventory returned the wrong ref, remote or scope.")
    verify_info(vm.user_cli("update-info", "flatpak", worker.APP[4:]), before, latest)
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
            verify_update(request.result(), before, latest)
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
    before, latest = native_commits()
    print("Checking installed system scope without a configured system remote", flush=True)
    configure("system")
    check_system_scope()
    print("Inspecting the signed user update with the packaged service", flush=True)
    configure("user")
    check_user_scope(before, latest)
    native.require(native_commits() == (before, latest), "Read-only queries changed commit identities.")
    return {"configured_remote": worker.REMOTE, "installed_user_apps": 1, "installed_system_apps": 0,
            "system_remote_missing": "refused", "matched_full_commits": True, "server_stopped": True,
            "exact_comparison": True, "cross_scope_lookup": "refused",
            "delegated_flatpak_seen": True, "children_removed": True, "commits_unchanged": True,
            "mutations_enabled": False}
