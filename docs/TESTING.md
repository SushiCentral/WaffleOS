# Testing and evidence

## Foundation 0.1.1 — current validation, 25 October 2026

| Actually executed check | Result |
| --- | --- |
| Windows formatting and all-target Clippy, warnings denied | Passed |
| Windows locked workspace tests | 22 passed |
| Arch formatting, Clippy and locked debug build | Passed |
| Arch release workspace tests inside makepkg | 25 passed, 2 opt-in backend tests ignored |
| Latest Python tooling safety suite, Windows and Arch | 18 passed on each |
| Explicit native pacman search/exact metadata integration | Passed |
| Actual client, daemon, permissions, malformed protocol and shutdown | Passed in Arch userspace |
| Backend timeout, output overflow and cancellation with a real descendant | All three stop leader and descendant |
| Delegated cgroup v2 with a descendant in a new Unix session | [Passed in QEMU](validation/backend-cgroup-2026-11-30.json) after leader exit, timeout, output overflow, and cancellation. Each per-command cgroup was removed. |
| Arch 0.1.1 package build, archive/notice checks and staged binary reads | Passed |
| Direct-kernel Arch boot and package lifecycle in unprivileged QEMU TCG | Passed: clean install, user service and reads, cross-user/root denial, pacman-lock preservation, enable/restart/stop/start/disable/reinstall, 0.1.0→0.1.1 upgrade and removal |
| Flatpak 1.18.4 signed local repository CLI and recorded parser fixture | Passed |
| Flatpak cached native integration against that file remote | Failed: no per-user cached summary |
| Flatpak 1.18.6 cached search and metadata from a signed synthetic HTTP remote | Passed through the native engine and CLI/daemon with the loopback server stopped |
| Flatpak 1.18.6 cached search and metadata against public Flathub | Passed with a warmed cache online and offline. An empty cache returned `backend_failure` for both requests. |

The [native runner evidence](validation/arch-native-0.1.1-2026-10-25.json)
records the debug run before the additional recorded Flatpak fixture test.
The [release package evidence](validation/arch-package-0.1.1-2026-10-25.json)
and [notice inventory](validation/arch-dependency-licenses-0.1.1-2026-10-25.json)
describe the exact built artifact. Its makepkg safety suite had 16 tests; the
two additional guest-refusal checks subsequently passed on both hosts.

The [disposable VM report](validation/system-vm-upgrade-2026-10-25.json) records
the successful Arch 7.2.11, pacman 7.1.0, systemd 262 and QEMU 11.1.2 run. The
guest directly installed the supplied 0.1.0 package, upgraded to 0.1.1, then
removed it. Its QEMU serial log is retained in the ignored local `.local/`
directory. TCG-only user-manager deadlines and service start-counter resets are
test-harness settings; product defaults and the packaged unit were unchanged.

Native tools: Rust/Cargo 1.99.1, pacman 7.1.0/libalpm 16.0.1, systemd 262.1,
Flatpak 1.18.4. The read-only container runs as UID/GID 10001. Prerequisites
were installed only inside the authorized disposable containers. No production
package mutation endpoint was added. Current locked tests and Clippy commands
remain the ones documented below; the full Linux suite now requires Python for
the subprocess fixture, never for production backend selection.

The [Flatpak fixture](validation/flatpak-local-fixture-2026-10-25.json) records
a synthetic application exported through the real signed CLI pipeline. No
application/runtime was installed. The [failed cached run](validation/flatpak-cached-failed-2026-10-25.json)
is retained as a failure. On 30 November 2026, the [signed HTTP fixture](validation/flatpak-cached-2026-11-30.json)
warmed the ordinary user's cache over loopback in a network-disabled Arch
container. The real Flatpak CLI returned the same catalog row after the server
stopped, and Waffle's native engine and CLI/daemon both passed search and exact
metadata checks. The [public Flathub run](validation/flathub-catalog-2026-11-30.json)
loaded 3,574 catalog rows from the existing signed system remote. Waffle found
GNOME Calculator and retrieved its exact metadata before and after disconnecting
the container. Raw cached output matched byte for byte across the outage. The
remote configuration stayed unchanged and zero Flatpak apps or runtimes were
installed. This records one remote and Flatpak version. The ordinary validation
runner never adds or refreshes remotes.

Keep detached-process/cgroup ownership, real external transaction races,
privileged authorization/consent, mutation interruption/recovery, signed release
repositories and distribution upgrades separate from read-only tests. Direct
kernel boot on an ext4 test disk establishes no GRUB, Btrfs rollback, installer,
KDE/Wayland or production image result.

The sections below retain earlier run records and original coverage notes.
Statements such as "not executed" in those historical sections describe those
earlier checkpoints; the current results above supersede them where tested.

## Earlier staged packaging 0.1.0 — 25 October 2026

The new local Arch recipe builds and stages the release binaries, user unit,
documentation, 48 dependency notices and Rust standard-library notices. Validation
runs without installing a package or enabling a service. See
[packaging](../packaging/README.md) for exact commands and prerequisites.

