# Native Arch validation

Foundation 0.2.0 uses API 2. The ordinary-user suite exercises the client,
daemon, installed inventory, cached updates and full-upgrade preview. Separate
fixtures cover Flatpak catalogs, package builds and disposable QEMU guests.
See [Testing](../../docs/TESTING.md) for dated results, including the
[first native run](../../docs/validation/arch-2026-10-21.json) and
[system cache test](../../docs/validation/flatpak-cached-2026-11-30.json).

## Keeping local runs small

For the QEMU jobs, `WAFFLE_TEST_VM_MEMORY_MIB` accepts `512`, `640`, `768`, `896`
or the default `1024`. Pass this variable to the test container before
starting the runner. This limit controls guest RAM. QEMU runs at reduced
scheduling priority with a 128 MiB translation cache. QEMU, image preparation
and the compiler also use memory outside the guest. Run one job at a time
on a laptop and check available RAM before booting another guest.
The 20-phase Flatpak guest allows 25 minutes for its lifecycle service.
Prefer 640 MiB or more for this guest when memory permits. The second
account probe drops to UID and GID 10002 with no supplementary groups
and never starts a separate desktop or login session.

The portable checks need no Docker images. For local Arch checks, reuse image
tags when rebuilding and run one suite at a time. The Flatpak image contains
the ordinary native tools and can also run `python scripts/validate_package.py`.
The system-tests image adds QEMU for the optional guests. A separate package
image is convenient for a dedicated build but unnecessary for this setup.
Rebuild the base and any derived images when the source changes. Each image
contains a copy of the source. For one revision, all four guest tests can
share a single system-tests image and use separate containers.

`docker system df -v` shows shared image layers and each container's writable
data. A stopped container can hold build products, reports or a VM disk.
Save the reports and archives you want before removing a test container.
For a quick disposable run where you only need console output, use `--rm`.
Avoid global pruning on a shared machine.

For example, after building the Flatpak image, run this smoke check from the
project root. The limits apply to this container only. They do not limit image
builds or other containers.

```sh
docker run --rm --init --network=none --cap-drop=ALL --security-opt=no-new-privileges --cpus=1 --memory=2g --pids-limit=256 --env CARGO_BUILD_JOBS=1 --env CARGO_NET_OFFLINE=true waffle-arch-flatpak-validation:local python scripts/validate_arch.py
```

## Existing Arch VM

Use an ordinary user with stable Rust >=1.94, Cargo, rustfmt, Clippy, Python
3.11+, a C17 compiler (`cc`), pacman including `pacman-conf` and libalpm headers,
and existing sync databases. The runner installs nothing, starts no host
services, never requests elevation and does not refresh databases.

```sh
python scripts/validate_arch.py
```

Optional Flatpak catalog validation requires an already-configured selected-scope remote
with useful cached catalog data. It never adds a remote:

```sh
python scripts/validate_arch.py --flatpak-remote your-existing-remote
python scripts/validate_arch.py --flatpak-scope user --flatpak-remote your-existing-user-remote
```

Flatpak's cached mode can still access the selected remote. Reports are written
under `.local/validation/arch-<UTC timestamp>.json`, excluded from version control.
They contain versions, check outcomes and selected test package IDs rather than
raw command output, hostnames, usernames or the environment. Output from Cargo
is visible while checks run. A failed run records a failure report after preflight;
an unsupported host fails before creating reports or launching any process.
When Flatpak is installed, local installed-inventory checks run for both scopes
without adding a remote or installing an application.

## Signed Flatpak transaction container

