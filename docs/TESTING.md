# Testing and evidence

## Reading the evidence

Each run below records one version, toolchain and test environment. The October
API 2 work and November Arch experiments developed independently. Their original
test counts describe those revisions. For the combined workspace, run the
[development checks](DEVELOPMENT.md#checks) and [native validation](../validation/arch/README.md).
The installed package upgrade, synthetic full-system upgrade, delegated
cgroup and signed user Flatpak tests each run in separate guests.

## Shared Flatpak runtime checklist

This checkpoint covers Foundation 0.2.0 and API 2. The public daemon remains
read-only. A user app can depend on a runtime installed for the whole system.
A list of system apps alone cannot tell us whether that runtime is safe to remove.

### Completed

- [x] Integrate the Desktop and Code-iplier changes. Both histories are in
  `c21f63b`. All [five hosted jobs](https://github.com/SushiCentral/WaffleOS/actions/runs/52187986338)
  passed on that revision, including native Arch and both Rust versions on
  Windows and Ubuntu.
- [x] Verify the packaged service in a [640 MiB Arch guest](validation/system-vm-shared-runtime-2026-12-27.json).
  After the 0.1.1 to 0.2.0 upgrade, incompatible clients were refused and
  an explicit restart activated API 2. The service matched all 250 pacman
  entries across pages of 100, 100 and 50. Reinstall and removal passed.
- [x] Install a signed user app with its runtime present only system-wide.
  The Flatpak CLI independently confirmed placement. Waffle found one user app
  declaring the runtime and zero system apps declaring it. Both exact lookups
  in the wrong installation failed. All ten commit identities stayed unchanged.
  The guest checked metadata and did not launch the app.
- [x] Check the signing key, scope and saved report for regressions. The
  first setup attempt lost the signing fingerprint. After the fix, a new
  guest passed. On `d09e7aa`, all 121 Python tests passed on Arch. Windows
  passed 120 and skipped the POSIX file-lock test, which passed on Arch.
- [x] Exercise [interrupted installs and repair](validation/flatpak-repair-2026-12-27.json)
  and [authorization revalidation](validation/polkit-revalidation-2026-12-27.json)
  in separate disposable guests. These experiments used test repositories
  and authorization rules.

The guest used runner tree `6841a1e9b32fcf0c903af3bdc72e0c12e40fc087`.
The saved report and its regression checks brought the tested tree to
`5fc343e0d1d63e160c4bef9c09e4dc8f627c6028`. The guest reused the
[0.1.1 and 0.2.0 development archives](validation/system-vm-runtime-upgrade-2026-12-27.json).
No product binary or API changed in this checkpoint.

### Next steps

1. [ ] Finish the stale-catalog guest. Confirm the cached result stays stable
   offline and changes only after an explicit native refresh. Four mock tests
   passed separately. The guest was interrupted before it produced a verdict.
2. [ ] Compile and run the missing-remote Rust regression. Remove the remote
   between the inventory and comparison reads and require an explicit failure.
   This and the stale-catalog experiment are outside `d09e7aa`.
3. [ ] Test competing writers, service restarts and changes during repair.
   Require new consent whenever the reviewed state changes.
4. [ ] Validate real authorization, recovery and transaction ownership before
   enabling package changes through the production service.
5. [ ] Follow the [roadmap](ROADMAP.md) for desktop clients, release signing,
   installer, boot and recovery tests. The guest booted directly into Linux
   on ext4. GRUB, Btrfs rollback and an installable ISO remain unverified.

## Runtime checks and package build — 27 December 2026

The [clean development package](validation/arch-runtime-package-2026-12-27.json)
from `dd479ee` passed the release check with 118 Rust tests and 105 Python
tests. Its 98-file manifest included notices for 48 Rust dependencies. The
staged daemon returned the expected error for both update lists and both
exact commit queries when a remote was absent. The unsigned local package
has SHA-256 `98bff99f8ed32c412d4e62c72125c8f07f8386a1001b828892951863ae5874fd`.

The [installed upgrade](validation/system-vm-runtime-upgrade-2026-12-27.json)
verified that exact archive in an offline 640 MiB guest. The API 1 and 2
clients refused mismatched daemons. An explicit restart activated 0.2.0.
With both servers offline, the packaged reader matched all eight deployed
and cached commits for the same app and runtime in two signed installations.
An empty system installation returned no direct app declarations. After
seeding both scopes, each returned one. Cross-scope and wrong-kind lookups
failed. All deployed commits stayed unchanged. The guest removed the package
after testing the service lifecycle and reinstallation. TCG-specific read
timeouts applied only in the guest.

The [full inventory rerun](validation/system-vm-paged-inventory-2026-12-27.json)
used the same archives. All 250 installed names and versions matched
an independent pacman query on pages of 100, 100 and 50. The outer
runner checked the original package hashes, the API transition, the
service lifecycle, every page count and both Flatpak installations.
The replay tests reject an incomplete first-page-only result.

The [polkit revalidation guest](validation/polkit-revalidation-2026-12-27.json)
recorded denial, early cancellation, dismissal and two grants. The first
grant became stale when the signed database changed before execution.
Reusing that review failed. Two connections held valid reviews for the
same initial state. One grant committed the fixture once. The other
review then failed as stale before another policy check. The serialized
guest dispatcher used a process-scoped dismissal agent and no credentials.

## Recovery and packaged reads — 27 December 2026

The [Arch container](validation/flatpak-repair-container-2026-12-27.json)
and [systemd guest](validation/flatpak-repair-2026-12-27.json) each ran the
signed user Flatpak lifecycle through an interrupted installation. After a
restart, the test required new consent, downloaded just the missing app,
verified the existing runtime and reconciled the original operation. This
used a synthetic repository and a test-only socket.

The [fresh package](validation/system-vm-delegated-2026-12-27.json) and
[0.1.1 to 0.2.0 upgrade](validation/system-vm-upgrade-2026-12-27.json)
boots both observed a pacman read in a delegated child cgroup. The child
had no new privileges and its group disappeared while the daemon stayed
alive. The upgrade refused incompatible clients, waited for an explicit
restart and paged through 144 installed packages. Both tests used local
development archives on an ext4 QEMU disk. Neither tested a release image.

The [delegated cgroup test](validation/backend-cgroup-2026-12-27.json)
ran under a transient systemd unit as the ordinary test user. Detached
descendants were removed on completion, timeout, overflow and cancellation.

A [clean makepkg build](validation/arch-package-2026-12-27.json) passed
the exact manifest and unit checks, including 98 archive files and notices
for 48 dependencies. Its SHA-256 matches the archive used for the
[repeat API upgrade](validation/system-vm-manifest-upgrade-2026-12-27.json).
The [follow-up container](validation/flatpak-reviewed-2026-12-27.json)
covered full-plan approval, omitted-permission refusal, per-ref deltas
and separate app and global override checks.

The [staged container test](validation/flatpak-staged-container-2026-12-27.json)
and [768 MiB guest](validation/flatpak-staged-vm-2026-12-27.json) completed
all 18 phases. A separate Flatpak process wrote an override while the
fixture server was sending an update. The test service stopped before
deployment. The installed commit stayed unchanged, and an interrupted
install could still be repaired and reconciled across service restarts.
The two runs used the private transaction test service.

The [native Arch run](validation/arch-runtime-reads-2026-12-27.json)
checked that local runtime declarations were readable without a selected
remote and that update queries reported the unavailable catalog. The
[signed empty installation](validation/flatpak-runtime-cache-2026-12-27.json)
returned zero candidates for both types. In the
[signed user installation](validation/flatpak-runtime-comparison-2026-12-27.json),
the public daemon returned one app and one runtime update. The client
matched all four commit IDs against the independent CLI, identified the
app declaring that runtime and refused lookups of the wrong kind.
The server was stopped during these reads.

The [20-stage install test](validation/flatpak-staged-install-container-2026-12-27.json)
extends staged downloads to installs and repairs. Refusing the app payload
left zero refs installed. A new review allowed a complete download, then
the worker exited after deploying the runtime. The service detected that
partial state after restart and required a separate review to install the
cached app. The original record required its own verification.

The [640 MiB systemd guest](validation/flatpak-staged-install-vm-2026-12-27.json)
confirmed all 20 stages and seven progress samples. It also checked
filesystem denial for the second user and rejection of a root connection
before any request. A previous run refused a repair during revalidation.
The new implementation gives the inventory check and resolver separate
30-second limits and keeps the original blocked if either read stalls.

Three API 2 checks cover `waffle-client updates flatpak`. With
[no remote](validation/arch-app-updates-2026-12-27.json), the client received
`backend_unavailable`. With a [signed user catalog and no app installed](validation/flatpak-empty-updates-2026-12-27.json)
it received an empty list. With [one pending update](validation/flatpak-update-candidates-2026-12-27.json),
it returned the right app and two distinct commit prefixes. The validator
compared each with a full commit obtained from Flatpak, then verified that
both identities stayed unchanged. Both synthetic servers were stopped for
the reads. A cold cache may behave differently.

A [new package build](validation/arch-app-package-2026-12-27.json) from
`8a0668e` passed the manifest, license and native read checks. The
[installed upgrade test](validation/system-vm-app-upgrade-2026-12-27.json)
used the same SHA-256 for 0.2.0. After upgrading 0.1.1 and explicitly
restarting the service, API 2 returned a 100-item page from 250 packages.
The system installation had no apps and refused the absent remote.
The user installation had one signed synthetic app with an update. The
validator observed the Flatpak subprocess inside the delegated cgroup,
checked cleanup, verified both commit identities and removed the package.

The [full commit check](validation/flatpak-exact-comparison-2026-12-27.json)
at `6872de7` verified both IDs against the independent CLI and rejected
a different branch. A [clean build](validation/arch-scope-package-2026-12-27.json)
passed 109 Rust tests in makepkg and the exact 98-file package check.
The [two-scope VM](validation/system-vm-scope-upgrade-2026-12-27.json)
at `2560b35` upgraded 0.1.1 to that exact development archive. After the
initial empty system check, it installed a second signed copy under the
same remote name and app ID. All four distinct commit IDs matched the
correct scope and were unchanged after the tests. Both servers were
stopped, and the packaged service cleaned up both readers. The test
completed the explicit restart, cross-version refusals and removal.

The [signed upgrade guest](validation/vm-authorized-upgrade-2026-12-27.json)
uses a disposable signing identity and a separate public keyring. It rejected
missing and mismatched package and database signatures before the commit
journal or progress stream started. It also checked changed approvals, the
database lock, a stalled reader, interrupted commits and explicit recovery
status. Only the guest's synthetic repository and package payload were signed.

The [signed cache test](validation/signed-cache-guard-2026-12-27.json)
kept the package and approval unchanged while generating a new signed
database with an incorrect package signature, compressed size, installed
size or architecture. Each mismatch and a removed cached archive stopped
the helper before journal creation or progress. The later valid commit
and both interruption paths still passed.

The [signed dependency upgrade](validation/signed-dependency-upgrade-2026-12-27.json)
then exercised a package that gained a runtime in version 3 and replaced
it in version 4. Both approvals included each package digest. Dropping an
addition, removal, replacement or dependency digest was refused. The helper
also refused a hidden dependency, an unsatisfied dependency and a missing
runtime archive. Both successful upgrades passed `pacman -Dk` and exact
package and file checks. A competing approved request exited with code 25,
emitted zero events and left the first process and both original marker
files in place. The interruption and recovery checks ran in the same boot.

The [512 MiB signed-upgrade guest](validation/signed-upgrade-failures-2026-12-27.json)
ran two failure cases on private copies of the fixture. With zero free
blocks the helper refused the plan before progress or a journal change.
An unmanaged file caused libalpm to reject the commit. The file and
database stayed intact. The journal recorded failure, a retry was blocked
and the guest CLI returned recovery exit 5. The original installation
then completed dependency, replacement and interruption checks.

The [polkit guest](validation/polkit-upgrade-2026-12-27.json) used real
system bus peers with a test-only rule. An unrelated account was denied,
a pre-cancelled authorization check returned cancellation and the allowed
account committed one signed synthetic upgrade. The test also verified
disconnection, duplicate reviews, same-UID token reuse from another connection,
malformed calls, plan tampering, a changed signed repository and replay.
No desktop authentication dialog ran.

The [follow-up guest](validation/polkit-dismiss-2026-12-27.json) also
registered a cancellation-only agent scoped to the requesting process.
Polkit started the challenge and reported its dismissal. The agent neither
requested credentials nor performed authentication. Package and journal
snapshots stayed unchanged, the old approval failed on replay and a new
request committed exactly once under the separate fixture rule.

## Signed user Flatpak guest — 26 December 2026

The [guest report](validation/flatpak-transactions-http-2026-12-26.json)
covers `17d4ae7`. QEMU booted a private Arch installation with no network
adapter, kernel 7.2.11-arch1-1 and Flatpak 1.18.4. A separate setup unit created
a signed repository for the test user. Waffle compared exact plans and
installed both app and runtime. The following checks passed.

- A plan missing its runtime was rejected. A new app commit added network
  access and required a second review. The previous approval was refused.
- A deliberate HTTP 404 after approval blocked more work. Verification found
  the original deployment intact. A new request needed new consent.
- The successful install and update reported 396,771 and 394,246 bytes
  transferred. The HTTP fixture served 393,748 and 393,602 payload bytes.
  These counters measure different things. Removal transferred zero bytes.
- App-only removal preserved the runtime. Injecting a lost final journal
  write caused quarantine after restart. Reconciliation verified the full
  result, persisted it, and did not repeat removal.

The earlier file-backed guest also passed with zero HTTP transfer. The HTTP
run uses a loopback-only repository and the signed Arch package snapshot.
The root preparation hooks for temporary files, the journal catalog and
the default initramfs reported errors in the container chroot. The test
runner's separately built initramfs booted successfully. Bubblewrap warned
about missing namespaces during preliminary Docker probes. The guest ran
without changing any host namespace or privilege settings.

## Hosted checks on the merged workspace — 26 December 2026

[GitHub Actions run 52004159957](https://github.com/SushiCentral/WaffleOS/actions/runs/52004159957)
passed all five jobs for the push of `0aaf7e7` to `main`. Windows and
Ubuntu each passed on Rust 1.94.1 and stable. Native Arch reads, daemon
lifecycle and the signed Flatpak cache passed in the isolated container.
This result covers the merge before the Step 4 work. Guest tests run separately.

## Combined Foundation 0.2.0 and API 2 — 26 December 2026

The local merge `d069418` includes the Desktop transaction and inventory work
and both commits from PR #1. The figures below count each suite once. Several
checks run again during package and cache validation.

| Environment | Result |
| --- | --- |
| Windows, Rust 1.94.1 | Formatting, Clippy with warnings denied, locked build, 57 default tests and 8 optional CLI tests passed. The x86-64 GNU/Linux workspace also passed cross-target type checking. |
| Python 3.13 on Windows and 3.14 on Arch | 35 tooling tests passed on each. |
| [Arch, Rust 1.99.1](validation/arch-native-system-cache-2026-12-26.json) | 65 default Rust tests, 8 VM CLI tests, 3 opt-in pacman checks and 2 opt-in Flatpak checks passed. The sixth opt-in check ran in the cgroup guest. |
| [Arch, Rust 1.101.0](validation/arch-native-ci-2026-12-26.json) | The Arch CI commands passed locally with 288 installed packages and a [signed user cache](validation/flatpak-user-ci-2026-12-26.json) on Flatpak 1.18.6. |
| Native package reads | All 309 pacman entries matched across four pages. Cached updates and a resolved preview matched pacman. The database snapshot was unchanged. Offline ALPM fixtures covered dependencies, replacements, conflicts, invalid signatures, locks and missing data. |
| Signed Flatpak cache | Both [user](validation/flatpak-user-cache-2026-12-26.json) and [system](validation/arch-native-system-cache-2026-12-26.json) catalogs worked after the loopback server stopped. Both installed-app inventories were empty. |
| [Public Flathub](validation/flathub-catalog-2026-12-26.json) | A warmed 3,608-row catalog matched byte for byte after disconnecting the container. The packaged daemon and client returned search results and metadata without changing the remote configuration. |
| [Arch package](validation/arch-package-2026-12-26.json) | The release build, 65 Rust tests, 35 tooling tests, license hashes for 48 dependencies, ELF linkage, offline unit verification and staged client, daemon and preview reads passed. |
| [Installed package guest](validation/system-vm-upgrade-2026-12-26.json) | Installation, systemd user checks, peer denial, external lock preservation, reinstall, 0.1.1 to 0.2.0 upgrade, cross-version refusals, explicit restart, paged inventory and removal passed. |
| [Authorized upgrade guest](validation/vm-authorized-upgrade-2026-12-26.json) | The synthetic Arch upgrade, stale and altered approvals, scoped access, interrupted commits, recovery status and lock preservation passed. A separate C smoke test injected a directory read failure and verified rejection. |
| [Cgroup guest](validation/backend-cgroup-2026-12-26.json) | One delegated cgroup v2 test verified cleanup after leader exit, timeout, overflow and cancellation. |

The package came from a 103-file source bundle whose files matched the merge.
The two experimental guest binaries used the same source as the merge. They
were staged before the unrelated transaction coordinator retry fix. The fix
and its concurrent retry test ran on Windows, native Arch and in the release
package checks. Transaction execution in that library still uses simulated
backends. The guest-only Arch helper is separate.

A user-scope smoke run timed out during concurrent builds. It passed on
rerun with the same deadlines and fewer competing jobs. A manual copy of
the debug client and daemon alone lacked their preview helper. The offline
Flathub check used the complete package with the companion helper.

The newer Arch image used local tags to preserve earlier test images.
A mirror timeout required a retry. A keyring post-install hook warned about
a missing local secret key. Package signature checks stayed enabled.
Pausing the first run during guest tests caused a timeout. The complete
rerun passed with one Cargo job, 1.25 CPUs, 1,792 MiB of memory and no
external network. These are local checks of the Arch workflow.

The QEMU runs used unprivileged software emulation without guest networking.
The guest root used signed Arch packages from the 26 October snapshot,
the matching 7.2.11 kernel and the runner's separate initramfs. Some chroot
post-install hooks reported missing virtual filesystems or catalog entries.
The VM booted with the separately generated initramfs. The first lifecycle
attempt timed out querying the old daemon while the CI image was still
unpacking. A fresh guest using the same package hashes and deadlines passed
in isolation. The installed 0.2.0 service returned 100 of 144 packages on
the first page. Both clients refused an incompatible service.

The local tests do not cover GitHub-hosted runners, a signed Waffle release,
a desktop session or installation on physical hardware.

## Arch upgrades and backend cleanup on Foundation 0.1.1 — 30 November 2026

The [signed HTTP fixture](validation/flatpak-cached-2026-11-30.json) reports
38 Rust tests, 23 Python tests and four opt-in native checks. On Arch with
Flatpak 1.18.6, it warmed the ordinary user's cache from a system remote over
loopback in a network-isolated container. The real CLI returned the same row
after the server stopped. The native engine and client/daemon passed search
and exact metadata checks. In the same run, pacman listed 288 installed packages
and no available updates. The preview reported no changes, left database bytes
unchanged and passed the separate synthetic libalpm fixtures.

The [public Flathub run](validation/flathub-catalog-2026-11-30.json) loaded
3,574 catalog rows from the existing signed system remote. Waffle found GNOME
Calculator and retrieved exact metadata before and after disconnecting the
container. Raw cached output matched across the outage. An empty cache returned
`backend_failure` for both requests. Remote configuration stayed unchanged and
the test installed no Flatpak apps or runtimes.

The [cgroup v2 guest](validation/backend-cgroup-2026-11-30.json) stopped
detached descendants after leader exit, timeout, output overflow and cancellation.
Each command's cgroup was removed before the unit stopped. This used explicit
delegation inside QEMU. The packaged daemon uses process groups.
The separate [authorized upgrade experiment](../validation/arch/README.md#authorized-upgrade-guest)
exercises approval, progress and interruption handling inside a synthetic
guest package database. Its helper is excluded from the Arch package.

## Transaction-contract follow-up — 27 October 2026

The separate `waffle-transactions` library passed **14 portable tests on Windows**
and **17 on native Arch**, including three Linux journal tests. The full workspace
passed **44 Rust tests on Windows** and **50 on Arch**, with **22 Python tooling
tests** on each. Formatting, Clippy with warnings denied and locked builds passed.
Linux-target all-target Clippy also passed under Rust 1.94.1 on Windows, checking
the minimum-version Linux journal code without claiming runtime execution.
The Arch run used an ordinary UID in a network-isolated container and additionally
passed real pacman integration, Flatpak installed-scope reads and client/daemon
inventory/protocol/lifecycle smoke checks. See
[native evidence](validation/transactions-native-2026-10-27.json).

Coverage includes missing/stale consent, changed dependencies/origin/permissions,
commit-boundary changes, duplicate requests, reconnects, concurrency, safe
cancellation, backend panic/refusal/uncertainty, failed planning, capacity, journal
failure before/after execution, legal replay and restart invalidation. Linux adds
real private-file locks, mode/link refusal, torn/oversized-record rejection and
runtime shutdown with an executing entry on disk, recovered as uncertain.

These are simulated package backends. The file journal is real, but no package
transaction is performed. Physical power loss, native transaction recovery,
backend atomic plan enforcement, privileged authorization and production writable
IPC remain untested. [TRANSACTIONS.md](TRANSACTIONS.md) defines the remaining gate.

The 0.1.1-to-0.2.0 VM upgrade attempt failed during container Arch-root
provisioning on required pacman/GPGME signature checks. No guest booted and the
upgrade did not execute. Keyring initialization, preloaded repository signatures
and a separate download phase did not resolve it. Standalone cached-kernel
verification passed but is not a bootstrap/VM pass. See
[failed evidence](validation/system-vm-api2-provision-failed-2026-10-27.json) and
[follow-up report](SESSION_REPORT-2026-10-27-transactions.md).

## Foundation 0.2.0 / API 2 — 27 October 2026

| Actually executed check | Result |
| --- | --- |
| Windows Rust/Cargo 1.94.1 formatting, all-target Clippy and locked build | Passed |
| Windows locked workspace Rust suite | 30 passed |
| Python tooling/fixture boundary suite | 22 passed on Windows and native Arch |
| Native Arch formatting, Clippy, locked build and Rust suite | Passed; 33 Rust tests, 3 opt-in tests excluded from normal suite |
| Explicit pacman search/metadata and installed-inventory pages | Passed |
| Explicit Flatpak local installed inventory, system and user scopes | Passed against empty installations; non-empty parser behavior covered by fixtures |
| Real client/daemon inventory, scope, permissions, malformed/version rejection and shutdown | Passed |
| Signed synthetic user-scope HTTP catalog with server stopped before cached reads | Passed through native adapter and real client/daemon |
| Checked-in Docker/CI-equivalent build and runtime commands | Passed locally; runtime used network=none, no host/socket mounts or published ports |
| 0.2.0 makepkg release suite, archive/notices/linkage and extracted binaries | Passed; 33 Rust tests, 22 Python tests, packaged inventory/read path |
| Workflow YAML parse and local Markdown links | Passed |
| Actual GitHub-hosted workflow execution | Not run; workflow is local pending an authorized push |
| Installed 0.1.x-to-0.2.0 upgrade, systemd manager enforcement on 0.2.0 | Not run; older 0.1.1 evidence below is version-specific |

See [native evidence](validation/arch-native-0.2.0-2026-10-27.json) and
[signed cache evidence](validation/flatpak-cache-0.2.0-2026-10-27.json). The final
native report enumerated 285 system packages, with 100 on the first page and
verified non-overlapping subsequent pages. Flatpak installed sets were empty;
the signed catalog application was not installed and no runtime was downloaded.
The [0.2.0 package evidence](validation/arch-package-0.2.0-2026-10-27.json)
records the exact archive checksum and inspected staged binaries. No package
was installed or service enabled by this packaging run. Its copied archive hash
was rechecked; local artifacts are under the ignored
`.local/arch-package/validated-0.2.0-2026-10-27/` directory.

The Windows checks for this revision were

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python -m unittest discover -s scripts/tests -v
```

The native CI commands in the 27 October workflow were exercised
locally using the checked-in Dockerfile and Dockerfile.flatpak. Image builds
installed dependencies/fetched locked crates inside disposable images. Execution
used ordinary UID/GID 10001 with no external network. Normal native validation
opted into pacman and Flatpak inventory tests; the separate signed fixture opted
into cached catalog/metadata after warming and stopping its loopback server.
`remote-add` can itself populate a cache: the initial cached observation is not
proof of an empty-cache state. Preserving XDG_CACHE_HOME makes the Rust backends
use the fixture's actual private cache rather than an accidental default cache.

The earlier file-remote failure remains historical evidence. A first attempt at
the new isolated-HOME fixture was stopped because Cargo's default cache location
changed with HOME; the harness now preserves CARGO_HOME and requires offline
Cargo. Subsequent standalone and CI-equivalent runs passed. No public remote was
added, no signature bypass was used, and private test keys remain ignored.

This establishes the synthetic user-cache path, not Flathub/public catalog
compatibility, system-scope positive cache behavior, app/runtime installation,
recovery or an OS image. API 2 requires matching binaries and explicit service
restart; the updated VM upgrade harness retains the previous matching client
when checking that a protocol-changing package upgrade does not restart a daemon.
That new installed upgrade still needs its own execution.

The [implementation plan](IMPLEMENTATION_PLAN.md) and
[inventory/scope decision](decisions/ADR-0007-installed-inventory-and-scope.md)
explain the feature boundaries and remaining stages.

## Foundation 0.1.1 — validation, 25 October 2026

| Actually executed check | Result |
| --- | --- |
| Windows formatting and all-target Clippy, warnings denied | Passed |
| Windows locked workspace tests | 22 passed |
| Arch formatting, Clippy and locked debug build | Passed |
| Arch release workspace tests inside makepkg | 25 passed, 2 opt-in backend tests ignored |
| Latest Python tooling safety suite, Windows and Arch | 18 passed on each |
| Explicit native pacman search/exact metadata integration | Passed |
| Actual client, daemon, permissions, malformed protocol and shutdown | Passed in Arch userspace |
| Backend timeout, output overflow and cancellation with a real descendant | All three stop leader and descendant |
| Arch 0.1.1 package build, archive/notice checks and staged binary reads | Passed |
| Direct-kernel Arch boot and package lifecycle in unprivileged QEMU TCG | Passed: clean install, user service and reads, cross-user/root denial, pacman-lock preservation, enable/restart/stop/start/disable/reinstall, 0.1.0→0.1.1 upgrade and removal |
| Flatpak 1.18.4 signed local repository CLI and recorded parser fixture | Passed |
| Flatpak cached native integration against that file remote | Failed: no per-user cached summary |

The [native runner evidence](validation/arch-native-0.1.1-2026-10-25.json)
records the debug run before the additional recorded Flatpak fixture test.
The [release package evidence](validation/arch-package-0.1.1-2026-10-25.json)
and [notice inventory](validation/arch-dependency-licenses-0.1.1-2026-10-25.json)
describe the exact built artifact. Its makepkg safety suite had 16 tests; the
two additional guest-refusal checks subsequently passed on both hosts.

The [disposable VM report](validation/system-vm-upgrade-2026-10-25.json) records
the successful Arch 7.2.11, pacman 7.1.0, systemd 262 and QEMU 11.1.2 run. The
guest directly installed the supplied 0.1.0 package, upgraded to 0.1.1, then
removed it. Its QEMU serial log is retained in the ignored local `.local/`
directory. TCG-only user-manager deadlines and service start-counter resets are
test-harness settings; product defaults and the packaged unit were unchanged.

Native tools: Rust/Cargo 1.99.1, pacman 7.1.0/libalpm 16.0.1, systemd 262.1,
Flatpak 1.18.4. The read-only container runs as UID/GID 10001. Prerequisites
were installed only inside the authorized disposable containers. No production
package mutation endpoint was added. Current locked tests and Clippy commands
remain the ones documented below; the full Linux suite now requires Python for
the subprocess fixture, never for production backend selection.

The [Flatpak fixture](validation/flatpak-local-fixture-2026-10-25.json) records
a synthetic application exported through the real signed CLI pipeline. No
application/runtime was installed. The [failed cached run](validation/flatpak-cached-failed-2026-10-25.json)
is retained as a failure. The 30 November HTTP fixture above exercised a
different transport and cache setup.

Keep detached-process/cgroup ownership, real external transaction races,
privileged authorization/consent, mutation interruption/recovery, signed release
repositories and distribution upgrades separate from read-only tests. Direct
kernel boot on an ext4 test disk establishes no GRUB, Btrfs rollback, installer,
KDE/Wayland or production image result.

The sections below retain earlier run records and original coverage notes.
Statements such as "not executed" in those historical sections describe those
earlier checkpoints; the current results above supersede them where tested.

## Earlier staged packaging 0.1.0 — 25 October 2026

The new local Arch recipe builds and stages the release binaries, user unit,
documentation, 48 dependency notices and Rust standard-library notices. Validation
runs without installing a package or enabling a service. See
[packaging](../packaging/README.md) for exact commands and prerequisites.

Actually executed:

- Windows `python -m unittest discover -s scripts/tests -v`: 13 safety tests passed.
  Tests cover deterministic source checksums, private/cache exclusions, dev-only
  dependency exclusion, license selection/failure, tampered notices, stage path
  refusal and bounded native-runner cleanup.
- Windows `cargo fmt --all -- --check` and
  `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed.
- Native makepkg release build and `cargo test --release --locked --workspace`:
  23 passed; the two opt-in backend tests remain ignored in this suite.
- Native makepkg's packaging safety suite, archive generation and inspection,
  pacman's read-only archive info query, dependency-notice hashes, dynamic linkage,
  binary versions, user-unit offline verification and direct packaged-binary
  health/pacman search/metadata/shutdown checks: passed.

The final native safety suite passed all 13 tests. Package inspection also checked
that SPDX metadata matches the selected licenses. Generated `.SRCINFO` is saved
beside the PKGBUILD. The [passing package evidence](validation/arch-package-2026-10-25.json)
records the archive SHA-256, 97 regular archive files (including three package
metadata files), 48 dependency records, compiler/backend versions and limitations.
The [dependency inventory](validation/arch-dependency-licenses-2026-10-25.json)
includes upstream expressions, selections and hashes; notice texts themselves
are inside the package. The copied archive's hash was verified on Windows.

The collector stopped the first attempt on an unreviewed upstream license
expression; explicit choices were reviewed and added. A later offline user-unit
check lacked a runtime directory; a temporary private runtime fixed it. Earlier
failed attempts are retained locally and are not counted as passes. No root
package install/remove or systemd user-manager startup is established by this
workflow. Docker's native environment remained the approved 21 October Arch
image with Rust/Cargo 1.99.1, pacman 7.1.0 and systemd 262 tools.

The current native package evidence and reviewed dependency inventory are saved
with the session's artifacts; the final source archive, package bytes and build
log are under `.local/arch-package/validated-2026-10-25/`. Actual VM installation, systemd enforcement,
upgrade/removal and live Flatpak are still future checks.

## First native validation — 21 October 2026

The owner authorized Docker startup and a complete reinstall after the old
installation failed. Docker Desktop 4.96.0 / Linux engine 29.9.1 now works in
per-user WSL2 mode. The stopped prior VM disk was copied and SHA-256 verified,
with settings/client configuration retained in ignored local backup storage.

Original Waffle code/documentation now use Apache 2.0. All seven Cargo packages
report `Apache-2.0`; third-party licensing remains separate.

| Final check actually run | Outcome |
| --- | --- |
| Windows `cargo fmt --all -- --check` | Pass |
| Windows `cargo clippy --workspace --all-targets --locked -- -D warnings` | Pass |
| Windows `cargo test --workspace --locked` | 21 passed, 0 failed |
| Linux-target Clippy on Windows | Pass; compile/lint only |
| Native Arch runner safety tests | 5 passed |
| Native Arch formatting / all-target Clippy / locked build | Pass |
| Native Arch `cargo test --workspace --locked` | 23 passed, 0 failed; 2 opt-in integration tests ignored |
| Explicit native pacman integration | 1 passed, 0 failed |
| Real CLI -> authenticated Unix socket -> daemon -> pacman | Pass |
| 0600 socket, 0700 runtime, malformed/version/spoofed/oversized requests | Pass |
| Duplicate startup, SIGTERM/SIGINT, restart, inode cleanup, path collision, unsafe runtime | Pass |
| Live Flatpak, full VM, systemd session, actual cross-user denial | Not tested |

Native environment: ordinary UID/GID 10001, x86-64 Arch userspace, Rust/Cargo
1.99.1, pacman 7.1.0 / libalpm 16.0.1, Docker Linux containers under WSL2. No host
workspace mount, Docker socket mount, published port or added capability was used.
The base image digest is pinned; rolling package repositories prevent a claim of
bit-for-bit reproducibility.

The actual runner command was `python scripts/validate_arch.py`. See the
[runner guide](../validation/arch/README.md) and [machine-readable passing evidence](validation/arch-2026-10-21.json).
Complete local logs remain in `.local/validation/`. Evidence timestamps are UTC;
the successful runs occurred after midnight on 21 October in Asia/Calcutta.

A first container attempt failed before checks because its workspace directory
was root-owned. Explicit directory ownership fixed that environment error. A
native process test also now uses metadata semantics when checking failed exits,
separate from pacman's documented empty-search exit behavior. These corrections
are not counted as earlier passes.

Recorded [pacman fixtures](../crates/waffle-package-engine/tests/fixtures/README.md)
contain actual selected fields for core/bash 5.3.20-1. Their new regression test
passed on both Windows and Arch. Existing Flatpak fixtures are synthetic; no
remote was silently added for testing.

### Remaining validation

The VM milestone now covers direct-kernel boot, systemd user sessions,
different-user/root denial, a preserved external pacman lock, and package/service
lifecycle. The commands and initial baseline below are retained as historical
evidence. Statements about tests not run in that baseline describe the first
session only; the current result table above supersedes them.

## Session: 20–21 October 2026

Host: Windows 10.0.26200, PowerShell 7.6.5, stable Rust/Cargo 1.94.1,
`x86_64-pc-windows-msvc`. Initially empty directory: no branch, manifests, tests
or license. Git was initialized on `main` without commits or remotes.

| Check actually run | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | Pass on Windows |
| `cargo test --workspace` | Pass: 20 unit tests; 0 failures |
| `cargo build --workspace --locked` | Pass on Windows |
| `cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --locked` | Pass: compile only |
| `cargo clippy --workspace --all-targets --target x86_64-unknown-linux-gnu -- -D warnings` | Pass: compile/lint only |
| `target/debug/waffled.exe --version` | Exit 0, `waffled 0.1.0` |
| `target/debug/waffle-client.exe --version` | Exit 0, `waffle-client 0.1.0` |
| `target/debug/waffled.exe --config examples/waffled.toml` | Expected exit 1: Linux credentials required |
| `target/debug/waffle-client.exe health` | Expected exit 1: Linux transport required |
| Project text and local Markdown link inspection | Pass: 42 files, no whitespace or broken-link findings |

Cargo fetched Rust dependencies and created Cargo.lock for version control.
`rustup target add x86_64-unknown-linux-gnu` added user-level compiler libraries
for Linux cross-checking. No system package/service was installed or started.
Docker's Linux engine was unavailable, so no Linux runtime environment was used.

The first test run caught extra fields being accepted on parameterless enum
operations. Empty struct variants now enforce strict fields, and the regression
passes. Linux Clippy also caught a cleanup style warning; it was fixed before
the final successful check. Earlier failures are not represented as final passes.

### Coverage exercised in the first session

- Configuration defaults, partial files, bounds, unknown keys, bad level/remote,
  missing file, oversized input and non-echoing errors.
- Shared error display/version, client deadline bounds, unsupported-host refusal,
  CLI rejection of mutations/unknown sources.
- Versioned decoding, malformed data, unknown operations, identity spoofing
  fields, unsupported versions, response serialization and bounded framing.
- Pacman and Flatpak search/metadata with fixtures through the real adapters.
- Empty results, partial provider failures, unavailable/timed-out/failed mocks,
  hostile output and invalid identifiers, exact package identity, result caps.
- Argument-array construction, literal regex escaping, option/shell-like strings
  and pacman's special lone-hyphen target behavior.
- Concurrent package requests and cancellation releasing the read permit.
- Framed in-memory transport through daemon authorization, request dispatch,
  real adapter parsing and typed response for all four operations.
- Unknown/other/root caller rejection before decoding, oversized messages and
  idle-connection timeout enforcement.

The framed vertical-slice test uses Tokio in-memory streams and fixture command
output. The separate VM and native Arch checks above cover live Linux sockets,
package queries and the process timeout implementation.

## Linux-only tests: executed

Linux tests cover actual Unix sockets, 0600 permissions, peer credentials,
duplicate binding refusal, shutdown/cleanup, unsafe directory and symlink
rejection. Native process tests cover real timeout/exit behavior, missing and
non-executable programs, stdout overflow and non-UTF-8 output. These use ordinary
read-only coreutils and `/dev/null`/`/dev/zero` without changing the host.

They are excluded by cfg on Windows. The normal locked suite and package
lifecycle checks above execute them on Linux. No claim is made about native
package crash recovery, bootloader behavior or package transaction interruption.

## Native Arch tests

Run the [native validation suite](../validation/arch/README.md#existing-arch-vm)
as an ordinary user on x86-64 Arch with existing pacman databases. To isolate
a failure, the following commands exercise individual parts of that suite.

```sh
WAFFLE_ARCH_INTEGRATION=1 cargo test --locked -p waffle-package-engine --test arch_read_only pacman_ -- --ignored
python scripts/validate_upgrade_preview_fixture.py
```

With Flatpak installed, test local inventory for both scopes. For the catalog
check, replace `your-existing-remote` with an existing cached remote in the
specified scope.

```sh
WAFFLE_ARCH_INTEGRATION=1 cargo test --locked -p waffle-package-engine --test arch_read_only flatpak_installed_scopes -- --ignored --exact
WAFFLE_ARCH_INTEGRATION=1 WAFFLE_TEST_FLATPAK_SCOPE=system WAFFLE_TEST_FLATPAK_REMOTE=your-existing-remote cargo test --locked -p waffle-package-engine --test arch_read_only flatpak_cached_catalog_then_metadata -- --ignored --exact
```

These opt-in tests require explicit environment consent and an Arch os-release
check. They do not refresh pacman databases, add remotes, install, remove or
request elevation. Flatpak cached mode may still contact its configured remote.
Record `pacman --version`, `flatpak --version`, observed cache behavior and actual
output fixtures when running them.

## Remaining VM validation

Further checks include interrupted requests, missing backends, empty/stale
catalogs and real concurrent pacman activity. Signal shutdown and process bounds
have native Arch userspace coverage; installer, distribution update, bootloader
and Btrfs recovery remain later milestones. No privileged mutation API is part
of this release.
