#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Build the private signed test repository as the ordinary VM account."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import os
import subprocess
import sys

# Only these two fixed, adjacent, root-staged test modules are needed in a VM.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from flatpak_vm import (APP, DATA, REMOTE, ROOT, RUNTIME, URL, Adapter, boundary,
                        environment, exclusive, keyfile_bytes, require, sha)
from flatpak_vm_http import serve


def run(*args: str) -> str:
    cmd = subprocess.run(args, capture_output=True, text=True, check=False, timeout=60)
    require(cmd.returncode == 0, f"Fixture {args[0]} failed.")
    return cmd.stdout


SHARED_RUNTIME = "runtime/org.example.SharedPlatform/x86_64/1"
USER_APP = "app/org.example.SharedConsumer/x86_64/stable"


def signing_identity(keys: str) -> tuple[str, list[str]]:
    listing = run("gpg", "--homedir", keys, "--with-colons", "--list-keys")
    fingerprint, = (row.split(":")[9] for row in listing.splitlines() if row.startswith("fpr:"))
    return fingerprint, [f"--gpg-sign={fingerprint}", f"--gpg-homedir={keys}"]


def export_shared_ref(root: Path, *, system: bool) -> None:
    """Publish one fixed ref for the packaged VM test, using that installation's key."""
    require("waffle.flatpak-reads=1" in Path("/proc/cmdline").read_text().split(),
            "Shared runtime checks require the packaged read guest.")
    repo = str(root / "repo")
    _, signing = signing_identity(str(root / "keys"))
    tree = root / "shared-ref"
    for folder in ("files/bin", "export"):
        (tree / folder).mkdir(parents=True)
    if system:
        (tree / "usr/bin").mkdir(parents=True)
        (tree / "usr/bin/fixture").write_text("System runtime only\n")
        (tree / "metadata").write_text(
            f"[Runtime]\nname={SHARED_RUNTIME.split('/')[1]}\nruntime={SHARED_RUNTIME[8:]}\n"
            "sdk=org.example.Sdk/x86_64/1\n")
        run("flatpak", "build-export", "--runtime", "--arch=x86_64", *signing, repo, str(tree), "1")
    else:
        (tree / "metadata").write_text(
            f"[Application]\nname={USER_APP.split('/')[1]}\nruntime={SHARED_RUNTIME[8:]}\n"
            "sdk=org.example.Sdk/x86_64/1\ncommand=consumer\n")
        executable = tree / "files/bin/consumer"
        executable.write_text("#!/bin/sh\nexit 0\n")
        executable.chmod(0o755)
        run("flatpak", "build-export", "--arch=x86_64", *signing, repo, str(tree), "stable")
    run("flatpak", "build-update-repo", *signing, repo)


def export_signed(version: str, root: Path) -> None:
    """Create the private repository and signed objects without registering a remote."""
    require(version in ("one", "two", "three", "during-transfer", "four", "read-update"), "Unknown fixture version.")
    repo = str(root / "repo")
    keys = str(root / "keys")
    if version == "one":
        (root / "keys").mkdir(mode=0o700)
        run("gpg", "--homedir", keys, "--batch", "--passphrase", "", "--quick-generate-key",
            "Waffle VM fixture <fixture@example.invalid>", "ed25519", "sign", "1d")
    fingerprint, signing = signing_identity(keys)
    app = root / "app"
    runtime = root / "platform"
    if version == "one":
        for path in (runtime / "usr/bin", runtime / "files", runtime / "export",
                     app / "files/bin", app / "export"):
            path.mkdir(parents=True)
        (runtime / "metadata").write_text(
            f"[Runtime]\nname={RUNTIME.split('/')[1]}\nruntime={RUNTIME[8:]}\n"
            "sdk=org.example.Sdk/x86_64/1\n")
    if version in ("one", "read-update"):
        # Keep same-name refs in independent user and system repos distinct.
        # Only the read fixture publishes an update to the installed runtime.
        (runtime / "usr/bin/fixture").write_text(f"Waffle runtime {version} {os.urandom(16).hex()}\n")
        run("flatpak", "build-export", "--runtime", "--arch=x86_64", *signing, repo, str(runtime), "1")
    executable = app / "files/bin/waffle-test"
    executable.write_text(f"#!/bin/sh\n# Version {version}\nexit 0\n")
    executable.chmod(0o755)
    # A distinct, incompressible payload makes the transfer observable.
    (app / "files/payload").write_bytes(os.urandom(384 * 1024))
    expanded = version in ("three", "during-transfer", "four")
    shared = "network;" if expanded else "ipc;"
    extra = ("filesystems=xdg-download:ro;\n"
             "[Session Bus Policy]\norg.freedesktop.Notifications=talk\n") if expanded else ""
    (app / "metadata").write_text(
        f"[Application]\nname={APP.split('/')[1]}\nruntime={RUNTIME[8:]}\n"
        "sdk=org.example.Sdk/x86_64/1\ncommand=waffle-test\n"
        f"[Context]\nshared={shared}\nsockets=wayland;\n{extra}")
    run("flatpak", "build-export", "--arch=x86_64", *signing, repo, str(app), "stable")
    run("flatpak", "build-update-repo", *signing, repo)
    if version == "one":
        public = root / "fixture.asc"
        public.write_text(run("gpg", "--homedir", keys, "--armor", "--export", fingerprint))


