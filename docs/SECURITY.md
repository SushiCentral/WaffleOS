# Security model and open gaps

## Implemented boundary

The packaged daemon is read-only and runs as the login user. It does not claim production
system-service security. Kernel Unix-socket credentials establish identity;
message fields can never assert a username, PID, UID, executable, or command.
Each dispatched operation requires the same non-root UID as the service owner.
Missing credentials, other users, root operation and set-ID execution fail closed.

The client validates runtime/socket ownership and permissions and checks the
server's kernel UID. The server checks every connection's credentials before
decoding requests, and checks again at dispatch. Runtime parents and the Waffle
child must be private 0700 directories. The socket is 0600. Root-controlled
ancestors such as `/run` remain part of the normal OS trust boundary.

## Threats addressed

- Cross-user IPC access: private directories/socket plus OS credentials.
- Malformed/oversized input: bounded reads, strict schemas, validation, deadlines.
- Shell/option injection: typed read operations, fixed absolute executables,
  argv arrays, `--`, conservative IDs and literal regex escaping. The daemon
  never invokes a shell.
- Backend abuse: one admitted package read, bounded connections, bounded pipes,
  timeout, explicit process failure, dedicated subprocess groups and cancellation
  guards. Native tests cover timeout, output overflow and aborted requests with
  a real spawned descendant.
- Hostile catalog output: control-character and size checks, strict field shapes,
  identity validation, plain-text values. Future GUIs must escape text as text.
- Upgrade preview: a bounded ordinary-user subprocess calls only libalpm's
  preparation and read APIs. The planner takes no client paths, targets or
  flags. A busy check observes the configured lock without acquiring it, so
  the result can become stale and does not authorize a later transaction.
- Sensitive diagnostics: lifecycle-only JSON logs, no payload, search term, argv,
  hostname, username, backend output, authentication material, or filesystem path
  in ordinary logs/errors. Configuration parse errors do not echo file contents.
- Unsafe cleanup: existing paths never replaced; cleanup checks socket inode and
  device. Stale sockets are not automatically removed.

The runner clears the backend environment and sets a fixed locale. Only pacman
and Flatpak receive a fixed PATH and the login user's HOME and XDG data, config,
cache and runtime paths. User-configured repositories and remote data are
still untrusted content. Origin labels identify
configuration and do not certify publisher trust. No AUR/repository enabling,
signature bypass, install flags, silent elevation, or arbitrary writes exist.

## Explicit limitations / not tested

- Linux peer credentials, private filesystem paths, signals/cleanup, native pipe
  limits and process timeout handling passed in an ordinary-user Arch container
  under WSL2. The recorded 0.1.1 QEMU guest also passed real other-user/root denial,
  user-manager restrictions and package/service lifecycle. This is version-specific
  evidence, not a privileged-service audit or arbitrary process-tree supervision.
- Same-UID processes share a trust domain; this cannot defend a user against a
  malicious process already running as that same user. Private path checks do
  not provide an openat-based race-free sandbox against that user or root.
- Credential checking identifies the user, not a specific signed executable.
- Each backend starts in a dedicated process group. While the leader remains
  owned, timeout, output failure and future cancellation kill that group before
  dropping/reaping the leader. Native tests prove both a leader and its child
  stop running. The packaged user unit also delegates one cgroup v2 child
  per read. The launcher checks the ordinary UID, matching service subtree,
  parent PID in the child name, directory identity and final membership.
  The supervisor holds a handle to that child's kill interface. It never
  opens the service parent for termination. Commands stay fixed, validated
  and read-only. A peer cannot supply a launcher argument or cgroup path.
  Direct development runs use only process groups. A process that has
  permission to move elsewhere can escape a delegated subtree. This is
  lifetime management for trusted tools. It provides no sandbox against
  the service owner. Mutations need their own cancellation and recovery.
- Pacman reads may race external package/database activity and return errors.
  There is no global database lock or recovery contract here.
- Installed inventory is bounded to 100 items per response and uses the same read
  gate/time/output limits. Each offset re-queries live databases; paging is not a
  snapshot across concurrent external changes. Local pacman origin is unknown,
  never inferred from a matching repository name. Flatpak scope is explicitly
  selected by service configuration, not an arbitrary installation path in IPC.
