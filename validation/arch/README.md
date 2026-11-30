# Native Arch validation

Status: native execution passed on 21 October 2026 as ordinary UID/GID 10001 in
Arch userspace under Docker Desktop 4.96.0 / WSL2. The suite passed 23 Rust tests,
five Python safety tests, real pacman integration and the real CLI/daemon smoke
checks. See [evidence](../../docs/validation/arch-2026-10-21.json). This is a test
environment, not an OS image or production packaging. The signed synthetic
Flatpak cache path passed on 30 November 2026. See the [cache evidence](../../docs/validation/flatpak-cached-2026-11-30.json).

## Existing Arch VM

Use an ordinary user with stable Rust >=1.94, Cargo, rustfmt, Clippy, Python 3.10+
and existing pacman sync databases. The runner installs nothing, starts no host
services, never requests elevation and does not refresh databases:

```sh
python scripts/validate_arch.py
```

Optional Flatpak validation requires an already-configured default system remote
with useful cached catalog data. It never adds a remote:

```sh
python scripts/validate_arch.py --flatpak-remote your-existing-remote
```

Flatpak's cached mode can still access the selected remote. Reports are written
under `.local/validation/arch-<UTC timestamp>.json`, excluded from version control.
They contain versions, check outcomes and selected test package IDs rather than
raw command output, hostnames, usernames or the environment. Output from Cargo
is visible while checks run. A failed run records a failure report after preflight;
an unsupported host fails before creating reports or launching any process.

### Public Flatpak catalog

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

### Signed Flatpak cache fixture

Use a disposable Arch container with Flatpak, GnuPG, and the locked Cargo
dependencies already cached. Start it with Docker's `--network none`, without
host mounts, and set `WAFFLE_DISPOSABLE_SYSTEM_TESTS=1` for the fixture setup.
Run the fixture setup as container root, then run native validation as UID 10001.

```sh
install -d -m 0755 -o 0 -g 0 .local
install -d -m 0700 -o 10001 -g 10001 .local/validation
python scripts/prepare_flatpak_test.py --http-cache
runuser -u waffle -- env CARGO_NET_OFFLINE=true python scripts/validate_arch.py --flatpak-remote waffle-test-http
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
docker run --name waffle-arch-validation --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 waffle-arch-validation:local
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
2. Opt-in real pacman search, metadata and installed-package listing, plus optional Flatpak integration.
3. Actual diagnostic CLI -> kernel-authenticated daemon -> native backend,
   including comparisons of installed packages, cached updates, and upgrade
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
updates, Btrfs or recovery. Those remain VM milestones.

## Development package validation

The existing native environment also supports packaging without installing:

```text
docker build --file validation/arch/Dockerfile.package --tag waffle-arch-package:local .
docker run --name waffle-arch-package-review --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 waffle-arch-package:local
```

Use a new container name if one exists. This reuses the already-built local Arch
image; it does not install extra dependencies or mount host paths. The command
is `python scripts/validate_package.py`. It produces a package, source snapshot,
PKGBUILD, `.SRCINFO`, manifest and validation report under the container's
`.local/arch-package/<UTC timestamp>/`. Retain/copy the exact artifact directory
printed by the run; do not copy the source/build target tree unnecessarily.
See [packaging](../../packaging/README.md) for scope and VM install/removal steps.

## Backend cgroup guest

This opt-in QEMU fixture exercises the real backend supervisor with a synthetic
command. systemd delegates a cgroup v2 subtree to the ordinary `waffle` test
user. The test checks that a child which creates its own Unix session is still
owned by the backend's cgroup, including after the backend leader exits.
The [QEMU report](../../docs/validation/backend-cgroup-2026-11-30.json) records
successful cleanup after leader exit, timeout, output overflow, and cancellation.

With the native Arch validation image available as `waffle-arch-validation:local`:

```text
docker build --file validation/arch/Dockerfile.system-tests --build-arg BASE_IMAGE=waffle-arch-validation:local --tag waffle-arch-backend-cgroup:local .
docker run --name waffle-arch-backend-cgroup --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=4g --cpus=2 waffle-arch-backend-cgroup:local python scripts/validate_system.py --backend-cgroup
```

The runner stages a Rust test executable and boots a disposable guest without
a network device, shared workspace, or host disks. It saves a JSON result and
serial log in the evidence directory it prints.

## Authorized-upgrade guest

This test boots a network-isolated QEMU guest on a disposable ext4 image. It
compiles an opt-in helper for the guest and exercises a synthetic full-system
upgrade under a dedicated guest root and package database. The installed
Waffle service and normal development package expose only the read operations.
The fixture uses a scoped guest sudo rule and preloads its generated archives.
The guest helper refuses downloads and checks the archives against the
approved SHA-256 digests. The synthetic repository has no release-signing policy.

With the native Arch validation image available as `waffle-arch-validation:local`:

```text
docker build --file validation/arch/Dockerfile.system-tests --build-arg BASE_IMAGE=waffle-arch-validation:local --tag waffle-arch-upgrade-vm:local .
docker run --name waffle-arch-authorized-upgrade --user 0 --env WAFFLE_DISPOSABLE_SYSTEM_TESTS=1 --memory=4g --cpus=2 waffle-arch-upgrade-vm:local python scripts/validate_system.py --authorized-upgrade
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
A successful apply can emit
`commit_started`, `applying`, and `committed`, in that order. A commit
failure can end with `recovery_required`. Denied, stale, or busy requests
return an error before emitting progress.

Progress is best-effort. A slow or disconnected observer can lose records,
and an interrupted process can leave the stream without a terminal event.
The upgrade continues if the reader disconnects after the helper opens the
pipe. Use the command exit status and `--transaction-status` to check the outcome.
