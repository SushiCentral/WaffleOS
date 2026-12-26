# Transaction-contract follow-up — 27 October 2026

## Result and reason for this stage

Implemented the internal transaction contract from step 3 of the
[implementation plan](IMPLEMENTATION_PLAN.md). This establishes exact review,
consent, retry, cancellation and interruption semantics before adding native
package writes. The eight-crate workspace remains on the 0.2.0 development line,
API 2. The actual daemon still exposes only reads and advertises mutations false.
No privileged helper or native transaction backend was added.

## Implemented

- `waffle-transactions`: validated per-user Flatpak intents, complete normalized
  app/runtime plans, exact old/new commits, origin, sizes and before/after sandbox
  permissions. System/pacman scope is refused before backend resolution.
- Prepare/review/status/approve/cancel/execute library methods. Retry keys return
  existing work; consent binds a specific revision; changed plans need new review.
- One coordinator-owned worker at a time. A client disappearing cannot cancel
  execution. Once execution may have begun, cancellation is refused. Backend
  refusal, verified success and uncertain/possibly partial changes stay distinct.
- A Linux-only durable journal: private modes/ownership, link rejection, exclusive
  file lock, bounded append/replay and synchronous persistence before backend
  execution. Corrupt or torn history fails closed. Unknown outcomes block new
  work, including requests under a fresh key. There is no bypass/reset API.
- Restart invalidates pending approval and turns executing records into unknown
  outcomes. Injected journal failures before/after execution fail closed; raw
  backend diagnostics do not enter persistent client-facing state.

The adapter boundary requires independent validation/coordination and exact plan
comparison at the actual commit boundary. These requirements are not established
for native Flatpak yet. [TRANSACTIONS.md](TRANSACTIONS.md) and
[ADR 0008](decisions/ADR-0008-transaction-review-and-durability.md) explain the
contract, state transitions, limits and remaining gates.

## Checks actually run

| Check | Result |
| --- | --- |
| Windows Rust/Cargo 1.94.1, locked workspace suite | 44 passed |
| Windows transaction-contract suite | 14 passed, included above |
| Native Arch Rust/Cargo 1.99.1, ordinary UID, network-isolated container | 50 Rust tests passed |
| Native transaction-contract suite | 17 passed, included above; three Linux journal tests |
| Python tooling/host-refusal checks, Windows and Arch | 22 passed on each |
| Formatting, all-target Clippy with warnings denied, locked builds | Passed on Windows and Arch |
| Linux-target all-target Clippy with Rust 1.94.1 on Windows | Passed; compile/lint only, no Linux execution |
| Native pacman search/metadata/inventory | Passed |
| Native Flatpak installed-scope reads | Passed against empty installations |
| Real API 2 client/daemon inventory/protocol/lifecycle smoke | Passed; 285 system packages, first page 100 |

[Native evidence](validation/transactions-native-2026-10-27.json) records actual
tool versions, checks and read-only observations. Package outcomes in the new
transaction tests are simulated; journal I/O/locks and runtime-shutdown recovery
are real. No physical power-loss, native mutation or package-recovery claim follows.

## Upgrade validation follow-up

The VM harness now preserves the matching old client across an API upgrade,
checks both directions of API-version refusal around the explicit restart and
reads paged inventory from the upgraded daemon. It uses the previously validated
0.1.1 and 0.2.0 local archives, not rebuilt or relabeled packages. The 0.2.0
archive is the earlier read/inventory snapshot, before the separate unlinked
transaction library was added.

The first fresh provisioning attempt failed closed on Arch package signature
checks before any guest packages were installed. Inspection found the container
image retained public keyring data while its local master secret was absent.
The harness initializes only the disposable container keyring and populates
the packaged Arch trust roots before provisioning. That alone did not resolve
the failure. Direct verification of the cached kernel with its repository
signature passed, so pacman's signature-handling path is under investigation.
Signature checking remains enabled. Keyring setup follows the documented
[pacman-key initialization/population operations](https://man.archlinux.org/man/pacman-key.8.en).
Subsequent attempts preloaded the repository-supplied detached signatures and
separated downloading into another pacman process. Required verification still
failed; the download-only phase also failed before any install phase could run.
Standalone GnuPG and pacman verification of the cached kernel passed under the
required signature policy, including an isolated database-only diagnostic
reinstall. That does not establish successful full-root provisioning. The
underlying pacman/GPGME bootstrap failure remains unresolved.

No guest booted and no 0.1.1-to-0.2.0 upgrade executed in this follow-up. See the
[failed provisioning record](validation/system-vm-api2-provision-failed-2026-10-27.json).
Logs and temporary test recipes remain under ignored `.local` storage and in
stopped disposable containers. The last passing installed upgrade remains the
25 October 0.1.0-to-0.1.1 report; the 0.2.0 package has build/archive/extracted
binary validation, not an installed-VM pass.

## Next feature

First resolve the VM bootstrap failure with signature policy intact and rerun
the package/API upgrade check. Step 4 is then a native per-user Flatpak
transaction adapter in a disposable VM. It
must prove complete dependency/permission plans, commit-boundary comparison,
verified resulting state, backend ownership and reconciliation of uncertain
outcomes. Then connect typed operations to authenticated daemon/client IPC.
System-scope authorization, pacman writes, Store UI and OS images follow later.

Changes are local on E:. No commit, GitHub push or release was performed in this
follow-up. Hosted CI still requires a user-authorized push.
