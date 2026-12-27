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


def verify_update(data: dict, before: str, latest: str, scope: str = "user", *, runtime: bool = False) -> None:
    tag = "flatpak_runtime_updates" if runtime else "flatpak_updates"
    native.require(data.get("type") == tag, "Missing or incorrect Flatpak update response.")
    results = data["results"]
    native.require(results.get("remote") == worker.REMOTE and results.get("scope") == scope
                   and results.get("truncated") is False and len(results.get("packages", [])) == 1,
                   "Flatpak update response has the wrong source or count.")
    item = results["packages"][0]
    expected_id = worker.RUNTIME[8:] if runtime else worker.APP[4:]
    native.require(item.get("id") == expected_id, "Wrong update identity.")
    for key, full in (("installed_commit_prefix", before), ("available_commit_prefix", latest)):
        prefix = item.get(key)
        native.require(isinstance(prefix, str) and 12 <= len(prefix) <= 64 and full.startswith(prefix),
                       "Unexpected Flatpak update commit prefix.")
    native.require(item["installed_commit_prefix"] != item["available_commit_prefix"],
                   "Indistinguishable Flatpak update commits.")


def verify_info(data: dict, before: str, latest: str, scope: str = "user", *, runtime: bool = False) -> None:
    tag = "flatpak_runtime_update_info" if runtime else "flatpak_update_info"
    expected_id = worker.RUNTIME[8:] if runtime else worker.APP[4:]
    expected = {"id": expected_id, "scope": scope, "remote": worker.REMOTE,
                "installed_commit": before, "available_commit": latest}
    native.require(data == {"type": tag, "info": expected},
                   "Details differ from the independent full commit queries.")


def verify_runtime_apps(data: dict, scope: str, *, installed: bool) -> None:
    expected = {"id": worker.RUNTIME[8:], "scope": scope, "truncated": False,
                "apps": [worker.APP[4:]] if installed else []}
    native.require(data == {"type": "flatpak_runtime_apps", "results": expected},
                   "Runtime declarations differed from the selected app installation.")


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
        fixture.export_shared_ref(root, system=True)
        public = root / "fixture.asc"
        with transport.serve(system_fixture=True):
            fixture.run("/usr/bin/flatpak", "--system", "remote-add", f"--gpg-import={public}",
                        worker.REMOTE, transport.SYSTEM_URL)
            config = Path("/var/lib/flatpak/repo/config").read_text(encoding="utf-8")
            native.require("gpg-verify=true" in config and "gpg-verify-summary=true" in config,
                           "The signed system repository must require both verifications.")
            fixture.run("/usr/bin/flatpak", "--system", "install", "--noninteractive",
                        "--no-related", "--", worker.REMOTE, worker.APP, fixture.SHARED_RUNTIME)
        fixture.export_signed("read-update", root)
        # Warm the catalog under the identity that will perform the reads.
        with transport.serve(system_fixture=True):
            for kind, ref in (("--app", worker.APP), ("--runtime", worker.RUNTIME)):
                pending = flatpak("system", "remote-ls", kind, "--updates", "--all", "--columns=ref:full",
                                  "--", worker.REMOTE)
                native.require(pending == ref, "Expected one pending system update per kind.")
    except worker.Refusal as error:
        raise native.ValidationError("Signed system fixture failed: " + str(error)) from error


def native_commits(scope: str, ref: str = worker.APP) -> tuple[str, str]:
    values = []
    for args in (("info", "--show-commit"),
                 ("remote-info", "--cached", "--show-commit", worker.REMOTE)):
        value = flatpak(scope, *args, ref)
        native.require(re.fullmatch("[0-9a-f]{64}", value),
                       "Invalid native Flatpak commit.")
        values.append(value)
    native.require(values[0] != values[1], "Expected one pending update.")
    return values[0], values[1]