- Flatpak cached mode prefers local data, but may contact a configured server or
  write normal metadata caches. No telemetry is implemented; this is not a
  promise that upstream tools never use the network.
  A signed local file repository produced real CLI output on Flatpak 1.18.4,
  but did not populate the per-user summary cache required by `--cached`.
  Signed HTTP fixtures on 27 October (user scope) and 30 November (system
  scope) warmed a private cache over container loopback. Both passed cached
  search and metadata with the server stopped. The separate
  [Flathub run](validation/flathub-catalog-2026-11-30.json) also passed with a
  warmed cache after network disconnection. An empty cache returned structured
  backend errors. The daemon never adds or refreshes remotes.
  `flatpak list --app` inventories the selected local scope without a remote.
  Catalog search remains disabled until an existing remote is selected.
  Update reads keep app and runtime refs separate. Each fixed command
  checks the selected scope and uses the configured remote. Exact reads
  check the local ref and origin first. Even a complete pair of commits
  conveys no authorization and provides no atomicity across reads.
  The runtime declaration query sends no requested ID to the executable.
  An empty result is limited to that installation's direct declarations
  and cannot authorize removal or indicate system-wide disuse.
- CLI table parsers need recorded live fixtures across supported backend versions.
  Strict rejection may turn unfamiliar valid output into a safe failure.
- The package exposes no polkit policy, privileged helper, cross-user API,
  mutation approval or transaction queue. Bootable rollback, a service hardening
  audit, fuzzing and a VM security review remain open.
  A per-user unit now ships with conservative restrictions and offline syntax
  validation; its 0.1.1 runtime restrictions and lifecycle passed in the recorded
  disposable VM. New versions need their own package/upgrade validation.
- Cargo.lock records versions; it is not a dependency security audit. Original
  Waffle code uses Apache 2.0. Dependency/component license obligations remain
  separate and must be inventoried before binary/image redistribution.

## Signed synthetic upgrades