def publish(version: str) -> None:
    export_signed(version, ROOT)
    if version == "one":
        public = ROOT / "fixture.asc"
        with serve():
            run("flatpak", "--user", "remote-add", f"--gpg-import={public}", REMOTE, URL)
        config = keyfile_bytes(DATA / "repo/config")
        trusted = keyfile_bytes(DATA / f"repo/{REMOTE}.trustedkeys.gpg")
        with (ROOT / "trusted-state").open("x") as state:
            state.write(sha([hashlib.sha256(item).hexdigest() for item in (config, trusted)]))


def change_settings(action: str) -> None:
    """Simulate a separate user action on this disposable installation only."""
    app = APP.split("/")[1]
    overrides = DATA / "overrides"
    if action == "add-override":
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {APP, RUNTIME}, "Requires both installed fixture refs.")
        run("flatpak", "--user", "override", "--nosocket=wayland", app)
        require("!wayland" in run("flatpak", "--user", "override", "--show", app),
                "The test override is missing.")
    elif action == "intervene":
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {APP, RUNTIME}, "Missing update target.")
        (ROOT / "intervene").touch(mode=0o600, exist_ok=False)
    elif action in ("save-override", "save-intervention"):
        intervention = action == "save-intervention"
        if intervention:
            require("!wayland" in run("flatpak", "--user", "override", "--show", app),
                    "No permission change arrived during transfer.")
            (ROOT / "intervene").unlink()
        saved = ROOT / ("observed-intervention" if intervention else "observed-override")
        require(not os.path.lexists(saved) and overrides.resolve(strict=True) == overrides
                and list(overrides.iterdir()) == [overrides / app]
                and b"!wayland" in keyfile_bytes(overrides / app), "Unexpected override data.")
        overrides.rename(saved)
        require(not run("flatpak", "--user", "override", "--show", app).strip(),
                "The test override is still active.")
        Adapter().snapshot()
    elif action == "add-global-override":
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {APP, RUNTIME}, "Requires the installed test app and runtime.")
        run("flatpak", "--user", "override", "--unshare=ipc")
        require("!ipc" in run("flatpak", "--user", "override", "--show"),
                "Global override was not set.")
    elif action == "save-global-override":
        saved = ROOT / "observed-global-override"
        require(not os.path.lexists(saved) and overrides.resolve(strict=True) == overrides
                and list(overrides.iterdir()) == [overrides / "global"]
                and b"!ipc" in keyfile_bytes(overrides / "global"), "Unexpected global override data.")
        overrides.rename(saved)
        require(not run("flatpak", "--user", "override", "--show").strip(),
                "The global override is still active.")
        Adapter().snapshot()
    elif action == "rename-remote-title":
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {RUNTIME}, "Expected only the disposable runtime.")
        with (ROOT / "original-config").open("xb") as saved:
            saved.write(keyfile_bytes(DATA / "repo/config"))
        # Change only a display setting. Signature verification remains enabled.
        run("flatpak", "--user", "remote-modify", "--title=ChangedFixture", REMOTE)
        config = keyfile_bytes(DATA / "repo/config")
        require(b"ChangedFixture" in config and b"gpg-verify=true" in config
                and b"gpg-verify-summary=true" in config, "Unexpected test remote settings.")
        with (ROOT / "changed-config-digest").open("x") as saved:
            saved.write(hashlib.sha256(config).hexdigest())
    elif action == "restore-remote-title":
        # This fixture alone restores the exact bytes saved before the test.
        # Refuse to overwrite an intervening edit, including a key change.
        target = DATA / "repo/config"
        saved = ROOT / "original-config"
        trusted = keyfile_bytes(DATA / f"repo/{REMOTE}.trustedkeys.gpg")
        original = sha([hashlib.sha256(item).hexdigest() for item in (keyfile_bytes(saved), trusted)])
        require(keyfile_bytes(ROOT / "trusted-state") == original.encode()
                and keyfile_bytes(ROOT / "changed-config-digest")
                == hashlib.sha256(keyfile_bytes(target)).hexdigest().encode(),
                "Unexpected change since the remote-title test.")
        saved.replace(target)
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {RUNTIME}, "The partial install changed.")
    else:
        require(False, "Unknown fixture settings change.")


