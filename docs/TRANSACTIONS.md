# Transaction contract and execution boundaries

The `waffle-transactions` library implements the 27 October 2026 design.
Portable tests use simulated backends. An opt-in Linux test uses libflatpak.
The packaged daemon has no dependency on this library. API 2 remains read-only.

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
| `status(id)` | Return the durable plan, review revision, event number and phase after reconnecting. |
| `progress(id)` | Return the latest native sample while executing the approved revision. Return no sample before execution, after completion or on restart. |
| `approve(review)` | Compare the complete reviewed plan, retry key, ID, revision and repair link against the stored record before recording consent. This grants no OS authority. |
| `execute(id, revision)` | Require approval, persist validation, then start a coordinator-owned worker. Repeated execution returns that transaction's status. |
| `inspect(id)` | Compare each approved ref against the installation and return a read-only report. The transaction remains blocked. |
| `prepare_repair(key, id)` | Request a new review for the missing application in a blocked install. Only the backend can supply the plan. |
| `reconcile(id)` | Ask the backend to compare the entire installation with the durable plan. Only a conclusive read can end quarantine. |
| `cancel(id, revision)` | Cancel while awaiting review, approved or validating. Once execution may have started, refuse cancellation. |

The [client review](../crates/waffle-transactions/src/review.rs) shows
added and removed permissions per ref. The full plan retains unchanged
permissions. The download subtotal covers known sizes only and lists each
ref with an unknown size separately. Arithmetic overflow invalidates a plan.
The client returns the exact record identity and full plan for comparison.
The coordinator runs its own saved plan and rejects substitutions even on
approval retries. A summary, an approval flag or a bare revision is insufficient.

IDs derive from persisted history. Retry keys are bounded identifiers, never
storage paths. A review revision invalidates previous consent; event numbers
also advance for intermediate phases. A client reconnects by ID or retries
prepare with the same key. The released API has no transaction operations.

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
    OutcomeUnknown --> Reconciled: verified complete before or after state
