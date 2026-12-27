# Development

## Prerequisites and baseline

The current development line is Foundation 0.2.0 / local API 2. Windows supports
portable checks; an ordinary-user Arch environment supplies native backends.
The 0.1.1 to 0.2.0 service upgrade passed in a disposable direct-kernel QEMU
guest. It did not test GRUB, Btrfs, the installer or a desktop. Historical setup
notes and version-specific results remain in [TESTING.md](TESTING.md).

Use stable Rust >=1.94 and the platform's Rust linker/build prerequisites. Rust
dependencies are fetched normally by Cargo. Linux native development should use
an ordinary user in an x86-64 Arch VM with an existing login session, pacman sync
databases, a C17 compiler and pacman's libalpm headers for the native preview
helper. Flatpak is optional. Tooling tests require Python 3.11+ (tomllib);
Linux Rust subprocess tests also need `/usr/bin/python3`. This
repository never installs these host prerequisites automatically.

## Checks

Run from the workspace root:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --features waffle-client/vm-upgrade-cli --locked -- -D warnings
cargo test --workspace --features waffle-client/vm-upgrade-cli --locked
cargo build --workspace --locked
python -m unittest discover -s scripts/tests -v
```

The `vm-upgrade-cli` feature includes tests for the optional `wafflectl`
command. To run its tests alone, use
`cargo test -p waffle-client --locked --features vm-upgrade-cli --bin wafflectl`.
Only the [disposable upgrade guest](../validation/arch/README.md#authorized-upgrade-guest)
supplies the matching write-capable helper and authorization rules.

On Windows, adding Rust's user-level Linux standard-library target permits a
compile-only Linux check. This is a compiler component, not a system package:

```text
rustup target add x86_64-unknown-linux-gnu
cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --locked
cargo clippy --workspace --all-targets --target x86_64-unknown-linux-gnu --locked -- -D warnings
```

Cross-checking does not execute Linux tests or create a bootable image.
Run `cargo test -p waffle-transactions --locked` for the coordinator and
simulated backend. Linux also tests journal locking, runtime shutdown and
the private transaction protocol. The [offline container](../validation/arch/README.md#signed-flatpak-transaction-container)
runs the same test-only adapter without booting a VM. The [signed guest](../validation/arch/README.md#per-user-flatpak-transaction-guest)
runs the opt-in libflatpak lifecycle as a fresh user in QEMU. It never
modifies the host installation. See [TRANSACTIONS.md](TRANSACTIONS.md) for
the test-only API and current limitations.
The [GitHub workflow](../.github/workflows/checks.yml) runs Windows/Linux checks
with Rust 1.94.1 and stable, plus an ordinary-user Arch container job. Its token
is read-only and checkout is pinned to an immutable commit without persisted
credentials. Adding a workflow locally does not establish a hosted passing run.

## Configuration

No implicit user/system configuration is loaded. With no argument, safe defaults
apply. An explicit `--config FILE` must exist, decode as UTF-8 TOML and validate;
failure stops startup. The input file is capped at 16 KiB. Unknown keys fail.

The checked-in [example](../examples/waffled.toml) leaves Flatpak catalog access
disabled. Local inventory remains available when the Flatpak tool is installed:

| Setting | Default | Constraint |
| --- | --- | --- |
| log_level | info | error, warn, info, debug, trace |
| backend_timeout_ms | 5000 | 100..30000 inclusive |
| request_timeout_ms | 15000 | 1000..60000, strictly greater than twice backend timeout |
| max_connections | 8 | 1..32 |
| flatpak_remote | absent/catalog disabled | existing remote name in selected scope, at most 64 ASCII bytes |
| flatpak_scope | system | system default installation, or daemon-owner user installation |

To use a remote you have already configured, copy the example to your own file,
uncomment `flatpak_remote`, set its existing name, and select `flatpak_scope`.
Inventory does not require the remote to exist and includes all applications in
the selected scope, even if they came from other remotes. Waffle does not add remotes.
This is a user-owned development configuration; it is not privileged policy.

```sh
cargo run -p waffled -- --config examples/waffled.toml
```

In another Arch VM terminal:

```sh
cargo run -p waffle-client -- health
cargo run -p waffle-client -- system-info
cargo run -p waffle-client -- search system bash
cargo run -p waffle-client -- metadata system core/bash
cargo run -p waffle-client -- updates
cargo run -p waffle-client -- upgrade-preview
cargo run -p waffle-client -- installed system
cargo run -p waffle-client -- installed system 100
cargo run -p waffle-client -- installed all
# Requires the Flatpak tool
cargo run -p waffle-client -- installed flatpak
# Requires a configured remote and matching catalog data
cargo run -p waffle-client -- updates flatpak
# Substitute an installed ID from the configured remote
cargo run -p waffle-client -- update-info flatpak org.gnome.Calculator/x86_64/stable
cargo run -p waffle-client -- updates flatpak runtime
cargo run -p waffle-client -- update-info flatpak runtime org.gnome.Platform/x86_64/48
cargo run -p waffle-client -- runtime-apps flatpak org.gnome.Platform/x86_64/48
cargo run -p waffle-client -- search flatpak calculator
cargo run -p waffle-client -- metadata flatpak org.gnome.Calculator/x86_64/stable
```

Names/versions vary with the VM. Quote multiword search text as one argument.
Mixed-source `search bash` includes explicit provider failures. The client prints
JSON, exits nonzero for transport or top-level API failure, and leaves mixed-source
partial failures in the result. `--version` works without starting the service.

`updates flatpak` lists application updates for one configured remote and
installation. `update-info flatpak ID` reads the full installed and catalog
commits of an exact deployed application. To inspect dependencies, run
`updates flatpak runtime` and then `update-info flatpak runtime ID` using a
runtime ID from the list. Omit the `runtime/` prefix. To list installed apps
that declare the exact runtime, use `runtime-apps flatpak ID`. This last
query also works without a configured remote. Each list has its own
750-entry cap. See [scope and commit prefixes](ARCHITECTURE.md#flatpak-application-updates).

`updates` lists up to 750 Arch update candidates using current cached data.
Check `outcome.data.results.truncated` for omitted candidates. `upgrade-preview`
asks libalpm to resolve an advisory full upgrade. Neither command refreshes
repositories, downloads packages or applies changes. See the
[wire format and limits](ARCHITECTURE.md#arch-updates-and-upgrade-preview).

`installed [all|system|flatpak [OFFSET]]` returns pages of at most 100 items.
The default source is `all`. Continue with the same source and the value of
`outcome.data.results.next_offset` until the field is null.
`total` covers successful providers only; combined results retain provider
failures. Pages query live state anew, so external changes can shift offsets.
Pacman installed IDs are plain names and their origins are null; use search to
obtain a repository/name ID for catalog metadata. Flatpak IDs retain architecture
and branch. Neither a remote name nor an origin label establishes trust.

When upgrading from 0.1.x, update the daemon and client together and explicitly
restart the user service. Old/new API versions fail closed. No automatic restart
is added. The VM upgrade harness retains the old client when checking an old
daemon across a protocol-changing upgrade. See [Testing](TESTING.md) for the
results of each installed upgrade test.

## Lifecycle and host changes

Development runs directly from `target/debug`; no installation, root, service
enablement, host package install, boot settings or disk changes are needed. Press
Ctrl+C or send SIGTERM to the exact daemon process to stop. Do not run with sudo.
The session supplies XDG_RUNTIME_DIR; do not point it at a shared directory.

After a crash, startup refuses an existing socket. First establish that your
previous daemon has stopped. Inspect only the exact
`$XDG_RUNTIME_DIR/waffle/waffled.sock` path, check it is your socket inside your
0700 directory, then remove that socket alone manually. Never remove a whole
runtime directory or another user's path. Normal shutdown performs inode-checked
socket cleanup automatically. There is no automatic stale-path deletion.

An Arch development package can now be built and inspected without installing it.
No package or unit has been installed/enabled on the host. Build artifacts stay
ignored; retain Cargo.lock in version control. See [packaging](../packaging/README.md)
and the [native validation runner](../validation/arch/README.md).