The isolated guest creates a new key in a private runtime directory. Its
separate libalpm keyring contains the public key and a fixture-only trust
decision. The test root and repository require trusted signatures on
packages and databases. The VM-only helper requires exact SHA-256 digests
from the approved plan. Before journaling, it compares the signature in
the signed database with the detached signature in the private cache.
The [libalpm package API](https://man.archlinux.org/man/libalpm_packages.3.en)
also checks the signed file. Its name, version, architecture, compressed
and installed sizes must match the repository. The same comparison
also covers the ordered hard dependencies, providers, conflicts and
replacements that libalpm sees in each source. This intentionally strict
fixture uses one detached signature per file, a 16 KiB signature limit,
nonempty payloads and no package downloads. Signature checks establish
fixture content integrity. User authorization is a separate step.

The VM helper retains libalpm's disk-space checks and checks the free
blocks on the single fixture root before starting a journal. It rounds
each signed installed size up to allocation units and takes no credit
for pending removals. This can overestimate space. It cannot reserve
blocks, model multiple mounts, or guarantee space for metadata and hooks.
A commit-time error leaves recovery required. No packaged code can select
these test paths or enable the writable helper.

## Polkit fixture

The [separate authorization guest](../validation/arch/README.md#polkit-upgrade-guest)
has one root-owned system bus name and one test action. Prepare returns the
full plan and a single-use review identifier. Apply takes those two strings.
Cancel consumes an unused review. The service reads the caller's UID from
the bus and uses the unique sending connection as the
[polkit subject](https://polkit.pages.freedesktop.org/polkit/PolkitSystemBusName.html).
It rechecks the owner and the plan before and after authorization. The signed
helper validates the plan again under the package lock.

The guest controller can change both signed database copies after a
genuine positive policy decision. This hook is internal to the fixture.
The caller cannot set it, alter the authorization result or choose a
repository. The service checks the pending review again before invoking
the helper. Two connections can hold reviews for the same plan. Once one
commits, the other must resolve again and reject its stale plan before
requesting another decision.

The disposable rule grants a fixed synthetic upgrade to one guest identity.
The fixture checks both early GLib cancellation and dismissal after polkit
starts a challenge. For that single case the guest service requests an
interactive decision and the client registers a process-scoped
[authentication agent](https://polkit.pages.freedesktop.org/polkit/eggdbus-interface-org.freedesktop.PolicyKit1.AuthenticationAgent.html).
The agent accepts only the known authority, action and test identity, then
returns cancellation. It has no authentication or credential handler.
A valid [authority result](https://polkit.pages.freedesktop.org/polkit/eggdbus-interface-org.freedesktop.PolicyKit1.Authority.html)
must record the dismissal. Even an unexpected grant fails that case.

The test does not cover PAM, desktop authentication, cancellation of an in-flight
commit, concurrent service dispatch or production policy. A deployable
service needs independent review of those boundaries. No rule, action or
writable service is installed by Waffle Foundation.

## Staged development package

The local recipe installs only into makepkg's temporary package root. It never
requests sudo, alters the host package database or enables a service. The package
contains only the ordinary user unit, three reviewed executables, documentation
and licenses alongside pacman metadata. Archive inspection rejects extra paths,
links, unexpected ownership or modes, and any change to the reviewed unit.
Dependency notices must match the packaged inventory. In particular the test
polkit policy, D-Bus service and write-capable CLI cannot be staged as
additional programs or system configuration. This checks the local build layout
and integrity of its notices. It does not establish publisher identity.
The daemon retains runtime-directory validation and inode-checked cleanup.
No-new-privileges and process restrictions are requested by the unit; no claim
is made that static verification establishes their runtime enforcement.
The separate 0.1.1 VM evidence exercised these requested restrictions in a real
user manager. Package signatures/release repository verification remain deferred.

Source bundles have an explicit file/directory allowlist and actual checksum;
private `.local` data, Git state, build outputs and environment files are excluded.
They still capture current eligible uncommitted source, so review before sharing.
Arch package output is unsigned development material, not a release channel.
The dependency collector records selected license expressions and copies upstream
notices with hashes, including Rust standard-library notices. It fails on new
unreviewed expressions or missing/tampered notices. This is a concrete inventory,
not a complete legal or supply-chain audit, and system/OS-image obligations remain.

## VM-only transaction experiments

The [authorized upgrade guest](../validation/arch/README.md#authorized-upgrade-guest)
uses its own test-only helper, restricted sudo commands, disposable pacman
database and preloaded synthetic archives. It compares the approved plan and
archive digests under lock. Its interruption checks preserve evidence and
report when inspection is needed. A matching digest alone cannot establish
publisher trust. These tests do not establish safe recovery of a real system.
Neither the write-capable helper nor the experimental CLI ships in the package.

The [Flatpak guest](../validation/arch/README.md#per-user-flatpak-transaction-guest)
runs package operations as an ordinary user with a signed repository and
a private installation. The test socket sits inside a 0700 directory and
requires the server owner's UID on both ends. A separate account tests
path isolation. A root probe in the guest must see the connection closed
before it sends anything. Neither probe changes file permissions.
Its worker validates a fixed intent, checks trust configuration, refuses
unrecognized permissions and compares every resolved operation before continuing.
The setup step alone creates the remote. A fixture marker is an accident guard,
not a security boundary against the same user. Other package managers can
ignore the test lock. Revalidation detects an external removal before
execution. The test cannot exclude changes after that last check. The worker
downloads all required objects and checks them against the reviewed plan
before deploying. A worker can still exit after deploying one dependency.
The coordinator then preserves the journal and blocks ordinary work even
after restart. Repair requires fresh consent to the identical missing app,
a verified runtime, unchanged trust and separate reconciliation of the
original install.
A client cannot submit a repair plan or a verification result. The package
omits the test worker, signing key and writable endpoint.

## Before allowing daemon mutations

The internal `waffle-transactions` library tests consent bound to a complete plan
revision, revalidation, duplicate requests, coordinator-owned workers, durable
execution phases and conservative unknown outcomes. It has no daemon registration
or production backend. Approval grants no OS authority. Its Linux journal is
private local state, not an audit trail against the owning UID/root. Uncertainty
quarantines further work. A verified read can release quarantine in the test
fixture. Production recovery needs broader permission coverage and coordination
with other writers. See [TRANSACTIONS.md](TRANSACTIONS.md).

Keep a narrow root-owned helper separate from the per-user reader. Select and
test Linux OS authorization (for example polkit) for each typed action; bind
approval to the authenticated caller and exact action. Add system-wide transaction
coordination, package verification, explicit progress/cancellation semantics,
external-lock behavior and Arch VM integration tests before adding install/remove
API variants. AI and GUI code must consume that same authorized typed boundary.
