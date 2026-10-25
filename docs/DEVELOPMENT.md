# Development

## Prerequisites and baseline

The workspace was initially empty and not a Git repository. Host inspection found
Windows 10.0.26200, PowerShell 7.6.5, Rust/Cargo 1.94.1 stable x86-64 MSVC, rustfmt
and Clippy. There were no prior tests or user files to preserve. No license or
repository remote was established. Docker CLI exists but its Linux engine is not
running; no service was started to work around that.

Follow-up on 21 October: the owner authorized Docker startup and then a clean
reinstallation. Docker Desktop 4.96.0 now runs the Linux engine; native checks
passed in isolated Arch userspace as UID/GID 10001. This does not establish a
full Arch VM or systemd login-session result. See TESTING for evidence.

Use stable Rust >=1.94 and the platform's Rust linker/build prerequisites. Rust
dependencies are fetched normally by Cargo. Linux native development should use
an ordinary user in an x86-64 Arch VM with an existing login session, pacman sync
databases, and optionally an already-configured system Flatpak remote. This
repository never installs these host prerequisites automatically.

## Checks

Run from the workspace root:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --locked
```

On Windows, adding Rust's user-level Linux standard-library target permits a
compile-only Linux check. This is a compiler component, not a system package:

```text
rustup target add x86_64-unknown-linux-gnu
cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --locked
cargo clippy --workspace --all-targets --target x86_64-unknown-linux-gnu -- -D warnings
```

Cross-checking does not execute Linux tests or create a bootable image.

## Configuration

No implicit user/system configuration is loaded. With no argument, safe defaults
apply. An explicit `--config FILE` must exist, decode as UTF-8 TOML and validate;
failure stops startup. The input file is capped at 16 KiB. Unknown keys fail.

The checked-in [example](../examples/waffled.toml) leaves Flatpak disabled:

| Setting | Default | Constraint |
| --- | --- | --- |
| log_level | info | error, warn, info, debug, trace |
| backend_timeout_ms | 5000 | 100..30000 inclusive |
| request_timeout_ms | 15000 | 1000..60000, strictly greater than twice backend timeout |
| max_connections | 8 | 1..32 |
| flatpak_remote | absent/disabled | existing system remote name, at most 64 ASCII bytes |

To use a remote you have already configured, copy the example to your own file,
uncomment `flatpak_remote`, and set its existing name. Waffle does not add remotes.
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
cargo run -p waffle-client -- search flatpak calculator
cargo run -p waffle-client -- metadata flatpak org.gnome.Calculator/x86_64/stable
```

The last two require an enabled configuration and matching cached remote data.
Names/versions vary with the VM. Quote multiword search text as one argument.
Mixed-source `search bash` includes explicit provider failures. The client prints
JSON, exits nonzero for transport or top-level API failure, and leaves mixed-source
partial failures in the result. `--version` works without starting the service.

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
