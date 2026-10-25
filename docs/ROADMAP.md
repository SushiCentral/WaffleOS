# Roadmap

## Implemented

- Seven small working crates: shared errors/version, strict configuration,
  structured logging, typed API, engine, client and daemon.
- Read-only protocol and package adapter fixtures, bounded output and requests,
  deterministic result caps, partial provider errors and concurrent-query refusal.
- Linux-only same-user IPC implementation, restrictive runtime/socket checks,
  signal shutdown and socket lifecycle tests, now passed in native Arch userspace.
- Native pacman and explicitly configured Flatpak catalog adapters, disabled on
  non-Arch hosts; pacman native integration passes. Recorded Flatpak 1.18.4
  signed-local-repository output passes; positive cached integration is unverified.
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
- The 0.1.0→0.1.1 Arch package lifecycle passed in an isolated QEMU TCG guest:
  no automatic service start/enable, actual user-manager reads, cross-user/root
  denial, pacman-lock preservation, explicit service lifecycle, reinstall,
  upgrade without automatic restart, and package removal. See
  `docs/validation/system-vm-upgrade-2026-10-25.json`.

## Partial / next

1. Run opt-in Flatpak integration against an explicitly selected existing remote;
   record live fixtures and cache/network behavior. No remote was added silently.
2. Extend process-group cancellation to cgroup/transaction ownership before
   permitting mutations or claiming transactional recovery; detached processes
   and actual transaction interruption remain outside the current read-only tests.
3. Design/test a narrow privileged helper, OS authorization and consent binding,
   system-wide transaction coordination and verified install/remove semantics.

## Planned / deferred

Installed-item listing, progress events, Store/Hub/Settings Qt clients, design
tokens, local AI, tested release channels, Calamares branding, KDE/Wayland image,
GRUB boot, tested Btrfs recovery, reproducible images, ARM64 evaluation, optional
advanced AUR handling and Snap evaluation. No production ISO precedes meaningful
service/package tests. Upstream Arch rolling behavior is unchanged.