def check_system_scope() -> None:
    inventory = vm.user_cli("installed", "flatpak")["results"]
    native.require(inventory["total"] == 0 and not inventory["failures"] and not inventory["packages"],
                   "System scope saw another installation.")
    verify_runtime_apps(vm.user_cli("runtime-apps", "flatpak", worker.RUNTIME[8:]), "system", installed=False)
    for args in (("updates", "flatpak"), ("update-info", "flatpak", worker.APP[4:]),
                 ("updates", "flatpak", "runtime"), ("update-info", "flatpak", "runtime", worker.RUNTIME[8:])):
        result = vm.user_command("/usr/bin/waffle-client", *args, ok=False)
        response = json.loads(result.stdout)
        native.require(result.returncode != 0 and response["outcome"]["status"] == "error"
                       and response["outcome"]["error"]["code"] == "backend_failure",
                       "Missing system remote was hidden or another scope was used.")


def shared_state() -> tuple[str, str]:
    """Check physical placements separately from the app's declaration."""
    app = fixture.USER_APP
    runtime = fixture.SHARED_RUNTIME
    expected = {
        ("user", "--app"): {worker.APP[4:], app[4:]},
        ("user", "--runtime"): {worker.RUNTIME[8:]},
        ("system", "--app"): {worker.APP[4:]},
        ("system", "--runtime"): {worker.RUNTIME[8:], runtime[8:]},
    }
    for (scope, kind), refs in expected.items():
        rows = flatpak(scope, "list", kind, "--all", "--columns=ref:full").splitlines()
        native.require(sorted(rows) == sorted(refs), "Unexpected shared fixture placement.")
    native.require(flatpak("user", "info", "--show-runtime", "--", app) == runtime[8:],
                   "The user consumer must declare the system-only runtime.")
    commits = []
    for scope, ref in (("user", app), ("system", runtime)):
        active = flatpak(scope, "info", "--show-commit", "--", ref)
        origin = flatpak(scope, "info", "--show-origin", "--", ref)
        cached = flatpak(scope, "remote-info", "--cached", "--show-commit", worker.REMOTE, ref)
        native.require(origin == worker.REMOTE and re.fullmatch("[0-9a-f]{64}", active)
                       and active == cached, "Expected one unchanged signed ref per installation.")
        commits.append(active)
    native.require(commits[0] != commits[1], "App and runtime commits collided.")
    return commits[0], commits[1]


def verify_shared_declarations(data: dict, scope: str) -> None:
    native.require(scope in ("user", "system"), "Invalid app installation scope.")
    expected = {"id": fixture.SHARED_RUNTIME[8:], "scope": scope, "truncated": False,
                "apps": [fixture.USER_APP[4:]] if scope == "user" else []}
    native.require(data == {"type": "flatpak_runtime_apps", "results": expected},
                   "A declaration was attributed to the wrong app installation.")


def check_shared_scope(scope: str, identities: tuple[str, str]) -> None:
    """Runtime placement must never be inferred from declaration scope."""
    app_id, runtime_id = fixture.USER_APP[4:], fixture.SHARED_RUNTIME[8:]
    verify_shared_declarations(vm.user_cli("runtime-apps", "flatpak", runtime_id), scope)
    if scope == "system":
        correct, wrong = ("runtime", runtime_id), (app_id,)
        commit, tag = identities[1], "flatpak_runtime_update_info"
    else:
        correct, wrong = (app_id,), ("runtime", runtime_id)
        commit, tag = identities[0], "flatpak_update_info"
    info = vm.user_cli("update-info", "flatpak", *correct)
    native.require(info == {"type": tag, "info": {
        "id": correct[-1], "scope": scope, "remote": worker.REMOTE,
        "installed_commit": commit, "available_commit": commit,
    }}, "Shared fixture comparison differed from the native CLI.")
    result = vm.user_command("/usr/bin/waffle-client", "update-info", "flatpak", *wrong, ok=False)
    response = json.loads(result.stdout)
    native.require(result.returncode != 0 and response["outcome"]["status"] == "error"
                   and response["outcome"]["error"]["code"] == "backend_failure",
                   "An exact lookup crossed installations.")


