# WaffleOS

The elegance of macOS. The freedom of Linux. The intelligence of AI.

WaffleOS is an early Rust foundation for an Arch Linux desktop targeting KDE
Plasma and Wayland. The development client and daemon expose read-only system
and package queries. A GUI, installer, AI integration, and bootable image are
planned.

## Clone and build

You need stable Rust 1.94 or newer, Cargo, rustfmt, and Clippy. Native Arch
builds also need a C compiler and the libalpm headers from pacman. The first Cargo
build needs network access to download locked dependencies. Install Rust with
[rustup](https://rustup.rs/) and add the required components if they are missing:

```sh
rustup toolchain install stable
rustup component add rustfmt clippy
```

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
```

The checked-in `Cargo.lock` keeps dependency versions consistent. Cargo writes
build output to `target/`, which is ignored by Git.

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
cargo run --locked -p waffle-client -- installed
cargo run --locked -p waffle-client -- updates
cargo run --locked -p waffle-client -- upgrade-preview
cargo run --locked -p waffle-client -- search system bash
cargo run --locked -p waffle-client -- metadata system core/bash
```

These commands read existing system databases and do not install or refresh
packages. The `installed` command lists up to 1,000 local Arch packages by name
and version, with a flag if the list was truncated. The `updates` command shows
installed and available versions from the existing cache. An empty result
means the cache contains no newer versions.

`upgrade-preview` resolves additions, upgrades, removals, and replacements
against the same local data. Its result is advisory and can change as the
package databases change.

Flatpak support is disabled by default. To use it, configure the name of an
existing system remote in your own config; WaffleOS never adds a remote.
See [Development](docs/DEVELOPMENT.md) for config details and lifecycle guidance.

On Windows, formatting, compilation, and portable tests are supported, but the
native daemon/client transport is unavailable. Arch-specific package operations
require Arch Linux; Docker validation is optional and is not needed to build or
test the portable Rust workspace.

## Current capabilities

| Capability | Status |
| --- | --- |
| Seven-crate Cargo workspace, errors, configuration, JSON logging | Implemented |
| Versioned API and bounded request/response framing | Implemented |
| Health, system information, package search/basic metadata | Implemented; native client/daemon and pacman reads pass in Arch container |
| Linux Unix socket, same-user kernel credentials, private runtime directory | Implemented; socket, permissions and lifecycle checks pass |
| pacman search/info and one existing system Flatpak remote | Native Arch checks passed for pacman, a signed synthetic Flatpak catalog, and the public Flathub catalog with a warmed cache. |
| Installed package listing | Implemented for the local Arch package database |
| Available update listing | Reads cached Arch repository data, which may be stale |
| Full-upgrade preview | Resolves cached Arch package metadata without applying the plan |
| Install, remove, refresh, and apply updates | Planned; unavailable through this API |
| Root system service, polkit authorization, package transactions | Planned |
| VM-only approved upgrade | `wafflectl vm-upgrade` shows live progress and reports required recovery after an interruption. Passed in [disposable Arch QEMU](validation/arch/README.md#authorized-upgrade-guest). |
| Local Arch package and opt-in systemd user unit | Install, upgrade, removal, and user-service lifecycle passed in [Arch QEMU](docs/validation/system-vm-upgrade-2026-10-25.json). |
| ISO, Btrfs recovery, GRUB, Calamares, desktop branding | Planned |

Search results identify their source and origin; an origin is not a trust
endorsement. Flatpak cached mode prefers cache but does not guarantee offline
operation. No telemetry or cloud account is present.

## Documentation

- [Product foundation](docs/PRODUCT_FOUNDATION.md)
- [Architecture and protocol](docs/ARCHITECTURE.md)
- [Security and known limitations](docs/SECURITY.md)
- [Development and lifecycle](docs/DEVELOPMENT.md)
- [Testing and host evidence](docs/TESTING.md)
- [Native Arch validation runner](validation/arch/README.md)
- [Arch development packaging and removal](packaging/README.md)
- [Roadmap](docs/ROADMAP.md)
- [License](LICENSE) and [third-party notices](NOTICE)
- [License decision](docs/decisions/ADR-0004-project-license.md)
- [Latest packaging report](docs/SESSION_REPORT-2026-10-25.md)

The development workflow does not change host packages, services, boot settings,
disks, or package remotes.
