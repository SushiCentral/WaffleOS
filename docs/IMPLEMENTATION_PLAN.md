# WaffleOS implementation plan

Updated: 27 October 2026. This document records the agreed development order,
the reason for each stage, and its completion gate. Later stages are planned,
not implemented capabilities. Evidence belongs in [TESTING.md](TESTING.md).

## Baseline

Foundation 0.1.1 has a seven-crate Rust workspace, authenticated same-user Linux
IPC, health/system information, pacman search/metadata, basic Flatpak catalog
parsing, an Arch development package, and recorded container/VM validation.
The 25 October VM installed, upgraded, and removed the Waffle package using
pacman; Waffle's own API does not yet perform package mutations. That VM used a
direct kernel boot and ext4, so it proves no GRUB/Btrfs/desktop/installer result.

## 1. Dependable development baseline

**Build:** reconcile status documentation and introduce least-privilege GitHub
checks for formatting, Clippy, locked builds, Rust tests and Python safety tests.
Check the minimum supported Rust version and native Arch behavior. Require VM
package lifecycle evidence for releases rather than every documentation change.

**Why first:** later work needs accurate assumptions and automatic regression
checks. Retain historical evidence with explicit version/date labels.

**Done when:** a fresh checkout passes documented checks and each capability is
accurately labeled as implemented, partial, planned, or not tested.

## 2. Complete package information

**Build:** installed-item inventory, explicit Flatpak installation scope, stable
package identities, bounded/paged responses, and real catalog/cache integration.
Report unknown repository origin honestly for installed pacman packages. Later
enrich application metadata with descriptions/icons from validated sources.

**Why here:** the Store and transaction planner need to know what exists, what is
installed, and which exact source/scope the user selected.

**Done when:** the diagnostic client can search, inspect, and enumerate installed
items against real backends; cache/network behavior and failures are documented.

## 3. Transaction contracts

**Build:** typed prepare/review/approve/execute/status operations, dependency and
scope review, transaction IDs, bounded progress and persistent state sufficient
for reconnecting clients. Revalidate the actual plan before execution; changed
plans require renewed review. Define safe cancellation boundaries and uncertain
outcomes. Never equate killing a subprocess with recovering a transaction.

**Why here:** define installation semantics before exposing writable operations.

**Done when:** mocks cover success, refusal, stale plans, duplicate requests,
disconnects and interrupted execution without adding a privileged shell API.

**Current result:** the separate `waffle-transactions` library implements typed
review/consent/status/cancel/execute methods, coordinator-owned workers, bounded
persistent phases and conservative restart handling. Portable and Linux journal
tests exercise this gate with simulated backends. Scope is initially per-user
Flatpak. No native transaction backend or daemon write operation exists. See
[TRANSACTIONS.md](TRANSACTIONS.md) for the exact contract and remaining native
revalidation, ownership and reconciliation gates before enabling writes.

## 4. Writable Flatpak slice

**Build:** install/update/remove a test app in a disposable VM account, initially
using per-user Flatpak. Exercise real dependency, download, progress and failure
behavior. Repository setup remains a separate visible action. Reuse Flatpak's
authorization facilities when adding system-scope operations.

**Why here:** validate real transactions with less privileged code before pacman.

**Done when:** Waffle's API changes and verifies the test application's state and
reports failures accurately. This differs from merely installing Waffle itself.

## 5. Narrow privileged package boundary

**Build:** a small helper/system service with OS-authenticated callers and polkit
authorization for specific typed operations. Keep clients and the user daemon
unprivileged. Validate requests independently in the privileged component; no
client-provided approval flag, UID, command string or path grants authority.

**Why here:** real Flatpak work has already exercised the transaction contract.

**Done when:** authorized work succeeds, denied/cancelled authentication prevents
changes, and forged/malformed requests fail closed in native tests.

## 6. Pacman transactions

**Build:** install/remove/full upgrade using supported pacman/libalpm behavior,
signature verification, dependency resolution and database locking. Coordinate
Waffle work across users and detect external package activity. Never remove
another process's lock, bypass verification or create partial-upgrade workflows.
Test process ownership, space/network failures and interrupted transactions.

**Why here:** machine-wide changes require the authorization boundary first.

**Done when:** disposable VM tests cover successful operations and failure cases.
End-user upgrade release readiness also depends on recovery validation in step 10.

## 7. Waffle Store

