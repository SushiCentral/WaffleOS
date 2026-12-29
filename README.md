# WaffleOS

The elegance of macOS. The freedom of Linux. The intelligence of AI.

WaffleOS is an early Rust foundation for an Arch Linux desktop targeting KDE
Plasma and Wayland. Foundation **0.2.0** uses **API 2** for read-only system
and package queries. A GUI, installer, AI integration and bootable image are
planned.

## Clone and build

You need stable Rust 1.94 or newer, Cargo, rustfmt, and Clippy. Native Arch
builds also need a C17 compiler and the libalpm headers from pacman. The first Cargo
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
cargo clippy --workspace --all-targets --features waffle-client/vm-upgrade-cli --locked -- -D warnings
cargo test --workspace --features waffle-client/vm-upgrade-cli --locked
python -m unittest discover -s scripts/tests -v
```

The `vm-upgrade-cli` feature includes tests of the optional VM command's
parser and status handling without launching a guest or applying changes.

The checked-in `Cargo.lock` keeps dependency versions consistent. Cargo writes
build output to `target/`, which is ignored by Git.
The Python tooling checks need Python 3.11 or newer. Linux Rust subprocess tests
also require `/usr/bin/python3`; Windows portable Rust tests need no Python.

## Run on Arch Linux

Use an ordinary, non-root account in an x86-64 Arch Linux login session with
existing pacman sync databases. Start the daemon in one terminal.

```sh
cargo run --locked -p waffled
```

Query the daemon in a second terminal.

```sh
cargo run --locked -p waffle-client -- health
cargo run --locked -p waffle-client -- system-info
cargo run --locked -p waffle-client -- installed
cargo run --locked -p waffle-client -- updates
cargo run --locked -p waffle-client -- upgrade-preview
cargo run --locked -p waffle-client -- search system bash
cargo run --locked -p waffle-client -- metadata system core/bash
cargo run --locked -p waffle-client -- installed system
cargo run --locked -p waffle-client -- installed system 100
# Optional, requires Flatpak
cargo run --locked -p waffle-client -- installed flatpak
# Requires an existing configured remote
cargo run --locked -p waffle-client -- updates flatpak
# Replace the example with an ID from the update list
cargo run --locked -p waffle-client -- update-info flatpak org.gnome.Calculator/x86_64/stable
# Separate list and exact comparison for runtimes
cargo run --locked -p waffle-client -- updates flatpak runtime
cargo run --locked -p waffle-client -- update-info flatpak runtime org.gnome.Platform/x86_64/48
cargo run --locked -p waffle-client -- runtime-apps flatpak org.gnome.Platform/x86_64/48
```

These commands read existing system databases and do not install or refresh
packages. `installed` returns up to 100 items per page across both sources.
Use `installed system` for Arch packages only. To continue, pass the returned
`next_offset` with the same source (`all`, `system` or `flatpak`). An unavailable
source appears in `failures` when querying both.

`updates` compares installed Arch versions with the existing repository cache.
`upgrade-preview` resolves upgrades, new dependencies, removals and replacements
against that same data. Both results can be stale. The preview is advisory and
does not authorize any changes.

Flatpak inventory needs the Flatpak tool and reads the system installation by
default. Set `flatpak_scope = "user"` to select the daemon owner's installation.
Catalog search, metadata and update checks require an existing remote
in the selected scope. `updates flatpak` lists apps. `updates flatpak runtime`
lists runtimes, including any extensions reported as runtimes by Flatpak.
Use the ID from the matching list for `update-info`. The daemon checks the
installed origin, name, architecture and branch before reporting both full
commits. A cached catalog can be stale and a different commit alone cannot
establish which version is newer. If a previous API 2 daemon reports an unsupported
operation, restart it after updating both binaries.
WaffleOS never adds a remote.

`runtime-apps flatpak ID` reads installed apps that declare a particular
runtime. It works without a remote. Only apps in the configured installation
are checked. An empty result cannot tell you whether the runtime is safe to
remove. See [runtime lookups](docs/ARCHITECTURE.md#flatpak-runtime-updates).
See [Development](docs/DEVELOPMENT.md) for config details and lifecycle guidance.

**Upgrading from 0.1.x** requires updating both binaries and explicitly
restarting the daemon. API 1 and API 2 deliberately reject mismatched clients.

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
| pacman and Flatpak catalogs | Search and metadata for pacman and one configured Flatpak remote. See [dated cache tests](docs/TESTING.md). |
| Installed packages | Paged Arch and Flatpak inventory with explicit installation scope |
| Flatpak update checks | List apps or runtimes separately and compare full commits for one exact ref |
| Arch updates and full-upgrade preview | Read existing repository data without applying a plan |
| Transaction review and journal | Separate library with exact plan review, journal replay and read-only reconciliation |
| User Flatpak transactions | Opt-in [signed fixture in QEMU](validation/arch/README.md#per-user-flatpak-transaction-guest) for install, update, removal, progress after reconnecting and partial failure recovery checks |
| VM-only approved upgrade | Opt-in [QEMU experiment](validation/arch/README.md#authorized-upgrade-guest) with live progress and interruption reporting |
| Package installation, removal, refresh and applying updates via the daemon | Planned, along with OS authorization and a privileged service |
| Arch package and opt-in systemd user unit | [Package validation](packaging/README.md) is separate from the [installed VM lifecycle](docs/TESTING.md). |
| GitHub checks | [Five hosted checks passed on `c21f63b`](https://github.com/SushiCentral/WaffleOS/actions/runs/52187986338). See the [validation checklist](docs/TESTING.md#shared-flatpak-runtime-checklist) for the subsequent guest results and next steps. |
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
- [27 October inventory, scope, CI and packaging report](docs/SESSION_REPORT-2026-10-27.md)
- [Transaction-contract follow-up report](docs/SESSION_REPORT-2026-10-27-transactions.md)

The development workflow does not change host packages, services, boot settings,
disks, or package remotes.
