# Foundation session report — 20–21 October 2026

Historical first-slice report. The owner subsequently delegated license selection;
Apache 2.0 is now applied. Native validation follow-up is recorded in
[TESTING](TESTING.md) and [the runner guide](../validation/arch/README.md).

## 1. Changes

Created the first read-only Rust Foundation slice in the initially empty workspace.
Seven functional crates supply shared errors/version, strict configuration,
JSON logging, typed API/framing, package providers, client and daemon. Linux IPC
uses same-user OS credentials and private runtime paths; unsupported hosts fail
closed. Package search/basic metadata use safe allowlisted pacman/Flatpak adapters
and fixture backends, with bounds, deadlines and coordinated reads.

Initialized Git on `main`. No commits, pushes, remotes, releases, system installs,
host services, privilege changes, boot changes or disk operations were performed.

## 2. Files created

All 42 project files are new; no user files were overwritten. File groups:

- Root: Cargo.toml, Cargo.lock, README.md, .gitignore, .editorconfig.
- `crates/waffle-core/`: manifest, lib.rs, Linux runtime.rs.
- `crates/waffle-config/` and `crates/waffle-logging/`: manifests and implementations.
- `crates/waffle-system-api/`: manifest, lib.rs, packages.rs, framing.rs.
- `crates/waffle-package-engine/`: manifest, lib.rs, process.rs, providers.rs,
  tests.rs, tests/arch_read_only.rs.
- `crates/waffle-client/`: manifest, library and CLI.
- `crates/waffled/`: manifest, library, Linux listener, CLI and protocol tests.
- `examples/waffled.toml`, `packaging/README.md`.
- Product, architecture, security, development, testing, roadmap, session report
  and ADR-0001 through ADR-0003 under docs/.

Build artifacts remain ignored under target/. No LICENSE was invented. No empty
placeholder crates, scripts or root tests were created; tests belong to their
working crates. Arch package metadata and service units await native validation
and license selection.

## 3. Commands and outcomes

Formatting, Windows Clippy, 20 Windows unit tests and the locked Windows build
passed. Linux all-target compilation and Clippy passed using Rust's added
user-level Linux target libraries. Both version CLIs returned 0. Daemon startup
and client health on Windows returned the expected exit 1 with explicit Linux-only
messages. Exact commands, earlier corrected failures and test scope are recorded
in [TESTING](TESTING.md).

## 4. End-to-end evidence

The portable test exercises framed request -> caller authorization -> typed
dispatch -> real package adapter with fixture output -> typed framed response.
Health, system information, package search and metadata all work on that path.
Linux daemon/client transport and real pacman/Flatpak integration remain untested;
cross-compilation/linting does not establish runtime behavior.

## 5. Incomplete work

Linux/Arch VM runs, real backend fixtures, privileged system service, OS mutation
authorization, consent, global transactions, install/remove, installed-item listing,
progress, packaging, systemd units, GUI, AI and images are not delivered here.
The current service is an unprivileged per-user reader, a documented refinement
of the future system-service architecture. No complete package-manager or OS claim.

## 6. Security limitations

Same-UID processes share trust. Socket/path races against that same user/root
are not eliminated with directory-descriptor APIs. Native read parsers and process
cancellation require live validation; child kill-on-drop does not supervise a
whole process tree. Flatpak cache preference does not ensure offline use. Read
coordination is not a global package transaction lock. Full details are in
[SECURITY](SECURITY.md). No telemetry or elevation endpoint exists.

## 7. Exact next steps

1. Move/use this workspace in a normal-user x86-64 Arch VM; execute the normal
   checks and opt-in integration commands in TESTING.
2. Run daemon/client commands in DEVELOPMENT and verify real socket permissions,
   caller isolation, startup/shutdown, stale paths and interrupted reads.
3. Record backend versions/live fixtures and resolve compatibility findings.
4. Select project licensing, then add staged Arch packaging and a validated unit.
5. Design a narrow OS-authorized mutation helper and transaction/approval tests
   before adding any install/remove operations. OS images follow later.

## 8. Decisions

**Owner decision required before distribution:** choose the project license.
No choice is needed to inspect or continue local testing of this slice.

**Decided independently:** Rust 1.94 baseline, seven real crates, JSON-lines API v1,
Linux Unix socket without Windows/TCP fallback, non-root same-user development
daemon, explicit disabled-by-default Flatpak remote, fixed native executable
paths, one package-read slot, bounded outputs/results and no mutation API.
Tests stay in crates; packaging and units are deferred pending native validation.
