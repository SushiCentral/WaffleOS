# Native Arch validation

Current source uses Foundation 0.2.0 / API 2. Native reads, inventory, scope,
permissions and lifecycle passed in ordinary-user Arch containers. A separate
signed synthetic user-scope HTTP fixture passed cached reads with its server
stopped. The 0.1.1 package lifecycle also passed in QEMU; none of these tests
establish an OS image, desktop, GRUB/Btrfs recovery or public Flatpak compatibility.
See [current evidence and dated history](../../docs/TESTING.md).

## Existing Arch VM

Use an ordinary user with stable Rust >=1.94, Cargo, rustfmt, Clippy, Python 3.11+
and existing pacman sync databases. The runner installs nothing, starts no host
services, never requests elevation and does not refresh databases:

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

## Signed cache fixture (disposable container only)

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
docker run --name waffle-flatpak-validation --network=none --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 --env CARGO_NET_OFFLINE=true --env WAFFLE_DISPOSABLE_FLATPAK_TESTS=1 waffle-arch-flatpak-validation:local
```

The optional build installs prerequisites and fetches locked crates only inside
the image, before execution without external networking. Its default command
runs the native suite then the signed fixture. Use a new container name for
each run. GitHub checks use this same Docker workflow, without host/socket mounts.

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
2. Real pacman search/metadata/installed pages, local Flatpak inventory when the
   tool exists, plus optional scoped catalog integration.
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
