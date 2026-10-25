# ADR-0004: Apache 2.0 for original Waffle code

Status: Accepted and applied on 21 October 2026, under the owner's explicit
instruction to choose a viable license independently.

## Decision

License original Waffle Foundation source and documentation under Apache-2.0.
The canonical license text is in LICENSE, attribution is in NOTICE, each Cargo
package inherits the workspace SPDX license identifier, and Rust source carries
an SPDX header. Future original scripts use the same identifier.

## Rationale

A permissive license supports community reuse, external integrations and future
commercial participation without requiring downstream modifications to use the
same license. Apache 2.0 also includes an explicit contributor patent grant and
conditions governing termination of that grant. This fits a reusable Rust
foundation and leaves room for future UI and service integrations.

This choice permits closed-source downstream forks. It does not enforce that all
future modifications remain public. That is a deliberate tradeoff in favor of
broad adoption rather than a claim that every permissive license protects the
same interests as copyleft.

## Scope and consequences

This applies to original project code/documentation, not to third-party code,
dependencies, Linux, KDE, pacman or a future OS image as a whole. Their notices
and obligations remain separate. Future linking and redistribution choices must
be assessed using the actual licenses involved; in particular Apache 2.0 is not
compatible with GPLv2-only combined works. Invoking an external executable and
incorporating its code are different architectural choices; this ADR does not
claim blanket compatibility for future integrations.

Before distributing binaries or images, inventory actual included components,
retain their required licenses/notices and review any changed licensing boundary.
No repository URL, corporate identity, trademark ownership or CLA is invented.
Contributions to original Waffle code are intended under this same license unless
explicitly agreed otherwise; no copyright assignment is required by this project.

References: [official license](https://www.apache.org/licenses/LICENSE-2.0.html),
[Apache GPL compatibility statement](https://www.apache.org/licenses/GPL-compatibility).