```

## Execution and concurrency

One coordinator admits one prepare or execute worker at a time. Status, approval
and safe cancellation remain available. This gate is local; native backend locks
are still mandatory for external tools, other users and other daemon processes.

The worker resolves the whole plan again before execution. Any difference,
including dependencies, origin, state token, commits, sizes or permissions,
requires another review revision. Invalid replacement plans are refused.
Each read-only preparation or validation step has a 30-second deadline.
Repair first inspects the incomplete parent, then resolves a new plan.
Each read gets its own deadline, so a slow inventory check cannot exhaust
the resolver's budget. If either check times out, no deployment begins
and the original stays blocked. These deadlines never kill a mutation or
imply that a previous transaction recovered.

At the actual commit boundary the adapter must independently validate the
request, acquire backend coordination, resolve and compare the complete approved
plan before making changes. If it changed, return the new plan without modifying
anything. A prior read followed by an unconstrained CLI auto-accept command cannot
satisfy this obligation. Stage 4 must prove this property with the chosen Flatpak
transaction mechanism and concurrent external changes.

Dropping a requesting client cannot abort the worker. Repeated execute calls
cannot launch a second worker for that ID. Backend panic during execution becomes
unknown; raw backend diagnostics are replaced with bounded safe summaries.

## Live progress and reconnects

The coordinator gives the executing backend a reporter bound to the ID, review
revision and exact approved refs. Each sample identifies a ref and cumulative
bytes for that operation. The reporter tracks execution order separately from
sorted review order. A runtime can run before the alphabetically first app.
The reporter rejects unapproved refs, decreasing or overflowing counters and
a return to a completed ref. It ignores duplicates.

A status poll can include the latest sample, its sequence, action, one-based
operation number, operation count and cumulative bytes across operations.
A client can miss intermediate samples. Native byte counters can include
metadata and differ from HTTP payload sizes. They do not imply a percentage.
Only the execution result and verified deployment can establish success.
Progress never goes into the journal.

The [experimental client and server](../crates/waffle-transactions/tests/flatpak_vm/transport.rs)
exchange one bounded, newline-delimited JSON request and reply per Unix
connection. The private version 2 request limit is 66 KiB, including room for
a full 64 KiB plan. Replies are limited to 128 KiB. The public daemon keeps
its original 16 KiB request limit. Both
peers check kernel credentials. A 0700 directory contains the 0600 socket.
The server limits active connections to four and applies a 70-second exchange
deadline. Closing the connection leaves the coordinator-owned worker running.
A reconnect uses a new request sequence and the original transaction ID.
The [test protocol](../crates/waffle-transactions/tests/flatpak_vm/protocol.rs)
has its own version and never shares the product socket.

## Journal and restart

Linux `FileJournal` requires an existing 0700 directory owned by the ordinary
user. Supply its canonical absolute path with trusted ancestors. The journal
opens only `transactions.jsonl` relative to the verified directory descriptor,
refuses links and non-regular files, and holds an exclusive OS file lock.
The file must be 0600. Waffle checks directory and file identity, owner, modes,
link count and length at read and write boundaries. It also checks for unexpected
file change timestamps between writes. A failed check blocks further use of
that handle. These checks can detect accidental changes while the journal is
open. They cannot detect every edit made by another process or a replacement
while Waffle is stopped.

Waffle syncs the file and its directory at open, including when it reopens
existing history. It syncs each append before reporting success. In particular,
`Executing` must persist before the backend is called. A failed or uncertain
write blocks the coordinator from returning potentially stale status.

Replay checks complete newline-terminated records and legal transitions.
Nullable commit and size fields must be present. Unknown state fields,
skipped IDs, overlapping workers and new work during quarantine stop replay.
A restart can invalidate approval but cannot replace an unexecuted plan.
Torn, oversized or inconsistent records stay available for inspection.
Limits are 16 MiB of journal data, 128 KiB per record and 256 IDs.
Capacity exhaustion refuses work. Retention and compaction are not implemented.

After restart, pending reviews, approvals and validation require another review
revision. `Executing` becomes `OutcomeUnknown`. Verified terminal outcomes stay
terminal and cannot execute again. An unknown outcome blocks ordinary prepare and
execution requests, including retries with a new key. Only a backend implementing read-only
verification can release this quarantine. It must verify either the entire
previous state (`Unchanged`) or the entire approved result (`Applied`). A reconciled record
is terminal. The original transaction cannot execute again. A new request
needs its own review. A partial result, unsupported backend, timeout or
failed journal write leaves further execution blocked. The evidence describes
what is installed at verification time. It does not identify the writer.

This is local state, not a tamper-proof audit trail against its owner or root.
Durability depends on the filesystem/hardware honoring sync operations. Tests
cover runtime shutdown and injected write failures, not physical power loss or
package database recovery.

## Repairing an incomplete install

One narrow exception lets a user finish installing a missing app. The original
record stays blocked. The client sends its ID and a new retry key. The service
checks all of the following before offering a separate review.

1. The interrupted plan installed one app and one or more runtimes. Every
   approved runtime is present with its exact commit and permissions. The app
   is still absent. Updates, removals and nested repairs are ineligible.
2. The backend checks the original inventory and repository trust under the
   same coordination it uses to resolve the new plan. Backends without this
   capability refuse the request. The fixture checks exactly one runtime.
3. The new plan contains just the original app with the same origin, commit,
   action and permissions. The installation state token must change. The
   download size may differ if earlier transfers filled the cache.
4. The service stores a new ID and a `repair_of` link. It requires explicit
   approval. A restart invalidates pending consent. A second request with the
   same key returns the same record. A competing repair cannot run.

Approval starts no work by itself. Execution repeats the checks and the backend
compares the exact approved plan at the commit boundary. Any drift ends this
repair with a refusal. The user can review a fresh request. Cancellation before
execution also permits another review. If a repair has an uncertain outcome,
reconcile that repair first. Only a verified unchanged result permits a new
attempt. A successful repair still leaves the original blocked until a separate
read verifies the entire deployment, including the previously installed
runtimes. Ordinary work can then resume. There is no automatic retry or removal.

Ordinary journal records retain their existing encoding. Replay rejects
missing, changed, self-referential or ineligible parent links and incompatible
repair plans. Older readers that reject unknown fields cannot read a journal
after the first repair. Preserve it for a compatible reader.

## Signed per-user Flatpak guest

The [guest test](../validation/arch/README.md#per-user-flatpak-transaction-guest)
connects the Rust coordinator and disk journal to a test-only adapter.
The fixture prepares a signed repository in a separate step. A loopback
server binds only inside the isolated guest. It serves the repository,
records payload counts, and can deliberately withhold a payload after review.
The worker never accepts a caller-supplied URL or repository path.
The adapter accepts one existing remote, one exact app ref and one runtime.
It rejects system installations, remote changes, authenticators, unsupported
metadata, additional refs and unknown permissions. The guest generates an
ephemeral test key. Its private key never belongs in a report or release.

The adapter uses the libflatpak [transaction API](https://api.pygobject.gnome.org/Flatpak-1.0/class-Transaction.html).
During planning it records the operations at `ready` and declines execution.
For an approved transaction it compares the resolved operations in that
same callback before allowing libflatpak to proceed. It checks the installation
again afterwards. A changed plan needs another review. The journal stores
references, commits, sizes and canonical permission declarations. Its basis
binds the previous inventory, the repository configuration and the signing
keyring. It excludes raw key material and local file paths.

A nonblocking file lock serializes this adapter and the fixture publisher.
External Flatpak writers can ignore that lock. The test uses a separate CLI
invocation in the private account to change the installed runtime between
approval and execution. Revalidation detects this specific change. A writer
racing the final check and deployment could still interfere. Resolution may
populate internal Flatpak caches. The test checks deployed refs and trust
configuration. Cache contents can differ between reads.

For app installs, repairs and single-app updates the adapter uses libflatpak's
[download-only and local-only options](https://api.pygobject.gnome.org/Flatpak-1.0/class-Transaction.html).
It first downloads without deploying. It then opens a fresh installation,
rechecks trust, overrides and installed refs and resolves the exact approved
commits from the cache with further pulls disabled. For each approved ref,
the operation, prior commit, origin and permissions must still match.
The only accepted difference is a download size falling to zero after
caching. A second check runs at the final ready signal. A late external
edit can still race that check. The reader reports transfer counters once
per ref across both phases. Removal requires no download.

The test changes the app's Wayland override via an independent Flatpak CLI
halfway through serving an update object. The worker must stop before
deployment, retain the block on other requests and refuse reconciliation.
After the fixture archives its own override, a fresh inventory must show
the original app and runtime. Reconciliation records an unchanged result.
Cache contents may have changed.

The test updates the signed repository between review and execution. The
replacement requests network access, read-only Downloads access and the
ability to talk to the session notification service. It drops IPC sharing
and retains Wayland access. The fixture verifies all three additions and
the removal. Omitting a dependency, the bus permission or a repair link
prevents approval. The old revision fails, the new revision requires approval
and a missing payload produces an uncertain outcome. The
coordinator verifies that the installation still matches its original state
before admitting a new request. The removal test deliberately fails its last
journal write. On restart, verification checks the app is absent and that the
runtime and trust settings are unchanged. Neither case retries automatically.

The last scenario starts with the retained runtime. A separate Flatpak CLI
removes it after approval. The replacement plan adds the dependency and the
client must approve again. The repository serves the runtime and withholds
the app's large object. Independent inspection must show that neither ref
was deployed. The coordinator requires explicit reconciliation and a new
approval before another attempt.

A separate fault interrupts the test worker after libflatpak reports a
completed runtime operation during cache-only deployment. The parent
gets no final receipt. Independent inspection must find exactly the
runtime, leaving the original transaction blocked through restart. The
same request key returns the uncertain record. A new ordinary request fails.

The client can inspect this blocked record before and after restart. An
observation names one approved ref and marks it `applied` if the installed
commit and permissions match the reviewed result, or `unchanged` if they
match the old state. A removal matches its reviewed result when the ref is
absent. In this example the client receives `unchanged` for the absent app
and `applied` for the runtime. It can present those results without offering
a retry.

Inspection returns no report on a changed trust configuration, an unrelated
inventory change or an unexpected ref, commit or permission. The coordinator
also rejects incomplete, duplicate and out-of-order observations. It never
stores the snapshot as proof of recovery. Reconciliation performs a fresh
read and can end quarantine only if every ref matches the same endpoint.

The guest exercises [Flatpak overrides](https://docs.flatpak.org/en/latest/flatpak-command-reference.html#flatpak-override)
at two levels. A per-app override removes Wayland access and a separate
global override removes IPC sharing. Neither changes the installed commit.
While either is active the worker refuses execution, inspection and
reconciliation. The fixture saves each override outside the installation,
checks that it is no longer active and verifies the old inventory. Changing
the configured remote title blocks inspection, reconciliation and repair even
with signatures still enabled. The fixture checks the configuration and keyring
before restoring its original title settings. Only the disposable test performs
that restoration. It then verifies fresh consent after restart, deploys the
cached app, checks the runtime stayed unchanged and reconciles the original install.
A further restart must preserve both decisions and allow a new review.

## Validation and next gate

Portable tests cover exact/missing consent, duplicate requests, changed
dependencies/origins/commits/permissions, invalid scope, commit-boundary changes,
backend refusal/panic/uncertainty, failed planning, cancellation, concurrency,
reconnects, capacity and journal failure before/after execution. Linux adds real
file locks, modes/links, torn records and recovery from runtime shutdown with an
executing record persisted on disk.

Before connecting writable operations to authenticated daemon and client
APIs, cover non-fixture metadata and permission overrides, coordinate with
external writers at commit time and handle other partial deployments safely. See [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md).
