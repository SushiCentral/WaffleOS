# WaffleOS

The elegance of macOS. The freedom of Linux. The intelligence of AI.

WaffleOS is an early, read-only Rust foundation for an Arch Linux desktop built
around KDE Plasma and Wayland. This repository is **not a bootable distribution**:
it has no GUI, installer, AI integration, package mutation, or OS image yet.
The current development version is **0.2.0**, using local API **version 2**.

## Clone and build

You need stable Rust 1.94 or newer, Cargo, rustfmt, and Clippy. The first Cargo
build needs network access to download locked dependencies. Install Rust with
[rustup](https://rustup.rs/) and add the required components if they are missing:

```sh
rustup toolchain install stable
rustup component add rustfmt clippy
```

Git and a working platform linker are also required: use Arch's `base-devel`
toolchain on Arch, or Microsoft C++ build tools and a Windows SDK with Rust's
MSVC toolchain on Windows. The build does not install these prerequisites for you.

Then clone and build from the repository root:

```sh
git clone https://github.com/SushiCentral/WaffleOS.git
cd WaffleOS
cargo build --workspace --locked
```

Run the project checks before making changes:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python -m unittest discover -s scripts/tests -v
```

The checked-in `Cargo.lock` keeps dependency versions consistent. Cargo writes
build output to `target/`, which is ignored by Git.
The Python tooling checks need Python 3.11 or newer. Linux Rust subprocess tests
also require `/usr/bin/python3`; Windows portable Rust tests need no Python.

## Run on Arch Linux

The native daemon and client need an x86-64 Arch Linux login session and an
ordinary, non-root user. Start the daemon in one terminal:

```sh
cargo run --locked -p waffled
```

In a second terminal, query it:

```sh
cargo run --locked -p waffle-client -- health
cargo run --locked -p waffle-client -- system-info
cargo run --locked -p waffle-client -- search system bash
cargo run --locked -p waffle-client -- metadata system core/bash
cargo run --locked -p waffle-client -- installed system
cargo run --locked -p waffle-client -- installed system 100
cargo run --locked -p waffle-client -- installed flatpak
```

These commands read existing system databases and do not install or refresh
packages. Flatpak inventory reads the selected local installation (system by
default), when Flatpak is installed. Catalog search/metadata require the name of
an existing remote in that scope; WaffleOS never adds a remote. Set
`flatpak_scope = "user"` to select the daemon owner's per-user installation.
See [Development](docs/DEVELOPMENT.md) for config details and lifecycle guidance.
When upgrading from 0.1.x, update both binaries and explicitly restart the daemon:
API 1 and API 2 deliberately do not interoperate.

On Windows, formatting, compilation, and portable tests are supported, but the
native daemon/client transport is unavailable. Arch-specific package operations
require Arch Linux; Docker validation is optional and is not needed to build or
test the portable Rust workspace.

## Current capabilities

| Capability | Status |
| --- | --- |
| Eight-crate Cargo workspace, errors, configuration, JSON logging | Implemented |
| Versioned API and bounded request/response framing | Implemented |
| Health, system information, package search/basic metadata | Implemented; native client/daemon and pacman reads pass in Arch container |
| Linux Unix socket, same-user kernel credentials, private runtime directory | Implemented; socket, permissions and lifecycle checks pass |
| pacman search/info and one existing scoped Flatpak remote | pacman and signed user-scope HTTP-cache fixture pass; public/system catalog compatibility remains unverified |
| Installed-package inventory and explicit Flatpak scope | Implemented; native inventory, pagination and scope checks pass; see current testing evidence |
| Install, remove, refresh and updates | Planned; unavailable through this API |
| Transaction review/state contract and durable journal | Separate library implemented; simulated backend tests only; no daemon write operations |
| Root system service, polkit authorization, native package transactions | Planned |
| Local Arch package and opt-in systemd user unit | 0.2.0 build/archive/packaged reads pass; 0.1.1 VM lifecycle passed; 0.2.0 installed upgrade remains untested |
| GitHub checks | Workflow authored for Windows/Linux minimum/stable Rust and native Arch; hosted execution awaits a push |
| ISO, Btrfs recovery, GRUB, Calamares, desktop branding | Planned |

Search results identify their source and origin; an origin is not a trust
endorsement. Flatpak cached mode prefers cache but does not guarantee offline
operation. No telemetry or cloud account is present.

## Documentation

- [Product foundation](docs/PRODUCT_FOUNDATION.md)
- [Architecture and protocol](docs/ARCHITECTURE.md)
- [Transaction contract and execution boundaries](docs/TRANSACTIONS.md)
- [Security and known limitations](docs/SECURITY.md)
- [Development and lifecycle](docs/DEVELOPMENT.md)
- [Testing and host evidence](docs/TESTING.md)
- [Native Arch validation runner](validation/arch/README.md)
- [Arch development packaging and removal](packaging/README.md)
- [Roadmap](docs/ROADMAP.md)
- [Step-by-step implementation plan and completion gates](docs/IMPLEMENTATION_PLAN.md)
- [License](LICENSE) and [third-party notices](NOTICE)
- [License decision](docs/decisions/ADR-0004-project-license.md)
- [Historical staged packaging report](docs/SESSION_REPORT-2026-10-25.md)
- [Current inventory, scope, CI and packaging report](docs/SESSION_REPORT-2026-10-27.md)
- [Transaction-contract follow-up report](docs/SESSION_REPORT-2026-10-27-transactions.md)

The development workflow does not change host packages, services, boot settings,
disks, or package remotes.
