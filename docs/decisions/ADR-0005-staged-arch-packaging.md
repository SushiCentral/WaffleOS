# ADR-0005: Local source bundle, staged package and opt-in user unit

Status: Implemented on 25 October 2026; native outcomes recorded in TESTING.

## Decision

Build the existing read-only binaries as one `waffle-foundation` Arch package.
Use a local source snapshot with a real SHA-256 checksum and generated PKGBUILD,
since there is no repository remote, published source tarball or signed release
to reference. Include current uncommitted source, normalized archive metadata,
the committed-intended Cargo.lock and a manifest of the snapshot. Do not invent
an upstream URL, publish an AUR recipe or bypass source integrity checks.

Build/test as an ordinary user. Only makepkg's normal fakeroot staging simulates
root file ownership for the archive. Validate the archive as data, stage checked
regular files into a temporary root, and run the packaged binaries directly.
Neither packaging script installs a package or changes the live pacman database.

## Service integration

Ship `/usr/lib/systemd/user/waffled.service`, explicitly opt-in. No root unit,
install hook, preset or enablement link is shipped. Keep default configuration
read-only, with Flatpak disabled. Do not add `RuntimeDirectory=` cleanup of the
private child; let the daemon retain its inode-checked socket cleanup and never
recursively remove an existing runtime directory. Request conservative per-user
restrictions and control-group termination without promising their actual runtime
enforcement until tested in a VM with a systemd user manager.

## Licensing

Collect the resolved Linux normal/build dependency closure of the binaries;
include build dependencies conservatively and exclude dev-only edges. Preserve
upstream SPDX expressions and all discovered root/license-directory notices,
record selected alternatives and hashes, and stop on new unreviewed expressions
or missing texts. Include Arch Rust standard-library notices separately. Do not
claim that this inventory covers every runtime system library or a whole OS image.

## Consequences

The package is a local unsigned development artifact. A passing stage does not
establish pacman install/remove, service startup, cross-user isolation, upgrade
behavior, full reproducibility or a production release. Those remain explicit
VM/release checkpoints. Actual installation and removal are documented as actions
in a separately authorized disposable VM, never automatic build steps.