def prepare_read_fixture() -> None:
    """Seed one app using only the independent CLI and the disposable guest."""
    require("waffle.flatpak-reads=1" in Path("/proc/cmdline").read_text().split(),
            "The packaged read fixture requires a separate VM marker.")
    _, _, installed = Adapter().snapshot()
    require(not installed, "Refuse to modify an existing installation.")
    with serve():
        run("/usr/bin/flatpak", "--user", "install", "--noninteractive", "--no-related",
            "--", REMOTE, APP)
    _, _, installed = Adapter().snapshot()
    require(set(installed) == {APP, RUNTIME}, "Failed to seed the signed user installation.")


def main() -> None:
    boundary()
    require(len(sys.argv) == 2, "One fixture action required.")
    action = sys.argv[1]
    if action == "one":
        ROOT.mkdir(mode=0o700)
        for name in ("home", "config", "data", "cache", "run", "journal"):
            (ROOT / name).mkdir(mode=0o700)
    environment()
    if action == "external-runtime-removal":
        # A second package manager changes the reviewed dependency set. Use
        # the independent CLI, with only the disposable runtime present.
        _, _, installed = Adapter().snapshot()
        require(set(installed) == {RUNTIME}, "Only the unused fixture runtime may be removed.")
        run("flatpak", "--user", "uninstall", "--noninteractive", "--no-related", RUNTIME)
        _, _, installed = Adapter().snapshot()
        require(not installed, "The external change did not finish.")
        print(json.dumps(installed))
        return
    with exclusive():
        if action in ("add-override", "save-override", "add-global-override", "save-global-override",
                      "intervene", "save-intervention", "rename-remote-title", "restore-remote-title"):
            change_settings(action)
            print("true")
            return
        if action == "seed-shared-consumer":
            require("waffle.flatpak-reads=1" in Path("/proc/cmdline").read_text().split(),
                    "Shared consumer requires the packaged read guest.")
            _, _, installed = Adapter().snapshot()
            require(set(installed) == {APP, RUNTIME}, "Unexpected starting installation.")
            export_shared_ref(ROOT, system=False)
            with serve():
                run("/usr/bin/flatpak", "--user", "install", "--noninteractive",
                    "--no-related", "--", REMOTE, USER_APP)
            # The transaction adapter intentionally accepts only its original two refs.
            print("true")
            return
        if action in ("publish-next-update", "seed-read-update"):
            if action == "seed-read-update":
                prepare_read_fixture()
            # A signed newer commit for the real client/daemon read check.
            # Only this setup step is allowed to populate the remote cache.
            publish("read-update")
            with serve():
                for kind, ref in (("--app", APP), ("--runtime", RUNTIME)):
                    available = run("/usr/bin/flatpak", "--user", "remote-ls", kind, "--updates",
                                    "--all", "--columns=ref:full", "--", REMOTE)
                    require(available.strip() == ref, "Expected one pending test update per kind.")
        elif action == "stop-after-runtime":
            _, _, installed = Adapter().snapshot()
            require(not installed, "The interruption fixture requires an empty installation.")
            (ROOT / "stop-after-runtime").touch(mode=0o600, exist_ok=False)
        elif action == "clear-interruption":
            (ROOT / "stop-after-runtime").unlink()
        elif action == "block":
            (ROOT / "block-payload").touch(mode=0o600, exist_ok=False)
        elif action == "unblock":
            (ROOT / "block-payload").unlink()
        elif action != "inventory":
            publish(action)
        _, _, installed = Adapter().snapshot()
        print(json.dumps(installed))


if __name__ == "__main__":
    main()
