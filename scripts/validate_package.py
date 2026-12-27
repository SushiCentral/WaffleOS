#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Build and inspect an Arch development package without installing or enabling it."""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import stat
import subprocess
import sys
import tarfile
import tempfile

import arch_package
import validate_arch

ROOT = Path(__file__).resolve().parents[1]


def inspect_package(archive: Path, stage: Path) -> dict:
    """Read a package as data; extract only checked regular files into an empty stage."""
    # bsdtar from Arch's base-devel handles zstd; Python reads the resulting plain tar.
    converted = stage.parent / "inspection.tar"
    subprocess.run(["bsdtar", "-cf", str(converted), "@" + str(archive)], check=True, timeout=30)
    members = []
    with tarfile.open(converted) as tar:
        for member in tar.getmembers():
            name = member.name.removeprefix("./").rstrip("/")
            parts = PurePosixPath(name).parts
            validate_arch.require(bool(name) and not member.name.startswith("/") and ".." not in parts, "Package contains an unsafe path.")
            validate_arch.require(member.isdir() or member.isfile(), "Package contains a link, device or unsupported archive member.")
            validate_arch.require(not member.mode & 0o7000, "Package contains privileged mode bits.")
            validate_arch.require(member.uid == 0 and member.gid == 0, "Package ownership is not root:root.")
            validate_arch.require(name.startswith("usr/") or name in {"usr", ".PKGINFO", ".BUILDINFO", ".MTREE"}, "Package contains unexpected top-level content.")
            target = stage / name
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            validate_arch.require(member.size <= 32 * 1024 * 1024, "Unexpectedly large package file.")
            target.parent.mkdir(parents=True, exist_ok=True)
            source = tar.extractfile(member)
            validate_arch.require(source is not None, "Cannot read package member.")
            with source, target.open("xb") as output:
                output.write(source.read())
            target.chmod(member.mode)
            members.append(name)
    required = {"usr/bin/waffled", "usr/bin/waffle-client", "usr/bin/waffle-upgrade-preview", "usr/lib/systemd/user/waffled.service", "usr/share/licenses/waffle-foundation/LICENSE", "usr/share/licenses/waffle-foundation/NOTICE", "usr/share/licenses/waffle-foundation/third-party/inventory.json"}
    validate_arch.require(required.issubset(members), "Package is missing required binaries, user unit or licenses.")
    validate_arch.require(not any("systemd/system/" in name or name.endswith(".install") or ".wants/" in name for name in members), "Package unexpectedly changes system services or enablement.")
    for name in ("waffled", "waffle-client", "waffle-upgrade-preview"):
        binary = stage / "usr/bin" / name
        validate_arch.require(stat.S_IMODE(binary.stat().st_mode) == 0o755, "Packaged executable permissions are wrong.")
        if name != "waffle-upgrade-preview":
            result = subprocess.run([str(binary), "--version"], check=True, capture_output=True, text=True, timeout=10)
            validate_arch.require(result.stdout.strip() == f"{name} {arch_package.version()}", "Packaged binary version is wrong.")
        libraries = subprocess.run(["ldd", str(binary)], check=True, capture_output=True, text=True, timeout=10)
        validate_arch.require("not found" not in libraries.stdout, "A packaged binary has unresolved system libraries.")
    inventory = json.loads((stage / "usr/share/licenses/waffle-foundation/third-party/inventory.json").read_text())
    notices = stage / "usr/share/licenses/waffle-foundation/third-party"
    selected = {"Apache-2.0"}
    selected.update(inventory["rust_standard_library"]["selected_licenses"])
    for package in inventory["packages"]:
        selected.update(package["selected_licenses"])
    declared = {line.removeprefix("license = ") for line in (stage / ".PKGINFO").read_text().splitlines() if line.startswith("license = ")}
    validate_arch.require(selected == declared, "Package SPDX metadata differs from the selected dependency licenses.")
    for package in inventory["packages"]:
        for record in package["files"]:
            validate_arch.require(hashlib.sha256((notices / record["path"]).read_bytes()).hexdigest() == record["sha256"], "A packaged dependency notice failed its hash check.")
    for record in inventory["rust_standard_library"]["files"]:
        validate_arch.require(hashlib.sha256((notices / record["path"]).read_bytes()).hexdigest() == record["sha256"], "A packaged Rust standard-library notice failed its hash check.")
    unit = stage / "usr/lib/systemd/user/waffled.service"
    directives = unit.read_text(encoding="utf-8").splitlines()
    validate_arch.require(all(directives.count(setting) == 1 for setting in (
        "Delegate=yes", "Environment=WAFFLE_DELEGATE_READS=1", "KillMode=control-group",
        "NoNewPrivileges=yes", "ExecStart=/usr/bin/waffled")),
        "Packaged unit lost read delegation or privilege controls.")
    # Offline verification against the staged executable path, not /usr on this host.
    verified_unit = stage.parent / "waffled.service"
    verified_unit.write_text(unit.read_text().replace("ExecStart=/usr/bin/waffled", "ExecStart=" + str(stage / "usr/bin/waffled")), encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="waffle-unit-verify-") as runtime:
        unit_env = os.environ.copy()
        unit_env["XDG_RUNTIME_DIR"] = str(Path(runtime).resolve())
        subprocess.run(["systemd-analyze", "--user", "verify", "--man=no", str(verified_unit)], env=unit_env, check=True, timeout=30)
    # Actual packaged client and daemon, using an isolated private runtime.
    with tempfile.TemporaryDirectory(prefix="waffle-package-runtime-") as directory:
        env = os.environ.copy()
        env["XDG_RUNTIME_DIR"] = str(Path(directory).resolve())
        path = Path(directory) / "waffle/waffled.sock"
        with tempfile.TemporaryFile() as log:
            process = subprocess.Popen([str(stage / "usr/bin/waffled")], env=env, stdout=subprocess.DEVNULL, stderr=log)
            try:
                validate_arch.wait_ready(process, path)
                validate_arch.cli(stage / "usr/bin/waffle-client", env, "health")
                results = validate_arch.cli(stage / "usr/bin/waffle-client", env, "search", "system", "bash")["results"]
                bash = next(item for item in results["candidates"] if item["id"] == "core/bash")
                metadata = validate_arch.cli(stage / "usr/bin/waffle-client", env, "metadata", "system", bash["id"])["package"]
                validate_arch.require(metadata["id"] == bash["id"], "Staged native metadata differs from search.")
                updates = validate_arch.cli(stage / "usr/bin/waffle-client", env, "updates")
                validate_arch.compare_updates(updates, validate_arch.pacman_updates(env)[0])
                preview = validate_arch.cli(stage / "usr/bin/waffle-client", env, "upgrade-preview")
                validate_arch.require(preview.get("type") == "upgrade_preview", "Staged preview returned the wrong response type.")
                installed_inventory = validate_arch.cli(stage / "usr/bin/waffle-client", env, "installed", "system")["results"]
                validate_arch.require(bool(installed_inventory["packages"]) and not installed_inventory["failures"], "Staged installed inventory failed.")
                validate_arch.stop_daemon(process, 15)
                validate_arch.require(not path.exists(), "Staged daemon did not remove its socket.")
            finally:
                validate_arch.cleanup_daemon(process)
    return {"files": len(members), "license_packages": len(inventory["packages"]), "packaged_binaries_native_read": "passed", "packaged_installed_inventory": "passed", "packaged_updates": "passed", "packaged_upgrade_preview": "passed", "offline_user_unit_verify": "passed", "global_install": "not performed", "systemd_start": "not tested"}