def check_installed_scope(scope: str, before: str, latest: str, runtime: tuple[str, str]) -> None:
    inventory = vm.user_cli("installed", "flatpak")["results"]
    expected = [worker.APP[4:]] + ([fixture.USER_APP[4:]] if scope == "user" else [])
    native.require(inventory["total"] == len(expected) and not inventory["failures"]
                   and sorted(item["id"] for item in inventory["packages"]) == sorted(expected)
                   and all(item.get("scope") == scope and item.get("origin") == worker.REMOTE
                           and item.get("source") == "flatpak" for item in inventory["packages"]),
                   "Inventory returned the wrong ref, remote or scope.")
    declared = flatpak(scope, "info", "--show-runtime", "--", worker.APP)
    native.require(declared == worker.RUNTIME[8:], "The independent CLI reported an unexpected runtime.")
    verify_runtime_apps(vm.user_cli("runtime-apps", "flatpak", declared), scope, installed=True)
    verify_info(vm.user_cli("update-info", "flatpak", worker.APP[4:]), before, latest, scope)
    verify_update(vm.user_cli("updates", "flatpak", "runtime"), *runtime, scope, runtime=True)
    verify_info(vm.user_cli("update-info", "flatpak", "runtime", worker.RUNTIME[8:]),
                *runtime, scope, runtime=True)
    for args in (("runtime", worker.APP[4:]), (worker.RUNTIME[8:],)):
        result = vm.user_command("/usr/bin/waffle-client", "update-info", "flatpak", *args, ok=False)
        native.require(result.returncode != 0 and json.loads(result.stdout)["outcome"]["error"]["code"]
                       == "backend_failure", "The packaged service substituted a different ref kind.")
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
    user_runtime = native_commits("user", worker.RUNTIME)
    print("Checking installed system scope without a configured system remote", flush=True)
    configure("system")
    check_system_scope()
    print("Seeding a separate signed system remote with the same name and app", flush=True)
    seed_system()
    system = native_commits("system")
    system_runtime = native_commits("system", worker.RUNTIME)
    native.require(len(set(user + system + user_runtime + system_runtime)) == 8,
                   "Expected distinct app and runtime commits in each scope.")
    print("Installing a user app with a system-only runtime", flush=True)
    vm.user_command("/usr/bin/python", "-I", "/opt/waffle-tests/flatpak_vm_fixture.py", "seed-shared-consumer")
    identities = shared_state()
    native.require(len(set(user + system + user_runtime + system_runtime + identities)) == 10,
                   "Shared fixture reused an existing commit.")
    print("Inspecting the signed system update with the packaged service", flush=True)
    check_shared_scope("system", identities)
    check_installed_scope("system", *system, system_runtime)
    print("Inspecting the signed user update with the packaged service", flush=True)
    configure("user")
    check_shared_scope("user", identities)
    check_installed_scope("user", *user, user_runtime)
    native.require(shared_state() == identities, "Read changed shared runtime or consumer.")
    native.require(native_commits("user") == user and native_commits("system") == system
                   and native_commits("user", worker.RUNTIME) == user_runtime
                   and native_commits("system", worker.RUNTIME) == system_runtime,
                   "Read-only queries changed commit identities.")
    return {"configured_remote": worker.REMOTE, "installed_user_apps": 2, "installed_system_apps": 1,
            "distinct_signed_catalogs": True, "distinct_commits": 10,
            "shared_runtime": {"runtime_scope": "system", "app_scope": "user",
                               "user_declarations": 1, "system_declarations": 0,
                               "opposite_lookups_refused": 2, "commits_unchanged": True},
            "runtime_updates_per_scope": 1, "cross_kind_lookup": "refused",
            "direct_runtime_apps_per_scope": 1, "runtime_apps_in_empty_system_scope": 0,
            "system_remote_missing": "refused", "matched_full_commits": True, "server_stopped": True,
            "exact_comparison": True, "cross_scope_lookup": "refused",
            "delegated_flatpak_seen": True, "children_removed": True, "commits_unchanged": True,
            "mutations_enabled": False}
