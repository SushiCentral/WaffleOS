# Waffle OS development report — 28 December 2026

This report uses the local working date in India. The evidence files use UTC.
Work is local on `feature/flatpak-transactions` in the E drive checkout.
The published baseline is `0aaf7e7`. The [five passing GitHub jobs](https://github.com/SushiCentral/WaffleOS/actions/runs/52004159957)
apply to that baseline. No hosted result is claimed for this branch.

## What changed and why

- **Interrupted Flatpak installs.** In `637abf2` the transaction engine can
  verify a missing app with its approved runtime still present, prepare a
  linked repair, require fresh consent, and reconcile the original operation.
  A changed remote or runtime blocks repair. The journal never replays work.
- **Packaged readers.** In `61030d1` the user service delegates a cgroup to
  each native read. The launcher checks its identity and uses fixed commands.
  `7b90db3` checks cleanup on success, timeout, overflow, and cancellation.
  This prevents an abandoned reader from keeping a detached child alive.
- **Signed system-upgrade rehearsal.** `33828a6` verifies the fixture's
  package and database signatures before a commit can start. `d5cd1b2`
  binds a polkit decision and the reviewed plan to one system bus connection
  inside the guest. The guest uses an explicit test rule and disposable keys.
- **Package contents.** `41a2118` checks the exact archive manifest,
  including the three production executables, the user unit, documentation,
  and dependency notices. Test daemons and authorization rules stay out.
- **Flatpak consent and update timing.** `95d9e2e` shows every reviewed
  operation, permission change, and download estimate. `d10c407` separates
  download and local deployment so a changed override can invalidate consent
  before the update is applied. `54b627d` allows smaller test guests.

See [testing and evidence](TESTING.md) for per-run revisions and machine-readable
results, [transaction design](TRANSACTIONS.md) for the recovery boundaries,
and [the roadmap](ROADMAP.md) for outstanding release gates.

## Installed app update checks

`8a0668e` adds `waffle-client updates flatpak` as an optional read in API 2.
The existing `updates` command still reports Arch updates. The new read is
limited to the daemon's configured installation and remote. It compares
candidate and active commits by exact ref, rejects ambiguous output and
returns sorted display prefixes. It also rejects duplicate operation fields.
The application list is limited to 750 entries. A prefix cannot authorize an
update. An older API 2 daemon may reject this new request until restarted.

The [new development archive](validation/arch-app-package-2026-12-27.json)
has SHA-256 `f97440f3cc6b610ce486664be90b3b5da70d408859c37eb680d0ea96f20537ee`.
It was built at `8a0668e`. The [installed service run](validation/system-vm-app-upgrade-2026-12-27.json)
used this exact archive on top of 0.1.1. It required a user-initiated restart,
rejected both directions of API mismatch and returned a 100-item page from
250 packages. The installed user service saw one app in its private user
installation and none system-wide. It refused the absent system remote,
matched both user commit prefixes against full native IDs, and cleaned up
the Flatpak reader. The signed test server was offline during the reads.
The user service passed disable/stop, reinstall and removal checks.

## Authorization and signed cache checks

`84c7271` adds a [real polkit dismissal](validation/polkit-dismiss-2026-12-27.json)
to the denial, pre-cancellation, caller and replay tests. A guest-only
process agent registered for itself, rejected a live challenge, and then
unregistered. No credentials were requested. A fresh authorized review
committed once under the separate fixture rule.

`6241daf` checks the signed repository's package signature, architecture and
sizes against the cached archive before journaling, and enables libalpm's
space checks in the guest. In the [cache guard run](validation/signed-cache-guard-2026-12-27.json)
each disagreement and a missing archive failed without progress or a
transaction journal. Interrupted operations preserved their lock and
required manual inspection. No user-facing recovery or rollback is implied.

The [dependency and replacement test](validation/signed-dependency-upgrade-2026-12-27.json)
from `77b9d22` exercised a package gaining a dependency at 3.0 and
replacing that runtime at 4.0. Every addition, digest, removal and
replacement was required. Both installs passed `pacman -Dk` and direct
file checks. A second request during a paused commit exited 25 with no
progress events. The original writer, lock and journal were preserved.

## Client replies and full Flatpak commit identities

`472b7d4` shares package validation between the engine and the client.
Replies must match the request ID, operation, provider, package identity,
page length and continuation. Malformed text and provider errors cannot
inject terminal control characters into diagnostics.

`6872de7` adds `waffle-client update-info flatpak ID`. The daemon checks
the installed app's exact ref and origin before reading its available
commit. The [container test](validation/flatpak-exact-comparison-2026-12-27.json)
verified both full IDs and rejected an unknown branch while the server
was stopped. A [clean development package](validation/arch-scope-package-2026-12-27.json)
passed 109 Rust tests with release settings, its exact 98-file manifest
and 48 dependency notices. Its SHA-256 was
`995c9afb285947e176245490cbda6090a8c753428763b261e6f3166703a4a8a2`.

The [installed upgrade](validation/system-vm-scope-upgrade-2026-12-27.json)
from `2560b35` tested the same app and remote name in two distinct
signed installations. All four commits matched the correct scope. Missing
system data produced an explicit refusal. Neither installation changed
after the queries. This QEMU run also tested the API 1 to 2 transition
and package removal. `c6fa4c6` then reduced QEMU scheduling priority,
limited translation memory to 64 MiB and added 512 and 640 MiB guest RAM
options to keep more of the laptop available.

## Interrupted installs and upgrade failures

`a157734` added a space check on the fixed guest root and released
libalpm error details with the matching native functions. The
[signed-upgrade VM](validation/signed-upgrade-failures-2026-12-27.json)
verified refusal with no free blocks before a journal change. A separate
unmanaged-file conflict left both payload and database intact, recorded
a failed transaction, and blocked a retry. The client reported recovery
exit 5. These tests use copies of the guest fixture in private mounts.

`e55f7e3` separates download from local deployment for app installs and
repairs. The [container run](validation/flatpak-staged-install-container-2026-12-27.json)
completed 20 phases. A failed transfer installed nothing. A separate
worker exit after runtime deployment left an incomplete install that
remained blocked after restart. With fresh consent the repair deployed
only the cached app. The original transaction was checked separately.

## Runtime reads

`9d1c74d` adds three optional, read-only operations to API 2.
`updates flatpak runtime` lists pending runtime commits in the configured
scope. `update-info flatpak runtime ID` checks the exact deployed
identity and origin, then compares full commits against the cached
catalog. `runtime-apps flatpak ID` uses only installed app declarations.
A user app can use a system runtime. An empty result does not establish
that removal would be safe. The client checks the response kind, ID,
ordering, list cap, and commit formats. The existing app commands are
unchanged. A previous API 2 daemon may reject the new operations.
The [signed native comparison](validation/flatpak-runtime-comparison-2026-12-27.json)
used separate app and runtime updates with four distinct commits. The
local declaration and each full commit and prefix matched Flatpak, both
cross-kind requests failed, and the server stayed offline.

## Slow repair checks

The first 512 MiB Flatpak guest timed out during the second account
probe. The replacement probe runs as the second OS identity with no
supplementary groups and checks the same socket permissions without
starting another login session. A 640 MiB rerun reached the repair
review, then refused revalidation before executing. Read-only
inspection of its guest journal showed only the runtime was present.
The refusal was consistent with two reads sharing a 30-second budget.

`3760b19` bounds inspection and resolution separately at 30 seconds
each. Both checks are still required, and a new test stalls each one
independently to verify that the original stays blocked. An interrupted
write still requires inspection. The 70-second exchange limit applies
only to the experimental test socket. `5251c09` gives QEMU a bounded
128 MiB translation cache. The final runs use a single offline test
container with a 1,408 MiB memory limit and a CPU limit of 1.5 logical
processors. Compiler jobs run one at a time.

The [fresh 640 MiB guest](validation/flatpak-staged-install-vm-2026-12-27.json)
passed all 20 checks and seven live progress samples. It refused the
other account at the filesystem and closed the root connection before a
request. Fresh approval completed the cached app repair, kept the runtime
unchanged, and allowed the original record to be verified separately.

## Files and verification

The public changes are in `crates/waffle-system-api`, `waffle-config`, `waffle-client`,
`waffle-package-engine`, `waffled`, the workspace lockfile, and the
packaged service unit. Experimental work is in `waffle-transactions`, its
`tests/flatpak_vm` harness, the guest-only C paths in `native/`, and the
Flatpak, upgrade and polkit runners in `scripts/`. Packaging checks are in
`scripts/arch_package.py` and `scripts/validate_package.py`. Tests live beside
the Rust implementation and in `scripts/tests`. The package usage guide,
validation runbook, architecture and security notes, roadmap, decision
records and JSON evidence describe the tested boundaries. To inspect every
path changed since this session began, run `git diff --name-status 8eee124..HEAD`.

Checks included these commands on the revisions identified above. Native
commands ran only in the disposable Arch container or its offline guests.
The [validation runbook](../validation/arch/README.md) lists prerequisites
and the required opt-in markers.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --features waffle-client/vm-upgrade-cli --locked -- -D warnings
cargo test --workspace --features waffle-client/vm-upgrade-cli --locked
cargo test -p waffle-client --bin wafflectl --features vm-upgrade-cli --locked
cargo build --workspace --locked
cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --features waffle-client/vm-upgrade-cli --locked
python -m unittest discover -s scripts/tests -q
python scripts/validate_arch.py
python scripts/validate_flatpak_fixture.py
python scripts/validate_flatpak_container.py
python scripts/validate_package.py
python scripts/validate_system.py --backend-cgroup
python scripts/validate_system.py --flatpak-transactions
python scripts/validate_system.py --package previous.pkg.tar.zst --upgrade current.pkg.tar.zst --flatpak-reads
python scripts/validate_system.py --polkit-upgrade
python scripts/validate_system.py --authorized-upgrade
```

The earlier Windows checks on the app update code passed 89 Rust tests, 79 Python
tests and a Linux target check. One Python case requires Linux. The clean
Arch build passed 100 Rust tests in the package check step. All 80 Python
tests at that revision passed on Arch, and eight opt-in CLI tests also passed.
The numbers refer to separate suites with overlapping coverage.

The final Windows pass used Rust 1.94.1. Formatting, Clippy with warnings
denied, the locked build, 107 Rust tests and the Linux target check passed.
Python ran 105 tests, with 104 passes and one Linux-only skip. All 105
passed on Arch from a clean export of `dd479ee`. Eight opt-in CLI
tests passed separately. The native runner
also checked real pacman, both Flatpak inventory scopes, the signed
catalog, the daemon, its socket, client errors and shutdown. The writable
experiments used only isolated test roots. The public API remains read-only.

## Package inputs and scope

The development build uses `dd479ee`, including the deployment test scripts
and updated README. A fresh Git export contained 185 tracked files. The 98
checked source, license, packaging and documentation inputs matched on
Windows and Arch, allowing for Git line endings. Independently, all 176
entries in the generated package source bundle were unique regular files
matching the export byte for byte. Its SHA-256 is
`463b46d3a53656d4b0d25d20e58db0732e774ef315294e7af9470e8f827c7952`.
The archive, PKGBUILD, .SRCINFO and manifest are in the ignored local
directory `.local/checked/resume27-source-verified/`. The source and
binary packages are development artifacts. Neither is published or
signed with a release key. The signing in the transaction experiments
uses disposable fixture keys only.

The [clean binary package](validation/arch-runtime-package-2026-12-27.json)
is `waffle-foundation-0.2.0-1-x86_64.pkg.tar.zst` under
`.local/checked/resume27-final-package/`. SHA-256 is
`98bff99f8ed32c412d4e62c72125c8f07f8386a1001b828892951863ae5874fd`.
The on-disk copy matched the original. The package check ran 118 Rust
tests and 105 Python tests. The strict manifest matched 98 files with
notices for 48 Rust dependencies. The staged user unit passed offline
verification. The packaged binaries read installed packages and Arch
updates, checked an upgrade preview, and reported the unavailable
catalog for app and runtime updates and both exact comparisons.

The previous input is `.local/checked/resume27-legacy/waffle-foundation-0.1.1-1-x86_64.pkg.tar.zst`
with SHA-256 `4f1cff5ce71e46c9dc4947210f60c5bc3f61147bf1aca9a2b9184c92e2c81288`.
For a rerun, follow the [isolated upgrade instructions](../validation/arch/README.md#installed-package-and-api-upgrade-guest)
and copy the previous and current files into the disposable test container
as `/tmp/previous.pkg.tar.zst` and `/tmp/current.pkg.tar.zst`. Run the
following from the project root inside that prepared container only.

```sh
export WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 WAFFLE_TEST_VM_MEMORY_MIB=640 CARGO_BUILD_JOBS=1
python scripts/validate_system.py --package /tmp/previous.pkg.tar.zst --upgrade /tmp/current.pkg.tar.zst --flatpak-reads
python scripts/validate_system.py --polkit-upgrade
```

The first installed upgrade and polkit runs used the same scripts and
executable sources as `dd479ee`. Later report validation and pagination
changes affect the test harness only. The archived source and binary
still correspond to the original build revision. Each VM uses a disposable filesystem, two virtual
CPUs under the shared container quota, loopback and no network adapter.
These tests run on the laptop inside isolated guests. They do not
partition the laptop or boot a release image.

## What passed end to end

The [installed upgrade](validation/system-vm-runtime-upgrade-2026-12-27.json)
verified both archive hashes in an offline Arch guest. Installing 0.1.1
left the user service stopped and disabled. Upgrading to 0.2.0 preserved the
running daemon until an explicit restart. Each client rejected the other
API version. The updated client returned the first 100 entries of a
250-package inventory. The user service kept its privilege
restrictions, refused root and another user, and cleaned up its reader
processes. Service lifecycle, package reinstallation and removal passed.

With both servers stopped, the CLI and packaged daemon matched all eight
installed and cached commits for an app and a runtime in two installations.
The two scopes used the same remote name and refs but independent signed
catalogs. The first system check found zero local declarations. Each populated
scope later returned one. A missing remote, a lookup of the wrong kind and a
lookup in the wrong scope failed as expected. Neither deployment changed.
The emulator used 15-second backend and 40-second request timeouts.
Product defaults stayed unchanged.

The [polkit run](validation/polkit-revalidation-2026-12-27.json) produced
five policy outcomes. Denial, early cancellation and dismissal made no
changes. One approval was invalidated by a signed database change before
the helper ran. A second approval committed the signed fixture at 2.0-1.
A competing review from a separate connection then failed as stale before
any further policy check. Neither consumed review could be replayed.
The desktop authentication flow and actual concurrent dispatch remain open.

## Independent report checks

In `5daf3b4`, `scripts/package_vm_evidence.py` checks the requested modes,
archive hashes and the guest report independently in the outer runner.
It rejects duplicate fields, mixed boolean and numeric types, missing
results and inconsistent API transitions. The raw serial record from the
first upgrade was replayed against both original package files in Arch.
The validated observations matched the saved JSON. All 111 tooling tests
passed in Arch at this point. Windows passed 110 and skipped one.
The new tests are in `scripts/tests/test_package_vm_evidence.py`.

The first upgrade validated the first page's size only. The follow-up
in `scripts/validate_arch.py` and `scripts/validate_system.py` compares
each row against an independent local pacman query. Expected offsets
come from that query. A repeated or skipped page cannot control the loop.
The outer runner checks the page count and tail length against the total.

The [full installed inventory run](validation/system-vm-paged-inventory-2026-12-27.json)
verified 250 packages in pages of 100, 100 and 50. The service lifecycle,
API transition and signed Flatpak reads passed again on the same archives.
The final Python suite ran 112 tests on each platform. All passed on Arch.
Windows passed 111 with one Linux-only skip. The last changes affect the
validation scripts, their tests, documentation and evidence only. The
product sources and packaging still match the tested build.

## Scope and security limits

- **Implemented** for the ordinary-user service and client, including
  installed inventory, cached update reads, exact commit comparison,
  local runtime declarations and read-only Arch upgrade previews.
- **Partial** for transactions. Test writers use synthetic packages and
  isolated roots or a dedicated test account. A stale review must be
  prepared again. A journal entry alone never authorizes recovery.
  Production Waffle clients cannot write packages.
- **Not tested** for production credentials, broader real-world
  repositories, concurrent system-wide writers, automatic rollback,
  a desktop session, Btrfs recovery, GRUB, Calamares or an installable ISO.
  No release signing, hosted check of this branch or publication occurred.
- Reviewed added command launch sites and signature settings. The
  shell-based launcher in the Rust process tests is test-only. The
  packaged launcher reconstructs an allowed operation, clears inherited
  variables and uses direct execution. Signature checks remained enabled
  for the signed repositories. The local Waffle development package used
  the guest's local-file policy. This review is limited to the changed code.

## Next steps and decisions

1. Add a user app whose runtime exists only in the system installation.
   Verify the direct declaration, unavailable runtime and stale remote
   cases in the signed fixture before extending the client. A scope-local
   list cannot decide whether a runtime is safe to remove.
2. Exercise an external Flatpak writer between review and deployment in
   a disposable guest. If the deployment changes, require a new review or
   manual inspection. Preserve the existing transaction and external lock.
3. Verify recovery after the service and guest restart, including changes
   during repair. Repeat the package lifecycle and authorization checks
   before proposing any production write API.

**Independent decisions.** Kept the app commands compatible and made runtime
selection explicit. Reused an existing container image, reduced guest
resources and ran one guest at a time. Kept the development package
unsigned and all privileged experiments inside the disposable environment.

**User decisions.** No new decision is required for the next local fixture.
Publishing this branch, selecting release keys and enabling production
writes are separate decisions. The current work leaves them open.
