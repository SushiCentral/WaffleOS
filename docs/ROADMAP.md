# Roadmap

The detailed sequence, rationale and completion gates are in
[IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md). Current source is Foundation
0.2.0 / API 2. See [Testing](TESTING.md) for results by version and date.

## Current development batch

- Read-only installed inventory through typed API, engine, daemon and CLI, with
  bounded pages, live-state offsets and explicit partial-provider failures.
- Local pacman name/version identities with unknown origins preserved as null.
- Explicit Flatpak system/user scope in configuration and returned identities;
  local inventory works without a catalog remote, and catalogs stay opt-in.
- Read-only Arch update listing and full-upgrade preview from cached repository
  data. The preview reports upgrades, dependency additions, removals and
  replacements without applying the plan.
- `waffle-client updates flatpak` checks application updates for the configured
  remote and installation. `waffle-client update-info flatpak ID` compares
  the full deployed and cached commits for one exact app. The `runtime`
  argument on both commands selects runtime refs separately.
  `runtime-apps flatpak ID` lists local apps declaring a runtime. The client also
  validates reply identities, provider selection and pagination.
- Protocol 2 rejects protocol 1. Update the client and daemon together, then
  explicitly restart the daemon. All daemon operations remain read-only.
- The [GitHub workflow](https://github.com/SushiCentral/WaffleOS/actions/runs/52187986338)
  passed all five jobs at `c21f63b`, covering Windows and Ubuntu on Rust 1.94.1
  and stable, plus native Arch and a signed Flatpak cache.
- Signed synthetic user-scope HTTP catalog/cache passed through the real adapter
  and client/daemon with the fixture server stopped. Custom XDG cache location
  survives backend environment filtering. The separate 30 November run covered
  system catalogs and a warmed Flathub cache.
- Internal transaction review/state coordinator and durable Linux journal,
  with portable mocks and an isolated real Flatpak fixture. Consent binds an
  exact plan revision. Changed plans need review and uncertain outcomes
  block further execution. The daemon
  has no writable operation. See [TRANSACTIONS.md](TRANSACTIONS.md).
- The [0.1.1 to 0.2.0 package upgrade](validation/system-vm-upgrade-2026-12-27.json)
  passed in an isolated Arch guest. The old service stayed active until
  restart. Both clients refused incompatible API versions.

## Disposable VM experiments

- The [shared runtime guest](TESTING.md#shared-flatpak-runtime-checklist)
  verified a user app declaring a system-only runtime. Exact lookups stayed
  within the selected installation. A system query can return zero declaring
  apps while a user app still depends on that runtime.

- The [signed Flatpak lifecycle](../validation/arch/README.md#per-user-flatpak-transaction-guest)
  uses an ordinary test account and a private installation. The test covers a
  runtime dependency, stale consent, changed sandbox permissions, progress
  after reconnecting, a lost journal acknowledgement and partial deployment.
  A separate repair review can finish the missing app. The original install
  still needs verification before ordinary requests resume.
  The guest is independent of the production API 2 daemon.

- The [polkit guest](validation/polkit-revalidation-2026-12-27.json) binds a
  one-time plan review to the sending D-Bus connection and its UNIX user.
  Denial, early cancellation and dismissal of a live challenge left the
  fixture unchanged. A signed repository change after a grant blocked the
  commit. Two overlapping reviews allowed one commit and refused replay.
  Desktop authentication and parallel dispatch remain open.
- A VM-only authorized-upgrade prototype passed an offline Arch QEMU test.
  It verifies package and database signatures, scoped sudo, stale approvals and changed digests, external
  lock preservation, and recovery refusal after an interrupted commit.
  A [signed dependency run](validation/signed-dependency-upgrade-2026-12-27.json)
  added a runtime, replaced it on the next upgrade and refused a competing
  writer while the original process held the database lock.
- The VM helper reports read-only transaction status and recovery guidance.
  The Arch QEMU fixture verifies idle, busy, committed, interrupted and partial
  journal observations without changing the underlying files.
- The VM helper streams versioned progress for approved upgrades. A completed
  commit reports `committed` after journal persistence and lock release. The
  status command reports lock and journal observations when the stream ends
  early.
- The VM-only `wafflectl vm-upgrade` command shows live progress and uses the
  transaction status report to explain an incomplete stream. Arch QEMU verifies
  a confirmed commit, stale approval after a previous commit, and recovery
  reporting after the helper is interrupted. An older committed journal entry
  cannot confirm that the current invocation succeeded.
- The [QEMU cgroup v2 prototype](validation/backend-cgroup-2026-12-27.json)
  stopped detached backend descendants and removed each command cgroup after
  successful completion, timeout, output overflow and cancellation.

These [guest fixtures](../validation/arch/README.md) use their own helpers or
test binaries. The normal Arch package runs the read-only daemon.

## Previously verified foundation (through 0.1.1)

- Read-only Arch installed-package listing through the CLI and v1 API. API 2
  replaces the original single, capped response with source-aware pages.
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
  Its release package passed 25 Rust tests. At that checkpoint 18 tooling
  tests passed on Windows and Arch, and Windows passed 22 Rust tests.
- The 0.1.0→0.1.1 Arch package lifecycle passed in an isolated QEMU TCG guest:
  no automatic service start/enable, actual user-manager reads, cross-user/root
  denial, pacman-lock preservation, explicit service lifecycle, reinstall,
  upgrade without automatic restart, and package removal. See
  [the package lifecycle report](validation/system-vm-upgrade-2026-10-25.json).

## Partial / next

1. Repeat the installed package lifecycle and API transition tests before releases.
   The [27 October attempt](SESSION_REPORT-2026-10-27-transactions.md) stopped
   before boot. The [December rerun](TESTING.md) completed the transition.
2. Keep [same-name installation checks](validation/system-vm-runtime-upgrade-2026-12-27.json)
   and the shared runtime fixture in package validation. Cover stale
   catalogs, disappearing remotes and unavailable runtimes next.
3. Exercise the packaged reader's per-command control groups across more user
   sessions. Define independent transaction ownership, interruption handling
   and recovery before enabling production mutations.
4. Extend per-user Flatpak review and reconciliation beyond the fixed test
   repository. Verify coordination during deployment, handle partial changes
   beyond an absent app and cover more permission overrides before exposing writable
   operations to production clients.
5. Design and test a narrow privileged helper, OS authorization and consent binding,
   system-wide transaction coordination and verified install/remove semantics.

## Planned / deferred

Production progress events, richer application metadata, Flatpak
runtime deployment, Store/Hub/Settings Qt clients, design tokens, local AI, tested
release channels, Calamares branding, KDE/Wayland image,
GRUB boot, tested Btrfs recovery, reproducible images, ARM64 evaluation, optional
advanced AUR handling and Snap evaluation. No production ISO precedes meaningful
service/package tests. Upstream Arch rolling behavior is unchanged.
