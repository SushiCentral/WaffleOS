# ADR 0008: review exact plans and persist uncertain outcomes

Status: accepted for the internal transaction contract, 27 October 2026.

## Context

The read-only foundation can inspect installed packages and catalog candidates.
Writable operations need dependency/scope/permission review, explicit consent,
retry handling and a durable account of interruptions before native execution is
exposed. A subprocess exit or disconnection alone cannot establish rollback.

## Decision

Add a separate `waffle-transactions` crate with typed intent/plan/status values,
review revisions, idempotent request keys and coordinator-owned execution. Initially
accept only user-scope Flatpak intents. Resolve and compare complete plans again
before execution, and require native adapters to enforce the same comparison at
their atomic commit boundary. Approval is product consent, never OS authority.

Use a private append-only Linux journal with exclusive ownership and synchronous
durability before execution. Invalidate pending consent on restart. Recover an
executing record as an unknown outcome and block new work pending verified
reconciliation. Refuse torn/corrupt history without silently discarding evidence.

Do not register a production backend, daemon operation or privileged helper in
this stage. Exercise the coordinator with controlled simulated backends and the
real journal. [TRANSACTIONS.md](../TRANSACTIONS.md) specifies limits and behavior.

## Consequences

Client disconnects and repeated requests cannot duplicate the same execution.
State changes require new consent. Unknown results remain visible and cannot
be retried under another key. Storage failures stop work rather than weakening
durability. Journal compaction, native reconciliation, transaction ownership and
authenticated writable IPC remain later work. The native Flatpak adapter must
prove complete resolution and commit-boundary comparison before it can ship.
