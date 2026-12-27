#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Prepare a checked local Arch source bundle, dependency notices, or an empty stage.

No command installs packages, enables a service, invokes sudo, or removes files.
"""
from __future__ import annotations

import argparse
import datetime as dt
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-gnu"
LICENSE_DIRECTORY = ROOT / "target/waffle-licenses"
SOURCE_SUFFIXES = {".rs", ".c", ".h", ".toml", ".lock", ".md", ".txt", ".json", ".py", ".service", ".in"}
# This is the reviewed license set of the current Linux binary dependency graph.
# Changes fail packaging until the inventory and PKGBUILD are reviewed together.
LICENSE_CHOICES = {
    "MIT": ["MIT"],
    "Apache-2.0": ["Apache-2.0"],
    "MIT OR Apache-2.0": ["MIT"],
    "Apache-2.0 OR MIT": ["MIT"],
    "Unlicense OR MIT": ["MIT"],
    "(MIT OR Apache-2.0) AND Unicode-3.0": ["MIT", "Unicode-3.0"],
}


class PackageError(Exception):
    """A safe packaging diagnostic."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise PackageError(message)


def version() -> str:
    value = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    require(re.fullmatch(r"\d+\.\d+\.\d+", value) is not None, "Packaging requires a plain numeric release version.")
    return value