Actually executed:

- Windows `python -m unittest discover -s scripts/tests -v`: 13 safety tests passed.
  Tests cover deterministic source checksums, private/cache exclusions, dev-only
  dependency exclusion, license selection/failure, tampered notices, stage path
  refusal and bounded native-runner cleanup.
- Windows `cargo fmt --all -- --check` and
  `cargo clippy --workspace --all-targets --locked -- -D warnings`: passed.
- Native makepkg release build and `cargo test --release --locked --workspace`:
  23 passed; the two opt-in backend tests remain ignored in this suite.
- Native makepkg's packaging safety suite, archive generation and inspection,
  pacman's read-only archive info query, dependency-notice hashes, dynamic linkage,
  binary versions, user-unit offline verification and direct packaged-binary
  health/pacman search/metadata/shutdown checks: passed.

The final native safety suite passed all 13 tests. Package inspection also checked
that SPDX metadata matches the selected licenses. Generated `.SRCINFO` is saved
beside the PKGBUILD. The [passing package evidence](validation/arch-package-2026-10-25.json)
records the archive SHA-256, 97 regular archive files (including three package
metadata files), 48 dependency records, compiler/backend versions and limitations.
The [dependency inventory](validation/arch-dependency-licenses-2026-10-25.json)
includes upstream expressions, selections and hashes; notice texts themselves
are inside the package. The copied archive's hash was verified on Windows.

The collector stopped the first attempt on an unreviewed upstream license
expression; explicit choices were reviewed and added. A later offline user-unit
check lacked a runtime directory; a temporary private runtime fixed it. Earlier
failed attempts are retained locally and are not counted as passes. No root
package install/remove or systemd user-manager startup is established by this
workflow. Docker's native environment remained the approved 21 October Arch
image with Rust/Cargo 1.99.1, pacman 7.1.0 and systemd 262 tools.

The current native package evidence and reviewed dependency inventory are saved
with the session's artifacts; the final source archive, package bytes and build
log are under `.local/arch-package/validated-2026-10-25/`. Actual VM installation, systemd enforcement,
upgrade/removal and live Flatpak are still future checks.

## Current validation — 21 October 2026

The owner authorized Docker startup and a complete reinstall after the old
installation failed. Docker Desktop 4.96.0 / Linux engine 29.9.1 now works in
per-user WSL2 mode. The stopped prior VM disk was copied and SHA-256 verified,
with settings/client configuration retained in ignored local backup storage.

Original Waffle code/documentation now use Apache 2.0. All seven Cargo packages
report `Apache-2.0`; third-party licensing remains separate.

| Final check actually run | Outcome |
| --- | --- |
| Windows `cargo fmt --all -- --check` | Pass |
| Windows `cargo clippy --workspace --all-targets --locked -- -D warnings` | Pass |
| Windows `cargo test --workspace --locked` | 21 passed, 0 failed |
| Linux-target Clippy on Windows | Pass; compile/lint only |
| Native Arch runner safety tests | 5 passed |
| Native Arch formatting / all-target Clippy / locked build | Pass |
| Native Arch `cargo test --workspace --locked` | 23 passed, 0 failed; 2 opt-in integration tests ignored |
| Explicit native pacman integration | 1 passed, 0 failed |
| Real CLI -> authenticated Unix socket -> daemon -> pacman | Pass |
| 0600 socket, 0700 runtime, malformed/version/spoofed/oversized requests | Pass |
| Duplicate startup, SIGTERM/SIGINT, restart, inode cleanup, path collision, unsafe runtime | Pass |
| Live Flatpak, full VM, systemd session, actual cross-user denial | Not tested |

Native environment: ordinary UID/GID 10001, x86-64 Arch userspace, Rust/Cargo
1.99.1, pacman 7.1.0 / libalpm 16.0.1, Docker Linux containers under WSL2. No host
workspace mount, Docker socket mount, published port or added capability was used.
The base image digest is pinned; rolling package repositories prevent a claim of
bit-for-bit reproducibility.

The actual runner command was `python scripts/validate_arch.py`. See the
[runner guide](../validation/arch/README.md) and [machine-readable passing evidence](validation/arch-2026-10-21.json).
Complete local logs remain in `.local/validation/`. Evidence timestamps are UTC;
the successful runs occurred after midnight on 21 October in Asia/Calcutta.

A first container attempt failed before checks because its workspace directory
was root-owned. Explicit directory ownership fixed that environment error. A
native process test also now uses metadata semantics when checking failed exits,
separate from pacman's documented empty-search exit behavior. These corrections
are not counted as earlier passes.

Recorded [pacman fixtures](../crates/waffle-package-engine/tests/fixtures/README.md)
contain actual selected fields for core/bash 5.3.20-1. Their new regression test
passed on both Windows and Arch. Existing Flatpak fixtures are synthetic; no
remote was silently added for testing.