**Build:** Qt/QML search, details, installed applications, review, progress,
removal and actionable errors through the client API. Display source and scope.
Introduce reusable design primitives, keyboard access and scaling here.

**Why here:** the UI becomes a consumer of working, tested operations.

**Done when:** a user can find, install, launch, update and remove supported apps
in the test desktop without terminal instructions.

## 8. KDE desktop experience

**Build:** coherent Plasma/Wayland session defaults, panels, launcher, shortcuts,
notifications, lock screen, appearance, default apps and first-login guidance.
Reuse KDE infrastructure and test session startup, scaling and multiple displays.

**Why here:** real application workflows now inform desktop design.

**Done when:** a clean VM login produces a consistent, functional Waffle desktop.

## 9. Hub and Settings

**Build:** focused application/settings discovery and explicit actions; add file
search with visible indexing scope. Introduce Super+Space after shortcut checks.
Provide coherent settings entry points, reusing KDE tools, NetworkManager and
BlueZ where appropriate. AI is a later optional consumer of the same APIs.

**Why here:** a working desktop reveals which workflows need Waffle interfaces.

**Done when:** everyday controls are discoverable and usable without the terminal.

## 10. Boot and recovery

**Build:** a dedicated installed-VM Btrfs/GRUB layout, snapshot coverage/retention,
space handling, boot recovery and external-media recovery. Coordinate the package
database, kernel and boot files, including files outside a root snapshot. Treat
personal-data backup separately from system rollback.

**Why here:** installation exposes users to boot/update failures we must handle.

**Done when:** deliberately broken test installations recover to a bootable,
internally consistent state using documented procedures.

## 11. Development image and installer

**Build:** x86-64 image with the tested desktop, Waffle packages, networking,
Calamares and recovery tools. Begin with UEFI and a dedicated virtual disk; verify
partitioning, Btrfs, bootloader, user creation, locale and first boot. Test
encrypted installs and complex disk layouts before broader distribution.

**Why here:** deploy a configuration whose desktop and recovery already work.

**Done when:** the image boots, installs, boots without installation media and
supports the established recovery workflow.

## 12. Release engineering and limited alpha

**Build:** signed packages/images, manifests, inventories, checksums, release
notes, repeatable build instructions and tested update paths. Extend QA to
selected physical machines. Upstream Arch remains rolling; a tested system-wide
channel needs coherent repository snapshots and complete upgrade validation.

**Why here:** a public OS needs sustainable delivery, maintenance and diagnostics.

**Done when:** external testers can install, update, report problems and recover
using published artifacts and instructions. Make reproducibility claims only
after independent builds demonstrate them.

## 13. Optional local-first AI

**Build:** explain settings, find apps, interpret user-selected diagnostics and
propose typed actions. Use the same policy, transaction planning and consent as
other clients. Make model/resource use and diagnostic sharing visible. Core
desktop functionality remains available without AI or a cloud account.

**Why here:** reliable system capabilities provide useful, bounded AI actions.

**Done when:** the assistant can explain/propose supported operations without
gaining more authority than the user-facing applications.

## Current implementation batch

- [x] Reconcile current documentation and preserve dated evidence.
- [x] Add portable and native Arch checks (workflow authored; hosted run pending push).
- [x] Add paged installed-package listing through API, engine, daemon and CLI.
- [x] Make Flatpak user/system scope explicit in configuration and results.
- [x] Verify real Flatpak cache behavior using a signed user-scope HTTP fixture
      with its loopback server stopped; public/system catalogs remain unverified.
- [x] Record actual checks, outstanding gaps and the next implementation slice.

This batch implements the 0.2.0 development line / API 2. See the
[27 October report](SESSION_REPORT-2026-10-27.md) for exact outcomes, limitations
and locally retained package artifacts. GitHub execution and an installed
0.1.x-to-0.2.0 VM upgrade are separate validations. The attempted VM upgrade
failed before boot at required Arch package signature checks during provisioning;
see the [follow-up report](SESSION_REPORT-2026-10-27-transactions.md). The step 3 internal contract
and simulated-backend tests are implemented in a follow-up batch. Step 4 native
per-user Flatpak execution is the next feature stage; API 2 remains read-only.

No dates are promised for later stages: completion gates determine readiness.
Snap, AUR integration, ARM64 releases, custom kernels/compositors and cloud
accounts remain deferred. See [ROADMAP.md](ROADMAP.md) for concise current status.
