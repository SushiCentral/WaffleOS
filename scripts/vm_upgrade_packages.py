# SPDX-License-Identifier: Apache-2.0
"""Pure archive and review builders for an offline, synthetic pacman upgrade."""
from __future__ import annotations

import base64
import hashlib
import io
import tarfile

PACKAGE = "waffle-upgrade-fixture"
REPOSITORY = "waffle-fixture"
PACKAGE_DIR = "usr/share/waffle-upgrade-test"
OLD = "waffle-runtime-legacy"
NEW = "waffle-runtime-current"
RUNTIME_VERSION = "1.0-1"
RUNTIMES = {OLD: b"original runtime\n", NEW: b"replacement runtime\n"}
VERSIONS = {f"{i}.0-1" for i in range(1, 7)}
DEPENDENCIES = {"3.0-1": OLD, "4.0-1": NEW, "5.0-1": NEW, "6.0-1": NEW}


def relationships(name: str, version: str) -> list[tuple[str, str, str]]:
    """Return paired .PKGINFO and repository fields for each fixed package."""
    if name == PACKAGE and version in VERSIONS:
        runtime = DEPENDENCIES.get(version)
        return [("depend", "DEPENDS", f"{runtime}>={RUNTIME_VERSION}")] if runtime else []
    if name in RUNTIMES and version == RUNTIME_VERSION:
        if name == NEW:
            return [("replaces", "REPLACES", OLD), ("conflict", "CONFLICTS", OLD)]
        return []
    raise ValueError("Unknown fixture package or version.")


def payload_path(name: str) -> str:
    if name == PACKAGE:
        return f"{PACKAGE_DIR}/payload.txt"
    if name in RUNTIMES:
        return f"{PACKAGE_DIR}/{name}.txt"
    raise ValueError("Unknown fixture payload.")


def archive_name(name: str, version: str) -> str:
    relationships(name, version)
    return f"{name}-{version}-any.pkg.tar.zst"


def package_info(name: str, version: str, installed_size: int) -> bytes:
    links = "".join(f"{key} = {value}\n" for key, _, value in relationships(name, version))
    return (
        f"pkgname = {name}\npkgbase = {name}\npkgver = {version}\n"
        "pkgdesc = Disposable authorized-upgrade fixture\n"
        "url = https://fixture.invalid\nbuilddate = 1730000000\n"
        "packager = Waffle validation fixture <fixture@invalid>\n"
        f"size = {installed_size}\narch = any\nlicense = MIT\n{links}"
    ).encode("ascii")


def add_member(archive: tarfile.TarFile, name: str, content: bytes | None) -> None:
    entry = tarfile.TarInfo(name)
    entry.uid = entry.gid = 0
    entry.uname = entry.gname = "root"
    entry.mtime = 1730000000
    entry.mode = 0o755 if content is None else 0o644
    entry.type = tarfile.DIRTYPE if content is None else tarfile.REGTYPE
    entry.size = 0 if content is None else len(content)
    archive.addfile(entry, None if content is None else io.BytesIO(content))


def package_tar(name: str, version: str, payload: bytes) -> bytes:
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        add_member(archive, ".PKGINFO", package_info(name, version, len(payload)))
        for path in ("usr", "usr/share", PACKAGE_DIR):
            add_member(archive, path, None)
        add_member(archive, payload_path(name), payload)
    return raw.getvalue()


def description(name: str, version: str, archive_size: int, digest: str,
                installed_size: int, signature: bytes) -> bytes:
    fields = [
        ("FILENAME", archive_name(name, version)), ("NAME", name), ("BASE", name),
        ("VERSION", version), ("DESC", "Disposable authorized-upgrade fixture"),
        ("CSIZE", str(archive_size)), ("ISIZE", str(installed_size)), ("SHA256SUM", digest),
        ("PGPSIG", base64.b64encode(signature).decode("ascii")), ("URL", "https://fixture.invalid"),
        ("ARCH", "any"), ("BUILDDATE", "1730000000"),
        ("PACKAGER", "Waffle validation fixture <fixture@invalid>"),
        ("LICENSE", "MIT"), ("XDATA", "pkgtype=pkg"),
    ]
    fields.extend((key, value) for _, key, value in relationships(name, version))
    return "".join(f"%{key}%\n{value}\n\n" for key, value in fields).encode("ascii")


def database_tar(version: str, contents: bytes, runtime_desc: bytes | None = None) -> bytes:
    relationships(PACKAGE, version)
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w:gz", format=tarfile.USTAR_FORMAT) as database:
        add_member(database, f"{PACKAGE}-{version}/desc", contents)
        if runtime_desc is not None:
            runtime = DEPENDENCIES[version]
            add_member(database, f"{runtime}-{RUNTIME_VERSION}/desc", runtime_desc)
    return raw.getvalue()


def expected_plan(version: str, digest: str, runtime_bytes: bytes) -> bytes:
    """The test's independent expectation for 2→3 or 3→4, including each digest."""
    if version not in ("3.0-1", "4.0-1") or not runtime_bytes:
        raise ValueError("Expected a dependency or replacement update.")
    old = "2.0-1" if version == "3.0-1" else "3.0-1"
    runtime = DEPENDENCIES[version]
    rows = [
        f"add\t{PACKAGE}\t{old}\t{version}\t{REPOSITORY}",
        f"add\t{runtime}\t\t{RUNTIME_VERSION}\t{REPOSITORY}",
        f"sha256\t{PACKAGE}\t{digest}",
        f"sha256\t{runtime}\t{hashlib.sha256(runtime_bytes).hexdigest()}",
    ]
    if runtime == NEW:
        rows.extend([f"remove\t{OLD}\t{RUNTIME_VERSION}", f"replace\t{OLD}\t{NEW}"])
    return ("\n".join(sorted(rows)) + "\n").encode("ascii")
