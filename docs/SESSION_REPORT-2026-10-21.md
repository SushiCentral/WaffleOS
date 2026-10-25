# License, Docker recovery and native Arch validation — 21 October 2026

## What changed

Applied Apache 2.0 to original Waffle source/documentation under the owner's
delegated choice. Added canonical LICENSE, NOTICE, inherited Cargo license
metadata, SPDX source headers and ADR-0004. Upstream components retain their
own licenses; this does not license a whole Linux distribution as Apache 2.0.

Main new files: LICENSE, NOTICE, ADR-0004, `scripts/validate_arch.py` and its safety
tests, `.dockerignore`, `validation/arch/Dockerfile` and its guide, recorded pacman
fixtures, this report and the native evidence JSON. Workspace manifests/source
headers and the current README/architecture/security/testing/roadmap docs changed.

Added a native validation runner, five portable failure-safety tests and an Arch
container recipe with an immutable base image digest. Recorded real pacman 7.1.0
search/metadata fields for core/bash 5.3.20-1 and added a regression test. Corrected
the native process-test fixture to use metadata semantics for nonzero exits,
since an empty pacman search has its own allowed exit-1 behavior.

The first container attempt failed before checks because its working directory
was root-owned. The recipe now explicitly gives the ordinary test user ownership;
the final suite runs without root, added capabilities or host workspace mounts.

## Host maintenance explicitly authorized

Docker Desktop 4.67.0 failed startup with stale internal Windows socket endpoints.
Two small socket-only directories were preserved under new names during a
reversible recovery attempt. The owner then explicitly authorized complete Docker
uninstallation/reinstallation.

Before uninstalling, the stopped Docker VM disk was copied and SHA-256 verified;
settings and client configuration were backed up under ignored `.local/` storage.
The official replacement installer had a valid Docker Inc Authenticode signature.
The old uninstaller and new installer both returned 0. Residual configuration was
preserved aside rather than reused. Docker Desktop 4.96.0 is now installed in
per-user WSL2 mode; Linux engine 29.9.1 responded successfully. No old VM disk or
credentials were automatically restored into the clean installation.

Backup and installer files stay under `.local/`, excluded from Git and Docker's
build context. No Docker images were pushed, Waffle changes committed, remotes
changed, releases created or boot/partition settings modified.

## Verification actually performed

- Windows: final formatting/Clippy and all 21 workspace tests passed, including
  the recorded-fixture regression. All seven Cargo packages report Apache-2.0.
- Native Arch: Rust/Cargo 1.99.1, pacman 7.1.0, libalpm 16.0.1, ordinary user
  10001, Docker Linux containers on the WSL2 kernel.
- Native runner: five Python safety tests, formatting, all-target Clippy with
  warnings denied, locked build and **23 Rust unit/protocol tests passed**.
- The opt-in real pacman search/exact-metadata integration test passed separately.
- The real diagnostic CLI reached the authenticated daemon and native pacman.
  Health, system-info, search and metadata succeeded. Checks passed for 0600
  socket/0700 directories, spoofed fields, unsupported API/operations, malformed
  and oversized messages, duplicate startup, SIGTERM/SIGINT cleanup and restart,
  preservation of a colliding regular file and unsafe-runtime refusal.

Machine-readable [native evidence](validation/arch-2026-10-21.json) is retained in
the repository; complete local logs and the Docker reinstall record are under
`.local/`. Failed attempts were not counted as successful checks. The successful
container is retained, stopped, for inspection; Docker Desktop remains available.

## What is still incomplete

Live Flatpak integration was not run because no existing remote was selected;
none was added silently. A full Arch VM, systemd user unit, cross-user OS denial,
external package activity, stronger cancellation supervision, Arch packaging,
license inventory for binary distribution, privileged authorization and mutations
remain future work. No GUI, production ISO or tested recovery claim is added.

The security boundary remains a read-only, same-user service: malicious processes
already running as that user share its trust domain, and immediate-child cleanup
does not establish process-tree supervision. See [SECURITY](SECURITY.md) for the
remaining races, authorization boundaries and validation gaps.

## Exact next steps

Use the runner again in an ordinary-user Arch VM:

```sh
python scripts/validate_arch.py
```

If an appropriate existing system Flatpak remote is available:

```sh
python scripts/validate_arch.py --flatpak-remote your-existing-remote
```

Then build/test staged Arch packaging and a per-user systemd unit, including
dependency license notices and removal instructions. Privileged mutations follow
only after OS authorization, consent and system-wide transaction tests.

No license decision remains outstanding. Docker service start, container setup
and reinstall were explicitly authorized; the Apache choice, non-root validation
design and fixture capture were made independently within that scope.