The same image used by the [cache fixture](#signed-user-scope-flatpak-cache-fixture)
can run a per-user install, update and removal in a fresh, network-isolated
container. Build both images in the cache instructions once for your revision.
The transaction test has its own explicit opt-in. The cache flag alone never
starts it.

```sh
docker run --rm --init --network=none --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --cpus=1 --memory=2g --env CARGO_BUILD_JOBS=1 --env CARGO_NET_OFFLINE=true --env WAFFLE_FLATPAK_TRANSACTION_TESTS=1 waffle-arch-flatpak-validation:local python scripts/validate_flatpak_container.py
```

The command runs only the transaction checks and discards the container on
exit. To retain the small report, replace `--rm` with a unique `--name`
and copy only the printed JSON path under `/home/waffle/source/.local/validation/`.
The setup creates a private repository and a disposable signing key. Never
publish a container, key, home or journal from these tests.

The [workflow](../../.github/workflows/checks.yml) sets both fixture flags
and uses the image's default command. It runs native checks, the cache
fixture and then the transaction test in order. The container covers client
reconnects and journal restart. The [QEMU guest](#per-user-flatpak-transaction-guest)
adds systemd and real cross-user credential probes. Neither path requires a
host application install.

## Signed user-scope Flatpak cache fixture

`scripts/validate_flatpak_fixture.py` refuses non-Linux, root, missing explicit
container consent and a mounted Docker socket. It uses a private temporary
per-user installation, custom HOME/XDG directories and an ephemeral signing key.
A loopback-only server exposes just the signed synthetic repository. The fixture
warms the catalog, stops the server, then checks cached CLI, real adapter and
client/daemon reads. It installs no app/runtime and never configures host remotes.
Only its sanitized `validation.json` is evidence; never copy its private key/cache
directories into version control or a release. A passing fixture establishes
this populated user-scope cache behavior, not universal offline/public support.

After authorization for disposable image dependencies, build the standard image
below, then the optional fixture image:

```text
docker build --file validation/arch/Dockerfile --tag waffle-arch-validation:local .
docker build --file validation/arch/Dockerfile.flatpak --tag waffle-arch-flatpak-validation:local .
docker run --init --name waffle-flatpak-validation --env CARGO_BUILD_JOBS=1 --network=none --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 --env CARGO_NET_OFFLINE=true --env WAFFLE_DISPOSABLE_FLATPAK_TESTS=1 waffle-arch-flatpak-validation:local
```

The optional build installs prerequisites and fetches locked crates only inside
the image, before execution without external networking. Its default command
runs the native suite then the signed fixture. Use a new container name for
each run. GitHub checks use this same Docker workflow, without host/socket mounts.

## Public system Flatpak catalog

In a disposable Arch container, confirm that the selected remote is already
configured as a system remote. For the Flathub check, warm its catalog and run
the validator as the same ordinary user.

```sh
flatpak --system remotes --columns=name,url
flatpak --system remote-ls --app -- flathub > /dev/null
python scripts/validate_arch.py --flatpak-remote flathub
```

Use a separate ordinary user for the empty-cache check. To simulate an outage,
disconnect the disposable container and repeat the warmed lookup. The
[Flathub evidence](../../docs/validation/flathub-catalog-2026-11-30.json) records
the native and CLI outcomes, catalog hashes, and remote configuration checks.

## Signed system-scope Flatpak cache fixture

Use a separate disposable Arch container with Flatpak, GnuPG and the locked
Cargo dependencies already cached. After building the Flatpak image above,
start an isolated shell in a fresh container. This fixture configures a
synthetic system remote inside the container only.

```text
docker run --init --name waffle-flatpak-system --cpus=2 --memory=4g --pids-limit=256 --env CARGO_BUILD_JOBS=1 --network=none --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 -it waffle-arch-flatpak-validation:local bash
```

Run the following commands in that shell. Setup needs container root. Validation
runs as ordinary UID 10001.

```sh
install -d -m 0755 -o 0 -g 0 .local
install -d -m 0700 -o 10001 -g 10001 .local/validation
python scripts/prepare_flatpak_test.py --http-cache
runuser -u waffle -- env -u XDG_CACHE_HOME CARGO_NET_OFFLINE=true python scripts/validate_arch.py --flatpak-scope system --flatpak-remote waffle-test-http
```

Setup serves only the signed synthetic repository on container loopback. It
warms the ordinary user's cache and stops the server before validation. Archive
the JSON reports without the fixture's private signing-key directory.

## Isolated Docker environment

The checked-in Dockerfile creates a disposable Arch environment and copies source
into it. It does not mount the workspace or Docker socket into the test container,
publish ports or install Windows/host packages. The image build does update/install
packages **inside that image**, using pacman's normal signed repositories. Tests
run as UID/GID 10001. Docker and package downloads require explicit authorization
under the project's build brief before these commands are executed.

Once authorized and Docker Desktop's Linux engine is available:

```text
docker build --file validation/arch/Dockerfile --tag waffle-arch-validation:local .
docker run --init --name waffle-arch-validation --env CARGO_BUILD_JOBS=1 --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 waffle-arch-validation:local
```

Use a different container name if one already exists; do not replace it. The
container is deliberately retained after exit so its evidence can be inspected:

```text
docker cp waffle-arch-validation:/home/waffle/source/.local/validation .local/
```

The Arch base image digest is pinned, but package repositories roll, so this is a
repeatable workflow, not a bit-for-bit reproducible environment. Record the image
ID and package versions for each actual run. Source dependencies remain locked
by Cargo.lock. The base image and Rust package are from upstream projects;
[Arch's Rust package](https://archlinux.org/packages/extra/x86_64/rust/files/)
includes Cargo, rustfmt and Clippy.

## Checks

1. Formatting, all-target Clippy, locked build and the workspace suite.
2. Real pacman search, metadata and installed pages, local Flatpak inventory
   when the tool exists, plus optional scoped catalog integration.
3. Actual diagnostic CLI -> kernel-authenticated daemon -> native backend,
   including comparisons of installed packages, cached updates and upgrade
   preview additions against pacman. Local and sync database bytes are checked
   before and after the preview.
4. Socket/directory ownership and permissions, malformed/version/unsupported
   operation rejection, duplicate daemon refusal and continued original service.
5. SIGTERM, restart, SIGINT, inode cleanup, regular-file collision preservation
   and unsafe runtime-directory refusal. Test child processes are bounded and
   cleaned up even after an assertion failure.
6. Temporary libalpm fixtures for dependency additions, replacements, conflicts,
   busy and missing databases, and signature validation.

Portable runner safety checks can be executed on Windows:

```text
python -m unittest discover -s scripts/tests -v
```

Those tests check refusal before side effects and bounded child cleanup. They do
not substitute for native execution. Container success will still not validate
VM boot, systemd user sessions, different-user authorization, installer behavior,
actual upgrade execution, Btrfs or recovery.

## Development package validation

Reuse the [Flatpak image](#signed-user-scope-flatpak-cache-fixture) from
the same revision for an offline package build. No extra image is required.

```text
docker run --init --name waffle-arch-package-review --network=none --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 --env CARGO_BUILD_JOBS=1 --env CARGO_NET_OFFLINE=true waffle-arch-flatpak-validation:local python scripts/validate_package.py
```

Use a new container name if one exists. This reuses the already-built local Arch
image; it does not install extra dependencies or mount host paths. The command
is `python scripts/validate_package.py`. It produces a package, source snapshot,
PKGBUILD, `.SRCINFO`, manifest and validation report under the container's
`.local/arch-package/<UTC timestamp>/`. Retain/copy the exact artifact directory
printed by the run; do not copy the source/build target tree unnecessarily.
See [packaging](../../packaging/README.md) for scope and VM install/removal steps.

## Shared guest image

Build this once per source revision after building the native validation
image. Each of the four guest commands below starts from this same image.
Run one guest at a time. Keep the container until you have saved its evidence.

```text
docker build --file validation/arch/Dockerfile.system-tests --build-arg BASE_IMAGE=waffle-arch-validation:local --tag waffle-arch-system:local .
```

## Installed package and API upgrade guest

This guest tests the development package itself. Use reviewed archives of
0.1.1 and 0.2.0, verifying their checksums against the corresponding build
reports. In the example below, put copies under the ignored directory
`.local/vm-inputs/` with the displayed filenames. The image build uses the
native validation image. Container root prepares the guest from signed Arch
packages. QEMU runs as UID 10001 with no network device, host disk or shared
workspace.

```text
docker create --init --pids-limit=1024 --env CARGO_BUILD_JOBS=1 --name waffle-api-upgrade --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=4g --cpus=2 waffle-arch-system:local python scripts/validate_system.py --package /tmp/previous.pkg.tar.zst --upgrade /tmp/current.pkg.tar.zst
docker cp .local/vm-inputs/waffle-foundation-0.1.1-1-x86_64.pkg.tar.zst waffle-api-upgrade:/tmp/previous.pkg.tar.zst
docker cp .local/vm-inputs/waffle-foundation-0.2.0-1-x86_64.pkg.tar.zst waffle-api-upgrade:/tmp/current.pkg.tar.zst
docker start --attach waffle-api-upgrade
```

The guest checks installation, service lifecycle, other-user and root refusal,
external lock preservation, reinstall, upgrade and removal. It saves the old
client to verify that the previous daemon keeps running until an explicit
restart. API 2 clients must fail against API 1 before the restart. Afterward
the old client must fail and the new pair must match every installed
package against an independent `pacman -Q` query. The validator derives
offsets and the size of the last page from the local package count.

The outer runner keeps the input hashes across boot and checks the guest
report against them. It rejects duplicate JSON keys, missing lifecycle
results, inconsistent API transitions and incomplete page counts. When
`--flatpak-reads` is selected it also requires the two-scope, read-only
evidence. A failed guest remains a failure even if it returned a report.
For a single-version package test, omit `--upgrade` and provide only the
archive specified by `--package`.

Use fresh container names and inspect the reported `validation.json` and
`serial.log`. A provisioning failure before boot leaves the guest checks
unexecuted. Keep package signature verification enabled. Use `--init` so
orphaned helper processes get reaped during provisioning. Rebuild the test
image if the guest kernel no longer matches the modules in the container.
For reproducibility the December validation used the signed Arch archive for
26 October 2026 with kernel 7.2.11-arch1-1. That snapshot is for reproducing
the historical fixture only.

## Packaged Flatpak reads

Add `--flatpak-reads` to the preceding `--package` command, with or without
`--upgrade`. It uses the guest with Flatpak, Python GObject and GnuPG. After
the fresh installation or explicit upgrade restart, the independent Flatpak
CLI seeds a signed app and runtime and publishes an update for each
in a private user installation. The guest has only loopback networking.

The fixture first selects the system scope, where that remote does not
exist. The packaged service must return an empty inventory and an explicit
error for the remote. The independent CLI then seeds a second signed
repository and system installation inside the guest. Both installations
use the same remote name, app ref and runtime ref, with separate keys,
URLs and eight different commits. The guest also installs a second user
app whose runtime is present only in the system installation. The native
CLI checks where the two extra refs are installed and which runtime the
app declares. The packaged service must report one user declaration and
zero system declarations for this runtime. Exact lookups for the app in
system scope and the runtime in user scope must fail.

After the loopback servers stop, the packaged service must match the
native inventory, update prefixes and all ten full commit identities
for the selected installation. An app lookup using the runtime ID and a
runtime lookup using the app ID must both fail. The runner observes a
Flatpak child in the service's delegated cgroup for each installation and
checks cleanup and unchanged commits.
The local setup command runs only with the extra packaged-read kernel marker.
This check uses a separate repository and guest from the transaction test.

## Per-user Flatpak transaction guest

Use the [shared guest image](#shared-guest-image) built from the current
revision. This optional guest adds Flatpak, Python GObject and GnuPG to its
private Arch root. Its package cache, signing keys and installed applications
are disposable. The container may need network access to provision the guest.
The QEMU machine itself boots without a network adapter or shared directories.
Its internal HTTP fixture binds only to `127.0.0.1:39681` and is stopped after
each worker invocation. The signed repository is rebuilt in each fresh guest.

```sh
docker run --init --pids-limit=640 --name waffle-flatpak-transactions --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --env CARGO_BUILD_JOBS=1 --memory=2g --cpus=2 waffle-arch-system:local python scripts/validate_system.py --flatpak-transactions
```

Use a fresh container name and copy out only the generated `validation.json`
after the run. The guest runs repository setup and the Rust integration test
as the ordinary `waffle` account in separate systemd units. The test owns
a private home, XDG directories, installation, repository and transaction
journal. It never starts a production daemon or launches the test app.

A successful report contains the ordered phases from `full-review-required`
through `original-install-reconciled`, credential checks for a second user
and root, and live samples for seven operations. A real permission override
and a change to the remote title both prevent verification. Separate HTTP
refusals interrupt an update and a first install. Both require independent
verification of unchanged deployments before another review. A separate
test interrupts the worker after it deploys the runtime from the local cache.
The partial installation keeps new work blocked even after restart.
After restoring its own remote settings, the test requires
a new review for the missing app. It verifies the app and unchanged runtime,
reconciles the original install and checks both records after a restart.
No recovery action runs on the host.

The [transaction contract](../../docs/TRANSACTIONS.md) explains the review,
failure and recovery checks. Host-side Python tests exercise the refusal
paths without booting QEMU or requiring the Flatpak Python bindings.

## Backend cgroup guest

This opt-in QEMU fixture exercises the real backend supervisor with a synthetic
command. systemd delegates a cgroup v2 subtree to the ordinary `waffle` test
user. The test checks that a child which creates its own Unix session is still
owned by the backend's cgroup, including after the backend leader exits.
The [QEMU report](../../docs/validation/backend-cgroup-2026-11-30.json) records
successful cleanup after leader exit, timeout, output overflow, and cancellation.

Use the [shared guest image](#shared-guest-image) for this test.

```text
docker run --init --pids-limit=1024 --env CARGO_BUILD_JOBS=1 --name waffle-arch-backend-cgroup --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=4g --cpus=2 waffle-arch-system:local python scripts/validate_system.py --backend-cgroup
```

The runner stages a Rust test executable and boots a disposable guest without
a network device, shared workspace, or host disks. It saves a JSON result and
serial log in the evidence directory it prints.

## Polkit upgrade guest

Use the [shared guest image](#shared-guest-image) in a disposable container.
The runner provisions a separate Arch root with polkit and Python GObject.
It stages the action, test rule and bus policy only into that root before the
isolated QEMU boot. Never install these test policies on another machine.

```text
docker run --init --pids-limit=620 --name waffle-arch-polkit --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=2g --cpus=1 waffle-arch-system:local python scripts/validate_system.py --polkit-upgrade
```

The fixture expects five decisions in order. Another user is denied. A
pre-cancelled authorization check returns cancellation. A process-scoped
test agent dismisses an active challenge from the polkit authority and
unregisters. The fourth decision grants permission. Before the service
rechecks the plan, the controller changes the signed database. The service
must reject that plan as stale and reject replay. The controller restores
the repository, then two independent connections review the same upgrade.
The fifth decision allows the first connection to commit. The second
review must be stale before any further policy call. A separate connection
from the same account cannot redeem or cancel a review it did not create. Changed approvals,
lost callers, a changed signed repository and malformed calls must leave
the installation and journal intact. The test reports its observations in
the printed VM evidence directory. It never asks for a real password.

## Authorized-upgrade guest

This test boots a network-isolated QEMU guest on a disposable ext4 image. It
compiles an opt-in helper for the guest and exercises a synthetic full-system
upgrade under a dedicated guest root and package database. The installed
Waffle service and normal development package expose only the read operations.
The fixture uses a scoped guest sudo rule and preloads its generated archives.
The guest helper refuses downloads and checks the archives against the
approved SHA-256 digests. The guest generates a short-lived signing identity
under `/run`, exports only the public part to a new fixture keyring, and signs
the repository database and each package. It verifies the database, detached
package signature and package identity before starting a commit. Missing or
mismatched signatures must leave the installation and journal unchanged.
A separate check re-signs a database with conflicting archive sizes,
architecture or package signature and withholds a cached archive. None
may create transaction markers, emit progress or fetch a replacement.
This key is disposable and has no authority over Arch or Waffle releases.

The [synthetic package builder](../../scripts/vm_upgrade_packages.py) creates
paired [PKGINFO](https://man.archlinux.org/man/PKGINFO.5.en) and repository
entries. Version 3 requires a new runtime. Version 4 replaces it. The
guest verifies both signed plans, refuses missing rows, checks each
installed payload and runs `pacman -Dk` against the private database.
It also tests a second approved request while the original helper is
paused at the start of a package operation. The competing request must
preserve the original lock, journal and owner.

The [failure runner](../../scripts/validate_upgrade_failures.py) uses
private mount namespaces and scratch copies inside this guest. It fills a
small tmpfs mounted over the synthetic package root to test refusal before
progress. A different copy contains an unmanaged file at the new runtime's
path. This commit must record failure, preserve the database and file and
refuse a retry. Neither failure case removes an existing lock or edits the
original guest journal.

Use the [shared guest image](#shared-guest-image) for this test.

```text
docker run --init --pids-limit=1024 --env CARGO_BUILD_JOBS=1 --name waffle-arch-authorized-upgrade --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=4g --cpus=2 waffle-arch-system:local python scripts/validate_system.py --authorized-upgrade
```

The container provisions the guest from Arch packages. The test VM has no
network interface, forwarded ports, shared workspace or attached host disks.
Use a new container name per run. The runner prints the evidence directory
and saves the guest report and serial log there.

The runner also builds an opt-in `wafflectl` binary for the authorized-upgrade
guest. From the `waffle` fixture account, review the plan before authorizing the
upgrade by passing it to the CLI.

```sh
/opt/waffle-tests/waffle-vm-upgrade --preview-approved > approved.tsv
cat approved.tsv
/opt/waffle-tests/wafflectl vm-upgrade < approved.tsv
```

The CLI prints progress as it arrives. It confirms a commit after receiving
the terminal event and a successful helper exit. If progress is incomplete,
the CLI checks the journal and lock through the scoped read-only status
command. A stale approval exits with code 3. Recovery required is reported
with code 5 when the helper or the fallback status identifies that state after
an interrupted apply. Keep the guest evidence for inspection.

From a root shell in the marked guest, inspect transaction status with:

```sh
/opt/waffle-tests/waffle-vm-upgrade --transaction-status
```

The JSON report includes a status, the journal state, whether the database
lock was observed, and operator guidance. `idle` means no upgrade journal or
lock was observed. `committed` reports the last recorded successful apply.
`busy` means a lock is present and does not identify its owner. An in-progress
or failed journal, or journal data the helper cannot verify, is reported as
`recovery_required`. An in-progress journal can belong to a live operation.
Exit code 0 means inspection succeeded. Use the JSON status to decide what
to do. Treat the report as a point-in-time observation.

For recovery, retain the journal, lock and serial log with the guest evidence.
Inspect the installed package state before making decisions about an interrupted
transaction. Start a fresh disposable guest to repeat the test.

The guest helper also accepts an approved plan with live progress on stdout.
Run this only against the disposable fixture, with the plan captured from
`--preview-approved`:

```sh
set -o pipefail
/opt/waffle-tests/waffle-vm-upgrade --apply-approved-with-progress < approved.tsv | tee upgrade-progress.ndjson
```

Keep a reader attached to the stdout pipe when the helper starts. Read the
stream as newline-delimited JSON. Each record has `version: 1` and one `event`.
This stream has its own schema version independent of the daemon's API 2.
A successful apply can emit
`commit_started`, `applying`, and `committed`, in that order. A commit
failure can end with `recovery_required`. Denied, stale, or busy requests
return an error before emitting progress.

Progress is best-effort. A slow or disconnected observer can lose records,
and an interrupted process can leave the stream without a terminal event.
The upgrade continues if the reader disconnects after the helper opens the
pipe. Use the command exit status and `--transaction-status` to check the outcome.