### Remaining validation

The VM milestone now covers direct-kernel boot, systemd user sessions,
different-user/root denial, a preserved external pacman lock, and package/service
lifecycle. The commands and initial baseline below are retained as historical
evidence. Statements about tests not run in that baseline describe the first
session only; the current result table above supersedes them.

## Session: 20–21 October 2026

Host: Windows 10.0.26200, PowerShell 7.6.5, stable Rust/Cargo 1.94.1,
`x86_64-pc-windows-msvc`. Initially empty directory: no branch, manifests, tests
or license. Git was initialized on `main` without commits or remotes.

| Check actually run | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | Pass on Windows |
| `cargo test --workspace` | Pass: 20 unit tests; 0 failures |
| `cargo build --workspace --locked` | Pass on Windows |
| `cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --locked` | Pass: compile only |
| `cargo clippy --workspace --all-targets --target x86_64-unknown-linux-gnu -- -D warnings` | Pass: compile/lint only |
| `target/debug/waffled.exe --version` | Exit 0, `waffled 0.1.0` |
| `target/debug/waffle-client.exe --version` | Exit 0, `waffle-client 0.1.0` |
| `target/debug/waffled.exe --config examples/waffled.toml` | Expected exit 1: Linux credentials required |
| `target/debug/waffle-client.exe health` | Expected exit 1: Linux transport required |
| Project text and local Markdown link inspection | Pass: 42 files, no whitespace or broken-link findings |

Cargo fetched Rust dependencies and created Cargo.lock for version control.
`rustup target add x86_64-unknown-linux-gnu` added user-level compiler libraries
for Linux cross-checking. No system package/service was installed or started.
Docker's Linux engine was unavailable, so no Linux runtime environment was used.

The first test run caught extra fields being accepted on parameterless enum
operations. Empty struct variants now enforce strict fields, and the regression
passes. Linux Clippy also caught a cleanup style warning; it was fixed before
the final successful check. Earlier failures are not represented as final passes.

## Coverage actually executed

- Configuration defaults, partial files, bounds, unknown keys, bad level/remote,
  missing file, oversized input and non-echoing errors.
- Shared error display/version, client deadline bounds, unsupported-host refusal,
  CLI rejection of mutations/unknown sources.
- Versioned decoding, malformed data, unknown operations, identity spoofing
  fields, unsupported versions, response serialization and bounded framing.
- Pacman and Flatpak search/metadata with fixtures through the real adapters.
- Empty results, partial provider failures, unavailable/timed-out/failed mocks,
  hostile output and invalid identifiers, exact package identity, result caps.
- Argument-array construction, literal regex escaping, option/shell-like strings
  and pacman's special lone-hyphen target behavior.
- Concurrent package requests and cancellation releasing the read permit.
- Framed in-memory transport through daemon authorization, request dispatch,
  real adapter parsing and typed response for all four operations.
- Unknown/other/root caller rejection before decoding, oversized messages and
  idle-connection timeout enforcement.

The framed vertical-slice test uses Tokio in-memory streams and fixture command
output. The separate VM and native Arch checks above cover live Linux sockets,
package queries and the process timeout implementation.

## Linux-only tests: executed

Linux tests cover actual Unix sockets, 0600 permissions, peer credentials,
duplicate binding refusal, shutdown/cleanup, unsafe directory and symlink
rejection. Native process tests cover real timeout/exit behavior, missing and
non-executable programs, stdout overflow and non-UTF-8 output. These use ordinary
read-only coreutils and `/dev/null`/`/dev/zero` without changing the host.

They are excluded by cfg on Windows. The normal locked suite and package
lifecycle checks above execute them on Linux. No claim is made about crash
recovery, bootloader behavior or transaction interruption.

## Native Arch tests: opt-in

In an ordinary-user x86-64 Arch VM with existing databases and tools:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --locked
WAFFLE_ARCH_INTEGRATION=1 cargo test -p waffle-package-engine --test arch_read_only pacman_search_then_exact_metadata -- --ignored --exact
```

For Flatpak, name an existing default system remote with existing catalog data:

```sh
WAFFLE_ARCH_INTEGRATION=1 WAFFLE_TEST_FLATPAK_REMOTE=your-existing-remote cargo test -p waffle-package-engine --test arch_read_only flatpak_cached_catalog_then_metadata -- --ignored --exact
```

These ignored tests are additionally gated by explicit environment consent and
an Arch os-release check. They do not refresh pacman databases, add remotes,
install, remove, or request elevation. Flatpak cached mode may still contact its
configured remote. Record `pacman --version`, `flatpak --version`, observed cache
behavior and actual output fixtures when running them.

## Remaining VM validation

Further checks include interrupted requests, missing backends, empty/stale
catalogs and real concurrent pacman activity. Signal shutdown and process bounds
have native Arch userspace coverage; installer, distribution update, bootloader
and Btrfs recovery remain later milestones. No privileged mutation API is part
of this release.
