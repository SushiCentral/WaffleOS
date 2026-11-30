# Roadmap

## Implemented

- Read-only Arch installed-package listing through the CLI and v1 API.
- Read-only Arch update listing from existing cached repository data.
- Full Arch upgrade preview resolved from cached package metadata.
- A VM-only authorized-upgrade prototype passed an offline Arch QEMU test.
  It verifies scoped sudo, stale approvals and changed digests, external
  lock preservation, and recovery refusal after an interrupted commit.
- The VM helper reports read-only transaction status and recovery guidance.
  The Arch QEMU fixture verifies idle, busy, committed, interrupted and partial
  journal observations without changing the underlying files.
- The VM helper streams versioned progress for approved upgrades. A completed
  commit reports `committed` after journal persistence and lock release. The
  status command can confirm the outcome when the stream ends early.
- The VM-only `wafflectl vm-upgrade` command shows live progress and uses the
  transaction status report to explain an incomplete stream. Arch QEMU verifies
  a confirmed commit, stale approval after a previous commit, and recovery
  reporting after the helper is interrupted.

- Seven small working crates: shared errors/version, strict configuration,
  structured logging, typed API, engine, client and daemon.
- Read-only protocol and package adapter fixtures, bounded output and requests,
  deterministic result caps, partial provider errors and concurrent-query refusal.
- Linux-only same-user IPC implementation, restrictive runtime/socket checks,
  signal shutdown and socket lifecycle tests, now passed in native Arch userspace.
- Native pacman and explicitly configured Flatpak catalog adapters, disabled on
  non-Arch hosts. Native pacman integration passes. Flatpak 1.18.6 cached
  search and metadata pass through the engine and CLI/daemon against a signed
  synthetic remote after its loopback server stops.
- Public Flathub validation passed on Arch with a warmed cache, including after
  the container lost network access. An empty cache produced structured search
  and metadata errors. The test preserved the [remote configuration](validation/flathub-catalog-2026-11-30.json).
- Apache 2.0 license, inherited Cargo metadata, SPDX source headers and notices.
- Read-only Arch validation runner and an isolated non-root container recipe;
  23 native Rust tests, 5 runner safety tests, real pacman integration and actual
  CLI/daemon read/lifecycle smoke checks pass. Recorded pacman fixtures are included.
- Local Arch source bundle with checksummed PKGBUILD, release build/tests, staged
  binaries and docs, per-user unit, and 48-dependency plus Rust standard-library
  notice collection. Archive and packaged-binary execution passed in Arch userspace.
- Version 0.1.1 adds dedicated backend process groups and native tests proving
  timeout, output overflow and cancellation stop both leader and descendant.
  Its release package passed 25 Rust tests; 18 current tooling safety tests pass
  on Windows and Arch, and Windows passes 22 Rust tests.
- The [QEMU cgroup v2 prototype](validation/backend-cgroup-2026-11-30.json)
  stopped detached backend descendants and removed each command cgroup after
  successful completion, timeout, output overflow, and cancellation.
- The 0.1.0→0.1.1 Arch package lifecycle passed in an isolated QEMU TCG guest:
  no automatic service start/enable, actual user-manager reads, cross-user/root
  denial, pacman-lock preservation, explicit service lifecycle, reinstall,
  upgrade without automatic restart, and package removal. See
  `docs/validation/system-vm-upgrade-2026-10-25.json`.

## Partial / next

1. Integrate delegated cgroup ownership with the packaged service and define
   transaction ownership before enabling production mutations.
2. Design/test a narrow privileged helper, OS authorization and consent binding,
   system-wide transaction coordination and verified install/remove semantics.

## Planned / deferred

Production progress events, Store/Hub/Settings Qt clients, design
tokens, local AI, tested release channels, Calamares branding, KDE/Wayland image,
GRUB boot, tested Btrfs recovery, reproducible images, ARM64 evaluation, optional
advanced AUR handling and Snap evaluation. No production ISO precedes meaningful
service/package tests. Upstream Arch rolling behavior is unchanged.
