# Waffle OS Foundation

The elegance of macOS. The freedom of Linux. The intelligence of AI.

This repository contains the first **read-only Rust Foundation slice**, not a
bootable distribution. Waffle targets Arch Linux, KDE Plasma, and Wayland. There
is no GUI, installer, AI integration, package mutation, or OS image here yet.

## Current state

| Capability | Status |
| --- | --- |
| Seven-crate Cargo workspace, errors, configuration, JSON logging | Implemented |
| Versioned API and bounded request/response framing | Implemented |
| Health, system information, package search/basic metadata | Implemented; real client/daemon and pacman reads pass in Arch container |
| Linux Unix socket, same-user kernel credentials, private runtime directory | Implemented; native socket, permissions and lifecycle checks pass |
| pacman search/info and one existing system Flatpak remote | Partial: pacman verified natively; recorded Flatpak 1.18.4 output passes, cached remote integration still unverified |
| Install, remove, refresh, updates, installed-item listing | Planned; unavailable through this API |
| Root system service, polkit authorization, package transactions | Planned |
| Local Arch package and opt-in systemd user unit | Staged package validated; actual install/remove and user-manager startup untested |
| ISO, Btrfs recovery, GRUB, Calamares, desktop branding | Planned; not tested |

## Build and verify

Use stable Rust 1.94 or newer with Cargo, rustfmt and Clippy. The lockfile is
included. Original Waffle code and documentation use [Apache 2.0](LICENSE);
third-party components retain their own licenses. See [NOTICE](NOTICE) and the
[license decision](docs/decisions/ADR-0004-project-license.md).

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --locked
```

On Windows, portable tests run and the daemon/client refuse native transport.
On a non-root Arch VM login session, run in two terminals:

```sh
cargo run -p waffled
```

```sh
cargo run -p waffle-client -- health
cargo run -p waffle-client -- system-info
cargo run -p waffle-client -- search system bash
cargo run -p waffle-client -- metadata system core/bash
```

These commands use existing databases only; they do not install or refresh
packages. Flatpak requires explicit configuration of an existing system remote.
Search results identify their source and origin; an origin is not a trust
endorsement. Flatpak's cached mode prefers cache but does not guarantee offline
operation. See [development](docs/DEVELOPMENT.md) for exact settings and commands.

## Documentation

- [Product foundation](docs/PRODUCT_FOUNDATION.md)
- [Architecture and protocol](docs/ARCHITECTURE.md)
- [Security and known limitations](docs/SECURITY.md)
- [Development and lifecycle](docs/DEVELOPMENT.md)
- [Testing and host evidence](docs/TESTING.md)
- [Native Arch validation runner](validation/arch/README.md)
- [Arch development packaging and removal](packaging/README.md)
- [Roadmap](docs/ROADMAP.md)
- [Session report](docs/SESSION_REPORT.md)
- [License and native-validation follow-up](docs/SESSION_REPORT-2026-10-21.md)
- [Staged packaging report](docs/SESSION_REPORT-2026-10-25.md)

No system packages, services, boot settings, disks, or remotes are changed by the
development workflow. No telemetry or cloud account is present.