def prepare(output: Path) -> Path:
    """Create a new deterministic, allowlisted source archive plus checksummed recipe."""
    require(not output.is_symlink(), "Output must not be a symlink.")
    output = output.absolute()
    output.mkdir(parents=True, exist_ok=False)
    prefix = f"waffle-foundation-{version()}"
    files = [ROOT / name for name in ("Cargo.toml", "Cargo.lock", "LICENSE", "NOTICE", "README.md", ".editorconfig")]
    for directory in ("crates", "docs", "examples", "packaging", "scripts"):
        source_root = ROOT / directory
        require(not source_root.is_symlink(), "Source directories must not be symlinks.")
        files.extend(p for p in source_root.rglob("*") if p.is_file() and not {".git", ".local", "target", "__pycache__"}.intersection(p.relative_to(ROOT).parts) and p.suffix in SOURCE_SUFFIXES and not p.name.startswith(".env"))
    require(all(not p.is_symlink() for p in files), "Source symlinks are not allowed in development bundles.")
    archive = output / f"{prefix}.tar.gz"
    with archive.open("xb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed, tarfile.open(fileobj=compressed, mode="w") as tar:
        for path in sorted(files):
            relative = path.relative_to(ROOT).as_posix()
            info = tar.gettarinfo(str(path), arcname=f"{prefix}/{relative}")
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            info.mtime = 0
            info.mode = 0o644
            with path.open("rb") as source:
                tar.addfile(info, source)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    template = (ROOT / "packaging/arch/PKGBUILD.in").read_text(encoding="utf-8")
    recipe = template.replace("@VERSION@", version()).replace("@SOURCE_SHA256@", digest)
    require("@VERSION@" not in recipe and "@SOURCE_SHA256@" not in recipe, "Recipe substitution failed.")
    (output / "PKGBUILD").write_text(recipe, encoding="utf-8", newline="\n")
    (output / "source-manifest.json").write_text(json.dumps({"version": version(), "sha256": digest, "archive": archive.name, "source_files": len(files), "published": False}, indent=2) + "\n", encoding="utf-8")
    return archive


def binary_dependencies(metadata: dict) -> list[dict]:
    """Follow normal/build dependencies, excluding dev-only and inactive target edges."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    roots = [p["id"] for p in packages.values() if p["name"] in {"waffled", "waffle-client"} and p["id"] in metadata["workspace_members"]]
    require(len(roots) == 2, "Both binary packages must exist in the workspace graph.")
    visited = set()
    pending = list(roots)
    while pending:
        node_id = pending.pop()
        if node_id in visited:
            continue
        visited.add(node_id)
        for edge in nodes[node_id]["deps"]:
            if any(kind["kind"] in (None, "build") for kind in edge["dep_kinds"]):
                pending.append(edge["pkg"])
    return sorted((packages[key] for key in visited if key not in metadata["workspace_members"]), key=lambda p: (p["name"], p["version"]))


def notice_files(directory: Path) -> list[Path]:
    def relevant(path: Path) -> bool:
        upper = path.name.upper()
        return upper.startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE"))
    files = [p for p in directory.iterdir() if p.is_file() and relevant(p)]
    for folder in ("LICENSES", "licenses"):
        if (directory / folder).is_dir():
            files.extend(p for p in (directory / folder).rglob("*") if p.is_file())
    return sorted(set(files))


def verified_notices(directory: Path, inventory: dict) -> dict[str, Path]:
    """Bind every distributed dependency notice to a canonical inventory entry."""
    require(directory.is_dir() and directory.resolve() == directory, "Unsafe notices directory.")
    entries = {}
    for group in [*inventory["packages"], inventory["rust_standard_library"]]:
        for record in group["files"]:
            relative = record["path"]
            require(isinstance(relative, str) and relative and "\\" not in relative
                    and ":" not in relative and not relative.startswith("/")
                    and relative == PurePosixPath(relative).as_posix()
                    and ".." not in PurePosixPath(relative).parts and relative not in entries
                    and relative not in {"README.txt", "inventory.json"}, "Unsafe or duplicate notice path.")
            path = directory / relative
            require(path.resolve() == path and path.is_file() and path.stat().st_nlink == 1,
                    "A notice has an unsafe path.")
            require(hashlib.sha256(path.read_bytes()).hexdigest() == record["sha256"],
                    "A dependency notice failed verification.")
            entries[relative] = path
    for name in ("README.txt", "inventory.json"):
        path = directory / name
        require(path.resolve() == path and path.is_file() and path.stat().st_nlink == 1,
                "Required inventory metadata is missing or unsafe.")
        entries[name] = path
    expected = {p for f in entries.values() for p in f.parents if p != directory and p.is_relative_to(directory)}
    require(set(directory.rglob("*")) == set(entries.values()) | expected,
            "Unlisted content in dependency notices.")
    return entries


def read_inventory(directory: Path) -> dict:
    path = directory / "inventory.json"
    require(path.resolve() == path and path.is_file() and path.stat().st_nlink == 1,
            "Missing or unsafe license inventory.")
    return json.loads(path.read_text(encoding="utf-8"))


def licenses() -> Path:
    """Collect upstream license texts/notices from the resolved Linux Cargo graph."""
    result = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET], cwd=ROOT, check=True, stdout=subprocess.PIPE, timeout=180)
    packages = binary_dependencies(json.loads(result.stdout))
    rust_version = subprocess.check_output(["rustc", "--version"], text=True, timeout=15).strip()
    # A fresh destination avoids stale license files from an older dependency graph.
    # The caller may reuse a verified inventory, but never merge into stale data.
    metadata_digest = hashlib.sha256(result.stdout + rust_version.encode()).hexdigest()
    destination = LICENSE_DIRECTORY / metadata_digest
    if destination.exists():
        inventory = read_inventory(destination)
        require([(p["name"], p["version"], p["license"]) for p in inventory["packages"]] == [(p["name"], p["version"], p["license"]) for p in packages], "Cached dependency inventory does not match the graph.")
        verified_notices(destination, inventory)
        return destination
    destination.mkdir(parents=True, exist_ok=False)
    inventory = []
    for package in packages:
        expression = package.get("license")
        require(expression in LICENSE_CHOICES, f"Review the new license expression for {package['name']} before packaging.")
        require(package.get("source", "").startswith("registry+https://github.com/rust-lang/crates.io-index"), "Only reviewed crates.io sources may enter this inventory.")
        directory = Path(package["manifest_path"]).parent
        texts = notice_files(directory)
        license_file = package.get("license_file")
        if license_file:
            selected = (directory / license_file).resolve()
            require(selected.is_relative_to(directory.resolve()), "A dependency license file escapes its crate directory.")
            texts = sorted(set(texts + [selected]))
        require(bool(texts), f"No license/notice text found for {package['name']}; packaging stopped.")
        record = {"name": package["name"], "version": package["version"], "license": expression, "selected_licenses": LICENSE_CHOICES[expression], "source": package["source"], "files": []}
        for source in texts:
            require(source.is_file() and not source.is_symlink() and source.stat().st_size <= 1024 * 1024, "Unsafe or oversized dependency notice.")
            relative = source.relative_to(directory)
            target = destination / "crates" / f"{package['name']}-{package['version']}" / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            record["files"].append({"path": target.relative_to(destination).as_posix(), "sha256": hashlib.sha256(target.read_bytes()).hexdigest()})
        inventory.append(record)
    toolchain = []
    # Arch's rust package includes these notices for its bundled standard library.
    # The MIT terms are the Rust project's standard MIT text, preserved verbatim.
    for source_name in ("COPYRIGHT-library.html.rustc", "LICENSE-MIT.cargo"):
        source = Path("/usr/share/licenses/rust") / source_name
        require(source.is_file() and not source.is_symlink(), "Arch Rust toolchain notices are missing; packaging stopped.")
        target = destination / "rust-standard-library" / source.name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
        toolchain.append({"path": target.relative_to(destination).as_posix(), "sha256": hashlib.sha256(target.read_bytes()).hexdigest()})
    (destination / "inventory.json").write_text(json.dumps({"target": TARGET, "scope": "normal and build dependency closure of waffled and waffle-client; excludes dev-only edges", "packages": inventory, "rust_standard_library": {"compiler": rust_version, "selected_licenses": ["MIT"], "files": toolchain}}, indent=2) + "\n", encoding="utf-8")
    (destination / "README.txt").write_text("Third-party Rust dependency licenses and notices.\nExpressions retain upstream alternatives; copying both texts does not require choosing both.\nBuild-time dependencies are conservatively included. Arch Rust standard-library notices\nare included separately. System libraries and eventual OS-image obligations remain\nseparate; this inventory is not a legal compatibility certification.\n", encoding="utf-8")
    return destination


def stage(destdir: Path, notices: Path | None = None) -> dict:
    """Stage Linux binaries/docs into an empty, explicit non-system directory."""
    require(sys.platform == "linux", "Staging Linux executables requires a Linux build.")
    require(destdir.is_absolute() and not destdir.is_symlink(), "DESTDIR must be absolute and not a symlink.")
    require(destdir.resolve() == destdir, "DESTDIR must be canonical, with no traversal or symlink components.")
    require(destdir not in {Path("/"), Path("/usr"), Path("/etc"), Path("/opt"), Path("/home"), ROOT, ROOT / "target"}, "Refusing to stage into a system or source directory.")
    destdir.mkdir(parents=True, exist_ok=True)
    require(not any(destdir.iterdir()), "DESTDIR must be empty; existing files are never replaced.")
    require(not os.environ.get("CARGO_TARGET_DIR"), "Custom Cargo target directories are not supported by this local packaging recipe.")
    notices = notices or licenses()
    files = []
    for name in ("waffled", "waffle-client", "waffle-upgrade-preview"):
        source = ROOT / "target/release" / name
        require(source.is_file() and not source.is_symlink() and source.read_bytes()[:4] == b"\x7fELF", "A release Linux executable is missing or invalid.")
        files.append((source, f"usr/bin/{name}", 0o755))
    files.extend([
        (ROOT / "packaging/systemd/waffled.service", "usr/lib/systemd/user/waffled.service", 0o644),
        (ROOT / "LICENSE", "usr/share/licenses/waffle-foundation/LICENSE", 0o644),
        (ROOT / "NOTICE", "usr/share/licenses/waffle-foundation/NOTICE", 0o644),
        (ROOT / "examples/waffled.toml", "usr/share/doc/waffle-foundation/waffled.toml.example", 0o644),
        (ROOT / "packaging/USAGE.md", "usr/share/doc/waffle-foundation/README.md", 0o644),
        (ROOT / "docs/SECURITY.md", "usr/share/doc/waffle-foundation/SECURITY.md", 0o644),
    ])
    for name, path in verified_notices(notices, read_inventory(notices)).items():
        files.append((path, "usr/share/licenses/waffle-foundation/third-party/" + name, 0o644))
    manifest = []
    for source, relative, mode in files:
        require(source.is_file() and not source.is_symlink(), "A staging source is missing or a symlink.")
        target = destdir / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        with source.open("rb") as src, target.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        target.chmod(mode)
        manifest.append({"path": relative, "mode": oct(mode), "sha256": hashlib.sha256(target.read_bytes()).hexdigest()})
    return {"version": version(), "files": manifest}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    bundle = commands.add_parser("prepare", help="Write a new local source archive and PKGBUILD.")
    bundle.add_argument("--output", type=Path)
    commands.add_parser("licenses", help="Collect reviewed target dependencies and notices.")
    staging = commands.add_parser("stage", help="Copy release files to an empty canonical DESTDIR.")
    staging.add_argument("--destdir", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "prepare":
            output = args.output or ROOT / ".local/arch-package" / dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
            print(prepare(output))
        elif args.command == "licenses":
            print(licenses())
        else:
            result = stage(args.destdir)
            print(f"Staged {len(result['files'])} files; no package installed or service enabled.")
        return 0
    except (PackageError, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        print(str(error) if isinstance(error, PackageError) else f"Packaging stopped: {type(error).__name__}.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
