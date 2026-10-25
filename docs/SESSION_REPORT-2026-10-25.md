# Staged Arch packaging — 25 October 2026

## Changes and files

Added `packaging/arch/PKGBUILD.in`, `packaging/systemd/waffled.service`, installed
usage notes in `packaging/USAGE.md`, source/license/staging tooling in
`scripts/arch_package.py`, native package validation in `scripts/validate_package.py`,
packaging boundary tests and `validation/arch/Dockerfile.package`. Rewrote the
packaging guide and updated README, architecture, development, security, testing,
roadmap and ADR-0005. Existing Rust code and lockfile are unchanged.

The local source snapshot includes a real SHA-256 checksum and manifest, with
no invented upstream URL. It excludes local backup/build data and source-control
state. The generated package contains two release binaries, opt-in user unit,
usage/config/security documentation, original Apache license/NOTICE, notices for
48 Linux normal/build dependencies and Rust standard-library notices. Selected
license expressions are reflected in package SPDX metadata.

## Verification

Native Arch makepkg runs as ordinary UID/GID 10001, using Rust/Cargo 1.99.1,
pacman 7.1.0, libalpm 16.0.1 and systemd 262 tools. The base environment is the
previously approved local Docker image. No new system prerequisites, package
installation, host mounts, privileged container, service enablement, Git commit,
push, remote or boot setting changes were made.

The native release workspace suite passed 23 Rust tests, with two opt-in backend
tests ignored by that suite. All 13 tooling safety tests pass on Windows and Linux.
The [passing evidence](validation/arch-package-2026-10-25.json) and
[dependency inventory](validation/arch-dependency-licenses-2026-10-25.json) are
retained. Formatting and Windows
Clippy with warnings denied also pass. The native package workflow is:

```sh
python scripts/validate_package.py
```

It runs makepkg build/check/package, inspects the archive using pacman's read-only
file-info query, verifies owner/mode/path constraints and dependency-notice hashes,
checks dynamic linkage and binary versions, and verifies user-unit syntax
offline. The actual extracted package binaries completed health, pacman search
and exact metadata requests over authenticated Linux IPC and cleaned up their
socket on shutdown.

The copied package, source archive, real-checksum PKGBUILD, `.SRCINFO`, manifest
and full native log are under `.local/arch-package/validated-2026-10-25/`. The
package SHA-256 was rechecked after copying. It contains 94 staged files plus
three makepkg metadata files. No release signature or reproducible-build claim
is made.

Earlier checks deliberately stopped on previously unreviewed dependency-license
expressions; explicit license choices corrected the inventory. An offline user
unit check initially failed without XDG_RUNTIME_DIR; it now uses a private
temporary runtime, without starting a systemd user manager. Failures are retained
as failed attempts, not counted as passes.

## Limitations and next steps

This is an unsigned local development package. Source archive normalization does
not prove binary reproducibility. The same-user service boundary and process-tree
limitations documented in SECURITY remain. No privileged package API was added.
The notice inventory is concrete but is not a legal/dependency-security audit or
an OS-image license inventory.

Follow-up validation later on 25 October completed the actual pacman install,
user-manager lifecycle, different-user/root denial, external lock preservation,
0.1.0→0.1.1 upgrade and removal in an isolated QEMU Arch guest. See
`validation/system-vm-upgrade-2026-10-25.json`. Live Flatpak remote/cache
integration, installer behavior, bootloader behavior, Btrfs recovery and
distribution upgrades remain unverified.

No new owner decision is required for source/staging work. Actual VM access and
host-changing package transactions need the authorization specified in the build
brief. Independently selected choices are one local package, checksum-bound
source snapshots, an opt-in user unit, no automatic service actions, and explicit
reviewed dependency-license selections.
