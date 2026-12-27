# SPDX-License-Identifier: Apache-2.0
"""Exercise full-system dependency installs and replacements in the signed guest."""
from __future__ import annotations

import os
from pathlib import Path

import vm_upgrade_packages as packages


def prepare(fixture, helper: Path, version: str, package: tuple) -> bytes:
    fixture.require_guest()
    fixture.require(version in ("3.0-1", "4.0-1"), "Invalid dependency case.")
    runtime = packages.DEPENDENCIES[version]
    archive = fixture.runtime_archive(runtime)
    expected = packages.expected_plan(version, package[2], archive.read_bytes())
    contents = fixture.database_desc(version, *package)
    fixture.write_signed_metadata(version, contents)
    before = fixture.snapshot((fixture.BASE,))
    preview = fixture.run([str(helper), "--preview-approved"], user="waffle")
    fixture.require(preview.stdout == expected and not preview.stderr,
                    f"Unexpected signed dependency plan for {version}.")
    ordinary = fixture.run([str(helper)], user="waffle")
    rows = expected.splitlines(keepends=True)
    fixture.require(ordinary.stdout == b"".join(row for row in rows if not row.startswith(b"sha256\t"))
                    and not ordinary.stderr and before == fixture.snapshot((fixture.BASE,)),
                    "Dependency previews disagree or changed the isolated package state.")

    # A subset of the exact approved rows must never authorize the full transaction.
    required = [f"{key}\t{runtime}\t".encode("ascii") for key in ("add", "sha256")]
    if runtime == packages.NEW:
        required.extend((b"remove\t", b"replace\t"))
    for omitted in required:
        partial = b"".join(row for row in rows if not row.startswith(omitted))
        fixture.require(0 < len(partial) < len(expected), "Missing expected review row.")
        fixture.assert_progress_rejected_without_changes(helper, partial, fixture.STATUS_STALE)

    cached = fixture.CACHEDIR / archive.name
    held = fixture.CACHEDIR / "held-runtime"
    fixture.require(not os.path.lexists(held), "Unexpected held dependency.")
    cached.rename(held)
    try:
        fixture.assert_progress_rejected_without_changes(helper, expected, fixture.STATUS_UNAVAILABLE)
    finally:
        held.rename(cached)
    fixture.require(before == fixture.snapshot((fixture.BASE,)),
                    "Partial approval or missing runtime changed state.")

    if runtime == packages.OLD:
        # Simulate a signed catalog omitting an app's dependency metadata.
        # The single-app preview alone must not permit deployment.
        line = f"%DEPENDS%\n{runtime}>={packages.RUNTIME_VERSION}\n\n".encode("ascii")
        fixture.require(contents.count(line) == 1, "Missing dependency fixture metadata.")
        try:
            fixture.write_signed_metadata(version, contents.replace(line, b""))
            single = fixture.approved_plan(helper, "waffle", "2.0-1", version, package[2])
            fixture.assert_progress_rejected_without_changes(helper, single, fixture.STATUS_UNAVAILABLE)
            fixture.write_signed_metadata(version, contents, include_runtime=False)
            broken = fixture.snapshot((fixture.BASE,))
            preview = fixture.run([str(helper), "--preview-approved"], user="waffle", ok=False)
            fixture.require(preview.returncode == fixture.STATUS_RESOLUTION and not preview.stdout,
                            "Missing dependency yielded an approved plan.")
            fixture.assert_progress_rejected_without_changes(helper, expected, fixture.STATUS_RESOLUTION)
            fixture.require(broken == fixture.snapshot((fixture.BASE,)), "Resolution failure changed state.")
        finally:
            fixture.write_signed_metadata(version, contents)
    fixture.require(fixture.JOURNAL.read_bytes() == b"committed\n" and not fixture.LOCK.exists()
                    and not fixture.JOURNAL_TEMP.exists(), "Dependency refusal left pending work.")
    return expected


def verify(fixture, version: str) -> dict:
    fixture.require_guest()
    runtime = packages.DEPENDENCIES[version]
    previous = packages.NEW if runtime == packages.OLD else packages.OLD
    output = fixture.run(["/usr/bin/pacman", "--config", str(fixture.CONFIG), "-Q"])
    installed = sorted(output.stdout.decode("ascii").splitlines())
    fixture.require(installed == sorted([f"{packages.PACKAGE} {version}", f"{runtime} {packages.RUNTIME_VERSION}"]),
                    "Installed dependency set differs from the reviewed upgrade.")
    current = fixture.ROOT_DIR / packages.payload_path(runtime)
    fixture.require(current.is_file() and not current.is_symlink()
                    and current.read_bytes() == packages.RUNTIMES[runtime]
                    and not os.path.lexists(fixture.ROOT_DIR / packages.payload_path(previous)),
                    "Runtime payload or removal did not match the reviewed plan.")
    # libalpm's native consistency check, including dependencies and conflicts.
    audit = fixture.run(["/usr/bin/pacman", "--config", str(fixture.CONFIG), "-Dk"])
    fixture.require(not audit.stderr, "Native consistency check reported a problem.")
    return {"runtime": runtime, "verified_packages": 2, "native_database_check": "passed",
            "missing_cache_refused": True, "partial_review_refused": True,
            "removed": previous if runtime == packages.NEW else None,
            "reviewed_rows": 6 if runtime == packages.NEW else 4}
