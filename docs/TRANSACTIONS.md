# Transaction contract and execution boundaries

The `waffle-transactions` library implements the 27 October 2026 design and uses
simulated backends in tests. The daemon does not depend on this library. API 2
remains read-only.

The separate [Arch upgrade VM experiment](../validation/arch/README.md#authorized-upgrade-guest)
uses a guest-only helper and journal for one synthetic pacman upgrade. It does
not implement the Flatpak contract below or grant the daemon write access.

## Why this comes before writable operations

An installation can change dependencies, permissions and downloads beyond the
selected application. Its actual resolution can also change between review and
execution. We need precise consent and honest interruption handling first.

The initial target is the daemon owner's per-user Flatpak installation. System
scope and pacman intents fail before backend resolution. They require later
authorization and machine-wide coordination work.

## Review values

An `Intent` contains install/update/remove, source, scope, exact
application/architecture/branch and an existing remote name. It cannot contain a
command, arbitrary filesystem path, repository setup instruction or caller UID.

A `Plan` includes the original intent, a bounded backend state token and the
complete application/runtime change set. Each change includes its full ref,
action, origin, exact old/new commits, known or unknown download size and full
before/after sandbox permission declarations. The state token must cover relevant
installation and remote configuration, including trust settings; a remote name
alone does not establish unchanged configuration.

Commits are full lowercase 256-bit hex identifiers. Install/update/remove have
different required old/new commit shapes. Duplicate refs and permissions,
missing primary operations, invalid identities, control characters, oversized
plans and intent mismatches fail closed. Changes and permissions sort canonically
before comparison. Limits are 128 changes, 64 permission declarations per
before/after set and 64 KiB of serialized plan data.

This contract cannot prove a backend supplied a complete resolution. A native
adapter must demonstrate that property before registration.

## Internal operations

| Operation | Behavior and reason |
| --- | --- |
| `prepare(key, intent)` | Resolve without changes, persist an ID and return an unapproved plan. A repeated key/intent returns its existing record; another intent with that key conflicts. |
| `status(id)` | Return the durable plan, review revision, event number and phase after reconnecting. No percentage is invented. |
| `approve(id, revision)` | Record product consent to exactly the displayed revision. It grants no OS authority. |
| `execute(id, revision)` | Require approval, persist validation, then start a coordinator-owned worker. Repeated execution returns that transaction's status. |
| `cancel(id, revision)` | Cancel while awaiting review, approved or validating. Once execution may have started, refuse cancellation. |

IDs derive from persisted history. Retry keys are bounded identifiers, never
storage paths. A review revision invalidates previous consent; event numbers
also advance for intermediate phases. A client reconnects by ID or retries
prepare with the same key. These library methods are not wire operations.

```mermaid
stateDiagram-v2
    [*] --> AwaitingReview: prepare
    AwaitingReview --> Approved: approve current revision
    Approved --> Validating: execute
    Validating --> AwaitingReview: changed plan / new revision
    Validating --> Executing: same plan / journal persisted
    Validating --> Refused: resolution failed
    AwaitingReview --> Cancelled: cancel
    Approved --> Cancelled: cancel
    Validating --> Cancelled: cancel before execution
    Executing --> AwaitingReview: atomic backend refusal / new review
    Executing --> Succeeded: resulting state verified
    Executing --> Refused: backend guarantees no changes
    Executing --> OutcomeUnknown: interruption / possible partial change
```

## Execution and concurrency

One coordinator admits one prepare or execute worker at a time. Status, approval
and safe cancellation remain available. This gate is local; native backend locks
are still mandatory for external tools, other users and other daemon processes.

The worker resolves the whole plan again before execution. Any difference,
including dependencies, origin, state token, commits, sizes or permissions,
requires another review revision. Invalid replacement plans are refused.
Read-only preparation/revalidation has a 30-second deadline. Mutating execution
is never automatically killed by that timer or treated as recovered.

At the actual commit boundary the adapter must independently validate the
request, acquire backend coordination, resolve and compare the complete approved
plan before making changes. If it changed, return the new plan without modifying
anything. A prior read followed by an unconstrained CLI auto-accept command cannot
satisfy this obligation. Stage 4 must prove this property with the chosen Flatpak
transaction mechanism and concurrent external changes.

Dropping a requesting client cannot abort the worker. Repeated execute calls
cannot launch a second worker for that ID. Backend panic during execution becomes
unknown; raw backend diagnostics are replaced with bounded safe summaries.

## Journal and restart

Linux `FileJournal` requires an existing 0700 directory owned by the ordinary
user. Its ancestors must be trusted by the caller. It opens only
`transactions.jsonl`, rejects links, unsafe ownership/modes and non-regular files,
and holds an exclusive OS file lock. Records are 0600. New directory entries and
appended transitions are synced before success. In particular, `Executing` must
persist before the backend is called. A failed/uncertain write poisons the
coordinator: it cannot continue with potentially stale in-memory status.

Replay checks complete newline-terminated records and legal transitions. Torn,
oversized or inconsistent records are refused; no automatic repair discards
evidence. Limits are 16 MiB of journal data, 128 KiB per record and 256 IDs.
Capacity exhaustion refuses work. Retention and compaction are not implemented.

After restart, pending reviews, approvals and validation require another review
revision. `Executing` becomes `OutcomeUnknown`. Verified terminal outcomes stay
terminal and cannot execute again. An unknown outcome blocks new prepare and
execution work, including a new key. There is no reset or approval flag to clear
this quarantine. Verified reconciliation is required before production mutations;
deleting the journal is not reconciliation.

This is local state, not a tamper-proof audit trail against its owner or root.
Durability depends on the filesystem/hardware honoring sync operations. Tests
cover runtime shutdown and injected write failures, not physical power loss or
package database recovery.

## Validation and next gate

Portable tests cover exact/missing consent, duplicate requests, changed
dependencies/origins/commits/permissions, invalid scope, commit-boundary changes,
backend refusal/panic/uncertainty, failed planning, cancellation, concurrency,
reconnects, capacity and journal failure before/after execution. Linux adds real
file locks, modes/links, torn records and recovery from runtime shutdown with an
executing record persisted on disk.

Next: a native per-user Flatpak adapter in a disposable VM, including complete
dependency/permission resolution, atomic plan comparison, backend ownership and
verified reconciliation. Only then connect writable operations to an
authenticated daemon/client protocol. See [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md).