def main() -> int:
    report = {"schema_version": 1, "started_utc": dt.datetime.now(dt.timezone.utc).isoformat(), "status": "failed", "checks": []}
    evidence = None
    try:
        validate_arch.preflight(None)
        stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
        output = ROOT / ".local/arch-package" / stamp
        arch_package.prepare(output)
        evidence = output / "validation.json"
        env = os.environ.copy()
        env["LC_ALL"] = "C"
        srcinfo = subprocess.check_output(["makepkg", "--printsrcinfo"], cwd=output, env=env, text=True, timeout=30)
        (output / ".SRCINFO").write_text(srcinfo, encoding="utf-8")
        # Existing tools only; makepkg never uses --syncdeps, --install or sudo.
        result = subprocess.run(["makepkg", "--noconfirm", "--nocolor", "--log"], cwd=output, env=env, timeout=1200, check=False)
        report["checks"].append({"name": "makepkg build/check/package", "exit_code": result.returncode})
        validate_arch.require(result.returncode == 0, "makepkg failed; inspect its local build log.")
        archives = list(output.glob("waffle-foundation-*.pkg.tar.zst"))
        validate_arch.require(len(archives) == 1, "Expected exactly one development package.")
        archive = archives[0]
        subprocess.run(["pacman", "--query", "--info", "--file", str(archive)], check=True, timeout=20)
        with tempfile.TemporaryDirectory(prefix="waffle-package-inspect-") as directory:
            stage = Path(directory) / "stage"
            stage.mkdir(mode=0o700)
            report["observations"] = inspect_package(archive, stage)
        report.update({"status": "passed", "archive": archive.name, "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(), "versions": {name: validate_arch.version(name) for name in ("rustc", "cargo", "pacman", "systemd-analyze")}})
        print(f"Staged package validated: {archive.name}")
        return 0
    except (arch_package.PackageError, validate_arch.ValidationError, OSError, ValueError, KeyError, StopIteration, subprocess.SubprocessError) as error:
        summary = str(error) if isinstance(error, (arch_package.PackageError, validate_arch.ValidationError)) else f"Package validation stopped: {type(error).__name__}."
        report["error"] = summary
        print(summary, file=sys.stderr)
        return 1
    finally:
        if evidence:
            report["finished_utc"] = dt.datetime.now(dt.timezone.utc).isoformat()
            evidence.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            print(f"Package evidence: {evidence.relative_to(ROOT)}")


if __name__ == "__main__":
    raise SystemExit(main())
