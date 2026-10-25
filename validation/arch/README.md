# Native Arch validation

Status: native execution passed on 21 October 2026 as ordinary UID/GID 10001 in
Arch userspace under Docker Desktop 4.96.0 / WSL2. The suite passed 23 Rust tests,
five Python safety tests, real pacman integration and the real CLI/daemon smoke
checks. See [evidence](../../docs/validation/arch-2026-10-21.json). This is a test
environment, not an OS image or production packaging. Live Flatpak is untested.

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
2. Opt-in real pacman search/metadata, plus optional Flatpak integration.
3. Actual diagnostic CLI -> kernel-authenticated daemon -> native backend.
4. Socket/directory ownership and permissions, malformed/version/unsupported
   operation rejection, duplicate daemon refusal and continued original service.
5. SIGTERM, restart, SIGINT, inode cleanup, regular-file collision preservation
   and unsafe runtime-directory refusal. Test child processes are bounded and
   cleaned up even after an assertion failure.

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
