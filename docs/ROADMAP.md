# Roadmap

The detailed sequence, rationale and completion gates are in
[IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md). Current source is Foundation
0.2.0 / API 2; historical evidence below retains the version it actually tested.

## Current development batch

- Read-only installed inventory through typed API, engine, daemon and CLI, with
  bounded pages, live-state offsets and explicit partial-provider failures.
- Local pacman name/version identities with unknown origins preserved as null.
- Explicit Flatpak system/user scope in configuration and returned identities;
  local inventory works without a catalog remote, and catalogs stay opt-in.
- Protocol 2 deliberately rejects protocol 1; upgrades need matching binaries and
  an explicit daemon restart. No mutation operations or privileges were added.
- Windows/Linux minimum/stable Rust and native Arch GitHub workflow authored;
  hosted execution is pending a user-authorized push. See TESTING for local runs.
- Signed synthetic user-scope HTTP catalog/cache passed through the real adapter
  and client/daemon with the fixture server stopped. Custom XDG cache location
  survives backend environment filtering. Public/system catalog checks remain.
- Internal transaction review/state coordinator and durable Linux journal,
  tested with simulated backends. Consent binds an exact plan revision; changed
  plans need review and uncertain outcomes quarantine new execution. The daemon
  has no writable operation. See [TRANSACTIONS.md](TRANSACTIONS.md).

## Previously verified foundation (through 0.1.1)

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

The 27 October API-upgrade VM attempt failed before boot during required
pacman/GPGME verification in container provisioning. Resolve that test-environment
failure and rerun the installed 0.1.1-to-0.2.0 upgrade before native writable-VM
work. See [the follow-up report](SESSION_REPORT-2026-10-27-transactions.md).

1. Extend signed synthetic user-scope cache evidence to explicitly selected
   existing public/system catalogs, without silently changing remote configuration.
2. Extend process-group cancellation to cgroup/transaction ownership before
   permitting mutations or claiming transactional recovery; detached processes
   and actual transaction interruption remain outside the current read-only tests.
3. Implement a native per-user Flatpak transaction adapter with atomic review
   comparison, verified results and reconciliation in a disposable VM, then expose
   authenticated writable operations. The contract's simulated tests already pass.
4. Design/test a narrow privileged helper, OS authorization and consent binding,
   system-wide transaction coordination and verified install/remove semantics.

## Planned / deferred

Streaming progress events, richer application metadata, update discovery, Store/Hub/Settings Qt clients, design
tokens, local AI, tested release channels, Calamares branding, KDE/Wayland image,
GRUB boot, tested Btrfs recovery, reproducible images, ARM64 evaluation, optional
advanced AUR handling and Snap evaluation. No production ISO precedes meaningful
service/package tests. Upstream Arch rolling behavior is unchanged.
