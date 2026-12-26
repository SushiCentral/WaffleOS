# Foundation 0.2.0: inventory, scope, cache validation and development checks

## What changed and why

Completed the next read-only foundation batch from the
[implementation plan](IMPLEMENTATION_PLAN.md). Installed inventory gives future
Store/transaction clients accurate local state. Explicit Flatpak scope prevents
user/system identity ambiguity. Separate installed values avoid inventing
pacman repository origins. Automated checks and corrected status documents make
the next writable stage reviewable against a concrete baseline.

The development version is 0.2.0 and wire protocol is 2. Version 1 is rejected;
update both binaries and explicitly restart an older daemon. No install/remove,
refresh, upgrade, privileged helper, progress/event bus or GUI API was added.

## Files created or modified

- `docs/IMPLEMENTATION_PLAN.md`: all 13 stages, ordering rationale and completion gates.
- `docs/decisions/ADR-0007-installed-inventory-and-scope.md`: identities, paging,
  scope, compatibility and cache-location decisions.
- `crates/waffle-system-api/`: scope and installed values, bounded page query and
  response, protocol 2 and validation tests.
- `crates/waffle-config/`: explicit Flatpak scope, with system default preserved.
- `crates/waffle-package-engine/`: fixed read commands, parsers, live paging,
  local-only Flatpak inventory, XDG cache preservation and tests.
- `crates/waffled/` and `crates/waffle-client/`: dispatch/configuration and
  `installed [all|system|flatpak [OFFSET]]` diagnostic commands.
- `.github/workflows/checks.yml`: minimum/stable Rust on Windows/Linux plus
  bounded, network-isolated native Arch/cache tests. Read-only token and
  immutable checkout pin; no publishing/release permissions.
- `validation/arch/Dockerfile.flatpak`, `scripts/validate_flatpak_fixture.py` and
  its boundary tests: opt-in signed synthetic HTTP-cache validation.
- Existing validation/packaging scripts: protocol 2, inventory/scope checks and
  preservation of an old matching client in future protocol-changing VM upgrades.
- README, architecture/security/development/testing/roadmap and packaging guides:
  current behavior, prerequisites, historical evidence and actual gaps.
- `.gitattributes` and `.dockerignore`: consistent text checkouts and exclusions
  for local build/private environment data in test-image contexts.
- Cargo manifests/lockfile: workspace version and internal configuration/API
  dependency only; external locked Rust versions were not changed.

## Commands and actual outcomes

Windows Rust/Cargo 1.94.1:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python -m unittest discover -s scripts/tests -v
```

All passed: 30 Rust tests and 22 Python tooling/fixture boundary tests. The built
diagnostic client reports version 0.2.0. Workflow YAML parsed successfully and
local Markdown links were checked. Hosted GitHub execution has not occurred.

The checked-in native CI workflow was exercised locally:

```text
docker build --file validation/arch/Dockerfile --tag waffle-arch-validation:local .
docker build --file validation/arch/Dockerfile.flatpak --tag waffle-arch-flatpak-validation:local .
docker run --name waffle-ci-equivalent-20261027 --network=none --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=4g --cpus=2 --env CARGO_NET_OFFLINE=true --env WAFFLE_DISPOSABLE_FLATPAK_TESTS=1 waffle-arch-flatpak-validation:local
```

The image default runs `python scripts/validate_arch.py` and then
`python scripts/validate_flatpak_fixture.py`. Image-build prerequisites stay
inside Docker. Runtime uses UID/GID 10001, no external network, host/socket
mounts or published ports. Native formatting/Clippy/build, 33 Rust tests,
22 Python tests, two explicit native inventory/pacman tests, and signed cached
catalog integration passed. See [native evidence](validation/arch-native-0.2.0-2026-10-27.json)
and [cache evidence](validation/flatpak-cache-0.2.0-2026-10-27.json).

The 0.2.0 package was separately built with `python scripts/validate_package.py`
in an ordinary-user, network-isolated Arch container. makepkg's 33 release Rust
tests and 22 Python tests passed, followed by archive ownership/mode/path checks,
dependency-notice hash checks, linkage/version checks, offline unit verification
and actual extracted client/daemon reads including inventory. See
[package evidence](validation/arch-package-0.2.0-2026-10-27.json).

The copied archive checksum was verified. The package, source archive, PKGBUILD,
`.SRCINFO`, manifest and report are retained in ignored
`.local/arch-package/validated-0.2.0-2026-10-27/`. No package was installed or
user service enabled in this run. No Git commit, push or release was created.

## What works end to end

- CLI -> authenticated local socket -> daemon -> pacman installed inventory,
  sorted with 100-item pages. The final native image enumerated 285 packages.
- Explicit system/user Flatpak installed-inventory reads, including empty local
  installations with no catalog remote configured. Non-empty parsing is covered
  by fixtures; no application was installed for this read-only milestone.
- Signed synthetic user-scope catalog -> warmed cache -> server stopped -> real
  Rust adapter and CLI/daemon search/exact metadata. Custom XDG_CACHE_HOME is
  respected. The fixture never contacts a public remote.
- Malformed/old-version requests, invalid paging, hostile data, provider failures,
  duplicate daemon startup, restrictive permissions and signal cleanup.
- The current packaged binaries execute the new inventory path successfully.

## Incomplete work and limits

- Public/Flathub and positive system-scope catalog/cache integration remain
  unverified. A signed user-scope synthetic fixture does not prove those cases
  or general offline behavior. Remote-add may populate cache before the initial
  cached observation; it is not an empty-cache test.
- Inventory pages query live state anew. External changes can move offsets; this
  is not a stable inventory snapshot or transaction lock.
- Pacman's installed origin is unknown/null. Flatpak catalog installed state is
  still unknown until inventory is consulted; rich AppStream details and update
  discovery remain later reads.
- 0.2.0 VM installation, systemd enforcement and the 0.1.x-to-0.2.0 upgrade have
  not run. The existing 0.1.1 QEMU result is retained as version-specific evidence.
- No production signing/repository, installer, desktop, GRUB/Btrfs recovery or
  mutation authorization is established by these checks.
- CI is authored and its Docker commands passed locally; hosted Windows/Linux
  matrix runs will occur only after a user-authorized push.

## Safety observations and corrected attempts

The existing Docker installation launched successfully after the owner asked for
a direct retry. No Docker reinstall or Windows prerequisite installation occurred.
A first isolated-HOME fixture attempt hid Cargo's existing cache; it was stopped
and corrected by preserving CARGO_HOME and requiring offline Cargo. Later
standalone and checked-in-workflow-equivalent attempts passed. Private test keys
and caches remain under ignored container-local `.local` data; only sanitized
reports were copied. No signature-verification bypass was added.

The service remains unprivileged and read-only, with existing credential checks,
timeouts, framing/output limits and process-group limitations. It still needs
transaction-aware ownership/recovery before allowing mutations.

## Exact next steps

1. Review this batch and run the hosted workflow after an authorized push.
2. Validate the installed 0.1.x-to-0.2.0/API 2 upgrade in the disposable VM.
3. Begin plan step 3: typed transaction preparation, review, stale-plan rejection,
   status/reconnect and cancellation semantics, tested with mocks first.
4. Follow with a per-user Flatpak writable test slice before privileged pacman.

## Decisions

Independently selected: API 2 with an explicit restart boundary, a distinct
installed value type, honest null origins, bounded live paging, scoped Flatpak
configuration/local inventory, a signed user-scope loopback fixture, immutable
CI action pin and read-only workflow permissions. No new product decision is
required to review this batch. Writable system operations, image installation
and public releases remain separate later stages.
