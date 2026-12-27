# WaffleOS implementation plan

This plan describes the development order, the reason for each stage and
its completion criteria. See [Testing](TESTING.md) for dated evidence.

## Baseline

Foundation 0.2.0 has eight Rust crates. Its API 2 client and daemon support
same-user Linux IPC, system information, scoped package catalogs and local
inventory. The Arch backend also lists cached updates and previews a full
upgrade. No daemon operation applies a package change.

The [25 October VM](validation/system-vm-upgrade-2026-10-25.json) installed,
upgraded and removed the Foundation package itself using pacman. The separate
[authorized upgrade guest](../validation/arch/README.md#authorized-upgrade-guest)
exercises a synthetic full upgrade through a test helper. Both use direct kernel
boot and ext4. GRUB, Btrfs, the desktop and the installer need separate tests.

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
Flatpak. The native adapter is test-only. The daemon remains read-only. See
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

**Current result** — The isolated [Flatpak test](TRANSACTIONS.md#signed-per-user-flatpak-guest)
exercises a private socket, reconnectable progress and libflatpak for a signed
app and runtime. It checks changed permissions and remote settings, an
external runtime removal, read-only inspection of interrupted operations,
failed downloads, quarantine across restart, fresh consent for a missing
app repair and separate verification of the original installation. The adapter is limited to the test account. Simultaneous
external writers and real-world permission combinations remain open.
Production client and daemon writes stay disabled.

## 5. Narrow privileged package boundary

**Build:** a small helper/system service with OS-authenticated callers and polkit
authorization for specific typed operations. Keep clients and the user daemon
unprivileged. Validate requests independently in the privileged component; no
client-provided approval flag, UID, command string or path grants authority.

**Why here:** the previous step must establish the transaction contract with
a real backend before the system accepts privileged requests.

**Done when:** authorized work succeeds, denied/cancelled authentication prevents
changes, and forged/malformed requests fail closed in native tests.

The [offline authorization test](validation/polkit-revalidation-2026-12-27.json)
covers caller identity, denied requests, early cancellation and dismissal
of an active challenge. Changing the signed database after a grant made
the review stale before execution. Two connections with overlapping
reviews produced one signed fixture commit. The dispatcher processed
requests serially. A production rule, actual desktop authentication,
parallel service dispatch and recovery remain separate work.

## 6. Pacman transactions

**Build:** install/remove/full upgrade using supported pacman/libalpm behavior,
signature verification, dependency resolution and database locking. Coordinate
Waffle work across users and detect external package activity. Never remove
another process's lock, bypass verification or create partial-upgrade workflows.
Test process ownership, space/network failures and interrupted transactions.

**Why here:** machine-wide changes require the authorization boundary first.

**Done when:** disposable VM tests cover successful operations and failure cases.
End-user upgrade release readiness also depends on recovery validation in step 10.

**Current result.** Arch updates and full-upgrade previews read cached data
through API 2. The VM-only helper tests approval binding, status, progress
and interruption handling. The [dependency and replacement guest](validation/signed-dependency-upgrade-2026-12-27.json)
verified two exact plans, package payloads, database integrity and exclusion
of a second approved request during a live commit. It exercises only the
fixed guest root. The [failure tests](validation/signed-upgrade-failures-2026-12-27.json)
also cover an exhausted filesystem before commit and a real unmanaged
file conflict during commit. Direct package selection, space exhaustion
during a write, system-wide coordination and recovery integrated with a
packaged service remain open.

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
- [x] Run portable and native Arch checks on [GitHub Actions](https://github.com/SushiCentral/WaffleOS/actions/runs/52004159957).
- [x] Add paged installed-package listing through API, engine, daemon and CLI.
- [x] Make Flatpak user/system scope explicit in configuration and results.
- [x] Verify real Flatpak cache behavior using a signed user-scope HTTP fixture
      with its loopback server stopped. The [system fixture](validation/flatpak-cached-2026-11-30.json)
      and [public Flathub check](validation/flathub-catalog-2026-11-30.json)
      record separate November runs.
- [x] Add Arch update listing and full-upgrade preview through API 2.
- [x] Compare Flatpak commit IDs and verify scope isolation with the same
      app and remote name present in [both installations](validation/system-vm-scope-upgrade-2026-12-27.json).
- [x] Add separate runtime update reads and a local list of apps that
      declare an exact runtime. Keep deployment and removal separate.
- [x] Check typed replies against the original operation, source, ID and page.
- [x] Keep the guest upgrade helper and delegated cgroup fixture separate from the package.
- [x] Record actual checks, outstanding gaps and the next implementation slice.

The [27 October report](SESSION_REPORT-2026-10-27.md) covers API 2 inventory and
packaging. The [follow-up](SESSION_REPORT-2026-10-27-transactions.md) records
the step 3 contract, simulated-backend tests and a failed package-upgrade
attempt. That attempt stopped before boot at Arch package signature checks.
The [December guest](validation/system-vm-upgrade-2026-12-26.json) completed
the installed API upgrade. [Testing](TESTING.md) tracks the combined checks.
All five GitHub jobs passed on `0aaf7e7`. Step 4 is in progress.

No dates are promised for later stages: completion gates determine readiness.
Snap, AUR integration, ARM64 releases, custom kernels/compositors and cloud
accounts remain deferred. See [ROADMAP.md](ROADMAP.md) for concise current status.
