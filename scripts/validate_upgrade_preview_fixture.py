#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Exercise the native libalpm preview helper using only temporary ALPM files."""

from __future__ import annotations

import hashlib
import io
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
HELPER_SOURCE = ROOT / "crates/waffle-package-engine/native/upgrade_preview.c"


class FixtureError(Exception):
    """A bounded fixture validation failure."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise FixtureError(message)


def package_desc(
    name: str,
    version: str,
    *,
    installed: bool,
    depends: tuple[str, ...] = (),
    replaces: tuple[str, ...] = (),
    conflicts: tuple[str, ...] = (),
) -> str:
    fields = []

    def add(key: str, *values: str) -> None:
        fields.append(f"%{key}%\n" + "".join(f"{value}\n" for value in values))

    if not installed:
        add("FILENAME", f"{name}-{version}-any.pkg.tar.zst")
    add("NAME", name)
    add("BASE", name)
    add("VERSION", version)
    add("DESC", f"Synthetic {name} fixture")
    if not installed:
        add("CSIZE", "1")
        add("ISIZE", "0")
        add("SHA256SUM", "0" * 64)
    add("URL", "https://fixture.invalid")
    add("ARCH", "any")
    add("BUILDDATE", "1730000000")
    if installed:
        add("INSTALLDATE", "1730000001")
    add("PACKAGER", "Waffle validation fixture <fixture@invalid>")
    if installed:
        add("SIZE", "0")
        add("VALIDATION", "none")
    else:
        add("LICENSE", "MIT")
    if depends:
        add("DEPENDS", *depends)
    if replaces:
        add("REPLACES", *replaces)
    if conflicts:
        add("CONFLICTS", *conflicts)
    add("XDATA", "pkgtype=pkg")
    return "\n".join(fields) + "\n"


def write_local_database(dbpath: Path, packages: tuple[dict, ...]) -> None:
    local = dbpath / "local"
    local.mkdir(parents=True)
    (local / "ALPM_DB_VERSION").write_text("9\n", encoding="ascii")
    for package in packages:
        directory = local / f"{package['name']}-{package['version']}"
        directory.mkdir()
        (directory / "desc").write_text(
            package_desc(package["name"], package["version"], installed=True),
            encoding="utf-8",
        )
        (directory / "files").write_bytes(b"")
        (directory / "mtree").write_bytes(b"")


def write_sync_database(dbpath: Path, packages: tuple[dict, ...], *, invalid_signature: bool = False) -> None:
    sync = dbpath / "sync"
    sync.mkdir(parents=True)
    archive = sync / "fixture.db.tar.gz"
    with tarfile.open(archive, "w:gz", format=tarfile.USTAR_FORMAT) as database:
        for package in packages:
            name = package["name"]
            version = package["version"]
            content = package_desc(
                name,
                version,
                installed=False,
                depends=package.get("depends", ()),
                replaces=package.get("replaces", ()),
                conflicts=package.get("conflicts", ()),
            ).encode("utf-8")
            entry = tarfile.TarInfo(f"{name}-{version}/desc")
            entry.size = len(content)
            entry.mode = 0o644
            entry.uid = entry.gid = 0
            entry.uname = entry.gname = "root"
            entry.mtime = 1730000000
            database.addfile(entry, io.BytesIO(content))
    (sync / "fixture.db").symlink_to(archive.name)
    if invalid_signature:
        (sync / "fixture.db.tar.gz.sig").write_bytes(b"not a valid OpenPGP signature\n")
        (sync / "fixture.db.sig").symlink_to("fixture.db.tar.gz.sig")


def make_fixture(
    base: Path,
    *,
    installed: tuple[dict, ...],
    available: tuple[dict, ...],
    locked: bool = False,
    with_sync_db: bool = True,
    invalid_signature: bool = False,
    siglevel: str = "Required DatabaseOptional",
) -> Path:
    dbpath = base / "db"
    root = base / "root"
    gpgdir = base / "gnupg"
    cachedir = base / "cache"
    repo = base / "repo"
    for directory in (dbpath, root, gpgdir, cachedir, repo):
        directory.mkdir(parents=True)
    write_local_database(dbpath, installed)
    if with_sync_db:
        write_sync_database(dbpath, available, invalid_signature=invalid_signature)
    if locked:
        (dbpath / "db.lck").write_bytes(b"synthetic lock\n")

    config = base / "pacman.conf"
    config.write_text(
        "\n".join(
            [
                "[options]",
                f"RootDir = {root}",
                f"DBPath = {dbpath}",
                f"GPGDir = {gpgdir}",
                f"CacheDir = {cachedir}",
                "LogFile = /dev/null",
                "Architecture = any",
                f"SigLevel = {siglevel}",
                "LocalFileSigLevel = Required",
                "",
                "[fixture]",
                f"SigLevel = {siglevel}",
                f"Server = {repo.as_uri()}",
                "",
            ]
        ),
        encoding="utf-8",
    )
    config.chmod(0o444)
    for path in sorted(base.rglob("*"), reverse=True):
        if path.is_symlink():
            continue
        if path.is_dir():
            path.chmod(0o555)
        elif path.is_file():
            path.chmod(0o444)
    return config


def compile_helper(config: Path, output: Path) -> None:
    compiler = shutil.which("cc")
    require(compiler is not None and HELPER_SOURCE.is_file(), "Arch C compiler or native helper source is unavailable.")
    macro = f'-DWAFFLE_PACMAN_CONF="{config.resolve()}"'
    result = subprocess.run(
        [compiler, "-std=c17", "-Wall", "-Wextra", "-Werror", "-O2", macro, str(HELPER_SOURCE), "-o", str(output), "-lalpm"],
        cwd=ROOT,
        timeout=60,
        check=False,
    )
    require(result.returncode == 0, "Could not compile the isolated native preview helper.")
    output.chmod(0o555)


def snapshot_tree(root: Path) -> dict[str, tuple[str, str]]:
    result = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if path.is_symlink():
            result[relative] = ("symlink", os.readlink(path))
        elif path.is_dir():
            result[relative] = ("directory", "")
        else:
            metadata = path.lstat()
            require(stat.S_ISREG(metadata.st_mode), "Synthetic fixture contains a special file.")
            result[relative] = ("file", hashlib.sha256(path.read_bytes()).hexdigest())
    return result


def decode_rows(output: bytes) -> list[tuple[str, ...]]:
    text = output.decode("utf-8", errors="strict")
    require("\r" not in text, "Native helper returned non-canonical line endings.")
    rows = [tuple(line.split("\t")) for line in text.splitlines()]
    for row in rows:
        require(
            (len(row) == 5 and row[0] == "add" and bool(row[1]) and bool(row[3]) and bool(row[4]))
            or (len(row) == 3 and row[0] == "remove" and bool(row[1]) and bool(row[2]))
            or (len(row) == 3 and row[0] == "replace" and bool(row[1]) and bool(row[2])),
            "Native helper returned an invalid fixture row.",
        )
    require(len(set(rows)) == len(rows), "Native helper returned duplicate fixture rows.")
    return rows


def run_case(helper: Path, fixture: Path, expected_status: int, expected_rows: set[tuple[str, ...]]) -> None:
    before = snapshot_tree(fixture)
    result = subprocess.run(
        [str(helper)],
        cwd=ROOT,
        env={"PATH": "/usr/bin:/bin", "HOME": str(fixture), "LC_ALL": "C", "LANG": "C"},
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=30,
        check=False,
    )
    after = snapshot_tree(fixture)
    require(before == after, "Native helper changed bytes in its offline ALPM fixture.")
    require(
        result.returncode == expected_status,
        f"{fixture.name} fixture returned status {result.returncode} instead of {expected_status}.",
    )
    require(len(result.stdout) <= 1024 * 1024 and len(result.stderr) <= 65536, "Native helper exceeded fixture output bounds.")
    if expected_status == 0:
        require(not result.stderr, "Native helper wrote diagnostics for a successful fixture.")
        require(set(decode_rows(result.stdout)) == expected_rows, "Native helper returned the wrong dependency/replacement plan.")
    else:
        require(not result.stdout and not result.stderr, "Native helper exposed output for a rejected fixture.")


def main() -> int:
    require(sys.platform == "linux", "Offline native fixtures require Linux.")
    release = Path("/etc/os-release").read_text(encoding="utf-8")
    require(any(line in ("ID=arch", 'ID="arch"') for line in release.splitlines()), "Offline native fixtures require Arch Linux.")
    with tempfile.TemporaryDirectory(prefix="waffle-preview-fixture-") as temporary:
        base = Path(temporary).resolve()

        positive = base / "positive"
        positive.mkdir()
        positive_config = make_fixture(
            positive,
            installed=(
                {"name": "widget", "version": "1.0-1"},
                {"name": "legacy-tool", "version": "1.0-1"},
            ),
            available=(
                {"name": "widget", "version": "2.0-1", "depends": ("synthetic-helper>=2.0-1",)},
                {"name": "synthetic-helper", "version": "2.0-1"},
                {"name": "modern-tool", "version": "1.0-1", "replaces": ("legacy-tool",), "conflicts": ("legacy-tool",)},
            ),
        )
        positive_helper = base / "positive-helper"
        compile_helper(positive_config, positive_helper)
        run_case(
            positive_helper,
            positive,
            0,
            {
                ("add", "modern-tool", "", "1.0-1", "fixture"),
                ("add", "synthetic-helper", "", "2.0-1", "fixture"),
                ("add", "widget", "1.0-1", "2.0-1", "fixture"),
                ("remove", "legacy-tool", "1.0-1"),
                ("replace", "legacy-tool", "modern-tool"),
            },
        )

        conflict = base / "conflict"
        conflict.mkdir()
        conflict_config = make_fixture(
            conflict,
            installed=(
                {"name": "widget", "version": "1.0-1"},
                {"name": "kept-package", "version": "1.0-1"},
            ),
            available=(
                {"name": "widget", "version": "2.0-1", "conflicts": ("kept-package",)},
            ),
        )
        conflict_helper = base / "conflict-helper"
        compile_helper(conflict_config, conflict_helper)
        run_case(conflict_helper, conflict, 22, set())

        bad_signature = base / "bad-signature"
        bad_signature.mkdir()
        bad_signature_config = make_fixture(
            bad_signature,
            installed=({"name": "widget", "version": "1.0-1"},),
            available=({"name": "widget", "version": "2.0-1"},),
            invalid_signature=True,
            siglevel="Required DatabaseOptional",
        )
        bad_signature_helper = base / "bad-signature-helper"
        compile_helper(bad_signature_config, bad_signature_helper)
        run_case(bad_signature_helper, bad_signature, 21, set())

        busy = base / "busy"
        busy.mkdir()
        busy_config = make_fixture(
            busy,
            installed=({"name": "widget", "version": "1.0-1"},),
            available=({"name": "widget", "version": "2.0-1"},),
            locked=True,
        )
        busy_helper = base / "busy-helper"
        compile_helper(busy_config, busy_helper)
        run_case(busy_helper, busy, 20, set())

        unavailable = base / "unavailable"
        unavailable.mkdir()
        unavailable_config = make_fixture(
            unavailable,
            installed=({"name": "widget", "version": "1.0-1"},),
            available=(),
            with_sync_db=False,
        )
        unavailable_helper = base / "unavailable-helper"
        compile_helper(unavailable_config, unavailable_helper)
        run_case(unavailable_helper, unavailable, 21, set())

    print("Offline upgrade-preview fixtures passed: dependencies, replacement, conflict, bad optional signature, busy, unavailable, unchanged bytes.")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (FixtureError, OSError, subprocess.SubprocessError, ValueError) as error:
        print(str(error) if isinstance(error, FixtureError) else f"Offline fixture stopped with {type(error).__name__}.", file=sys.stderr)
        raise SystemExit(1)
