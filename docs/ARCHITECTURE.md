# Current architecture

```text
waffle-client diagnostic CLI / future Qt clients
    -> waffle-client typed API
    -> Linux per-user Unix socket (API v2)
    -> waffled: kernel credentials, validation, typed read dispatch
    -> waffle-package-engine: one bounded read slot, providers
    -> pacman, Flatpak or the read-only libalpm preview helper
```

This is an unprivileged development service. The future root system service and
its OS authorization policy are not implemented. All privileged operations fail
by being unrepresentable in the operation enum; unknown operations are rejected.

## Crate boundaries

| Crate | Actual responsibility |
| --- | --- |
| waffle-core | Stable error codes, build version, Linux private-runtime checks |
| waffle-config | Strict TOML loading and validation |
| waffle-logging | Explicit-level structured JSON stderr logging |
| waffle-system-api | Wire types, package value types, validation, bounded framing |
| waffle-package-engine | Provider boundary, read coordination, native adapters, injectable runners |
| waffle-client | Authenticated client, diagnostic CLI and a separate opt-in VM test CLI |
| waffled | Dispatcher, bounded Linux listener, signal shutdown |
| waffle-transactions | Internal typed plans, consent/state coordinator and durable Linux journal, verified reconciliation and an isolated Flatpak test adapter |

Package values live in the API crate so clients do not depend on process/provider
implementation. The transaction contract is a separate tested library with no
daemon registration. The [transaction fixture](TRANSACTIONS.md#signed-per-user-flatpak-guest)
links a test-only Rust adapter into the integration test executable. It talks
to libflatpak through a fixed Python worker. The package-engine and transaction
crates each have opt-in native tests. Production binaries contain no worker
entry point or registration.

## Discovery and lifecycle

The socket is `$XDG_RUNTIME_DIR/waffle/waffled.sock`. The login session must supply
an absolute, canonical XDG runtime directory owned by the current non-root UID
with permissions exactly 0700. The service creates only its 0700 child, refuses
symlinks, binds a 0600 socket, and never replaces an existing path. It refuses
root and set-ID execution. Both ends verify kernel peer credentials; the service
accepts only its owner UID. No TCP or Windows fallback is provided.

SIGINT/SIGTERM stop acceptance and cancel/drain connection tasks. A cancelled backend
request kills its process group while the supervisor owns the leader. Tokio also
kills the direct child on drop. The packaged service also owns one delegated
cgroup per read, so a detached descendant cannot retain the command's
resources just by creating a new session. Normal exit removes only the same socket
inode/device that the service created. A crash can leave a stale socket; cleanup
is deliberately manual after verifying the process has stopped. The private
directory remains. See DEVELOPMENT for recovery instructions.

## Experimental transaction socket

Only the opt-in [Flatpak VM test](TRANSACTIONS.md#live-progress-and-reconnects)
starts the transaction socket. Its client can approve a specific revision,
disconnect, observe live progress after reconnecting and request a read-only
check of an uncertain outcome. The test service owns the worker and the
journal. There is no product command to start this service.

## Wire protocol v2

UTF-8 JSON, one newline-terminated request and response per connection. Request
limit: 16 KiB including newline. Response limit: 1 MiB including newline. No
streaming, multiplexing, progress events, subscriptions, or unsolicited messages.
Binary version `0.2.0` is separate from protocol version `2`. Version 1 is
rejected before dispatch. Update both client/daemon and explicitly restart an
old user service when crossing this boundary; packages do not restart it for you.

```json
{"version":2,"id":42,"operation":{"type":"search","query":{"query":"bash","source":"system"}}}
```

Operations are `health`, `system_info`, `installed`, `updates`,
`upgrade_preview`, `search` and `metadata`. Metadata
requires `source` and `id`. Search source may be `system`, `flatpak`, or null.
Unknown envelope/operation fields are rejected. Version is checked before
operation decoding; unsupported operations return `unsupported_operation`.
Malformed/invalid/unauthenticated frames have a null response ID. A successfully
decoded request gets the original ID even if its backend fails.

The client validates the response against the specific request. A successful
reply must match the version, correlation ID and operation. Exact metadata,
provider selection, paging offsets, continuation and list bounds are checked
before data reaches a caller. Both sides use the same identity, field length
and resolver checks. Only errors possible before dispatch may lack an ID.
Unexpected fields, invalid display text and mismatched replies become a
generic transport error without reflecting the rejected payload.

```json
{"version":2,"id":42,"outcome":{"status":"ok","data":{"type":"health","version":"0.2.0","mutations_enabled":false}}}
```

```json
{"version":2,"id":null,"outcome":{"status":"error","error":{"code":"malformed_request","message":"The request must be a valid versioned JSON message."}}}
```

Stable error codes are `invalid_input`, `malformed_request`,
`unsupported_version`, `unsupported_operation`, `unauthorized`,
`backend_unavailable`, `backend_failure`, `resolution_failed`, `timeout`,
`not_found`, `busy` and `io`.
Clients should use codes, never parse summaries. A whole-connection deadline or
connection-limit exhaustion can close the socket without a response; the client
returns a bounded transport/timeout error. Protocol changes require a new version
when existing clients cannot safely decode them.

## Package reads

All package operations share one read slot. A concurrent request gets `busy`
immediately. Health and system information stay available. The internal
transaction coordinator has its own local gate. Neither mechanism locks the
system package database.

The process runner limits stdout to 4 MiB for pacman and Flatpak and 1 MiB
for the preview helper. Each backend may emit up to 64 KiB on stderr.
Control characters in fields, invalid IDs, excessive lengths, malformed rows,
non-UTF-8 output, timeouts and unexpected exits yield structured errors.
The API never returns raw backend diagnostics.

### Catalog search and metadata

Pacman searches are literal text escaped for POSIX extended regex and passed
after `--`. Metadata IDs include repository/name. Sync databases are read without
refresh. Native adapters are enabled only when `/etc/os-release` identifies Arch.
Search reports installed markers; metadata installation state is null. A pacman
metadata exit failure is conservatively `backend_failure`, since exit 1 alone
does not prove a missing package.

Flatpak local inventory needs no remote. Catalog reads are disabled by default.
A validated configured name selects one existing remote in `flatpak_scope`
(`system` by default, or the daemon owner's `user` installation).
`remote-ls --cached --app` supplies explicit full columns;
search is filtered locally, metadata matches an exact application/arch/branch.
Installation state is null. This is basic catalog metadata, not AppStream-rich
details. Cached mode can be stale and may still access a remote; no promise of
offline operation is made. Named alternate system installations are deferred.
Every catalog candidate includes its explicit installation `scope`. Metadata
selects the sole configured provider/remote/scope, not an arbitrary client path.

Search returns at most 100 results in source, scope and ID order, with a
`truncated` flag. A mixed-source search reports failures per source, even if
every source fails; a selected-source search returns its failure directly.

### Installed inventory

```json
{"version":2,"id":43,"operation":{"type":"installed","query":{"source":"system","offset":0,"limit":100}}}
```

The `query` object is required. An empty object selects both sources with
offset 0 and limit 100. The allowed limit is 1 through 100, inclusive.
`pacman -Q --color never` supplies local name/version pairs. Its installed
IDs are package names (for example `bash`), not repository/name catalog IDs.
Origin is null: the local database cannot reliably establish a repository.
Installed versions can differ from versions in a current sync catalog.

`flatpak --system|--user list --app --columns=...` lists all local applications
in that scope, including ones whose recorded origin differs from the configured
catalog remote. No remote/cache refresh is required. Runtimes are excluded.
Flatpak IDs retain application/architecture/branch, and origin/version may be null
if the local tool does not supply them.

The `installed` response includes `packages`, `failures`, the requested `offset`,
`next_offset` and `total` in `outcome.data.results`. Items sort by source, scope and
ID before paging. Counts cover successful providers only. Failures remain
explicit on every combined page.
A selected-source failure fails the request. An offset past the end returns an
empty page with no next offset. Each page re-queries live state; offsets do not
promise snapshot consistency while another program changes installed packages.
All responses retain the 1 MiB framing cap and subprocess output/time limits.

### Flatpak application updates

```json
{"version":2,"id":46,"operation":{"type":"flatpak_updates"}}
```

The CLI command `updates flatpak` sends this fieldless operation. The daemon
selects its configured installation and remote. Without a configured remote
the request returns `backend_unavailable`. The native adapter runs
`remote-ls --cached --updates --app --all` with fixed scope and columns.
If Flatpak reports candidates, a local app list supplies the active commits.
Both reads share the existing read gate, process supervision and request
deadline. This is a live observation and a concurrent change can invalidate it.
Warnings, duplicate IDs, missing installations, inconsistent origins and
indistinguishable commit prefixes fail the read.

The response carries the installation scope, remote, sorted package list
and truncation flag. Each item includes ID/architecture/branch and separate
`installed_commit_prefix` and `available_commit_prefix` values. Prefixes
identify display candidates only. A later deployment needs its own resolution
and full commit verification. Each list covers at most 750 refs. The [Flatpak command reference](https://docs.flatpak.org/en/latest/flatpak-command-reference.html)
describes cached mode. It can return stale results and does not guarantee
offline operation with a missing cache.

The companion command `update-info flatpak ID` compares the full identities
for one app, even if its commits match. For example, a client can send

```json
{"version":2,"id":47,"operation":{"type":"flatpak_update_info","id":"org.example.App/x86_64/stable"}}
```

The only argument is the exact application, architecture and branch. The
daemon first reads the deployed ref, origin and commit with `flatpak info`.
It verifies the returned app ref and the configured remote before running
`remote-info --cached` for that same ref and installation. The
`flatpak_update_info` payload contains `info` with `id`, `scope`, `remote`,
`installed_commit` and `available_commit`. Both commits must have 64
lowercase hexadecimal digits. The two reads share one gate. Missing refs,
unexpected rows and warnings fail the comparison. Equal commits mean the
observations match. Different commits alone establish neither upgrade
ordering nor consent to install anything. A caller should recheck the list
if the observed values disagree with its prefixes.

### Flatpak runtime updates

`updates flatpak runtime` selects the runtime list. Use
`update-info flatpak runtime ID` to inspect an exact runtime, including
one for which the current and cached commits match.

```json
{"version":2,"id":48,"operation":{"type":"flatpak_runtime_updates"}}
```

```json
{"version":2,"id":49,"operation":{"type":"flatpak_runtime_update_info","id":"org.example.Platform/x86_64/1"}}
```

The daemon maps each operation to a fixed ref kind. The launcher selects
`--runtime` for both native lists and builds a full `runtime/` ref for
each exact lookup. Application operations keep `--app` and `app/`.
The runtime response tags match the two request tags, with the same
`results` and `info` fields as the application reads. The client rejects
a reply for a different kind even if the names and commits match.
Runtime update lists can include extensions. The dedicated local query
`runtime-apps flatpak ID` instead checks direct runtime declarations in
apps installed in the selected scope.

```json
{"version":2,"id":50,"operation":{"type":"flatpak_runtime_apps","id":"org.example.Platform/x86_64/1"}}
```

The adapter runs one `flatpak list --app --all` with fixed scope and
`ref:full,runtime:full` columns. The requested ID stays in the engine.
No remote is needed. The result contains `id`, `scope`, a sorted `apps` list
of up to 750 unique refs, and `truncated`. The engine checks every row for
duplicates and malformed values before filtering by exact runtime name,
architecture and branch. It cannot establish which installation supplies
that runtime, whether extensions are still in use or what another user's
apps require. Never infer that a runtime is removable from this query.
Search, metadata and installed Flatpak inventory still cover apps only.

These reads add distinct requests and responses to API 2. Existing
request and response shapes are unchanged. Older API 2 daemons can return
`unsupported_operation` for the new read. New requests also reject
duplicate operation or query fields before dispatch.

### Arch updates and upgrade preview

```json
{"version":2,"id":44,"operation":{"type":"updates"}}
```

`updates` takes no arguments and uses `pacman -Qu` against the existing
repository databases. It returns the installed and available versions for up
to 750 packages in package-name order, with a `truncated` flag. Entries also
indicate whether pacman marks the update as ignored. The result
reflects the local cache at query time and may be stale. Missing repository
data produces an explicit error. The query neither refreshes databases nor
plans or applies an upgrade.

```json
{"version":2,"id":45,"operation":{"type":"upgrade_preview"}}
```

`upgrade_preview` runs a separate ordinary-user libalpm helper within the
same bounded process runner and read gate. It prepares a full system upgrade
in memory with database locking disabled and never commits or refreshes. It
returns the selected package versions, new dependency packages, removals, and
explicit replacements. It refuses known busy databases, unavailable repository
data, and unresolved package metadata. Plans exceeding 500 combined records
fail instead of returning a partial plan. When a conflict needs a removal
decision or more than one provider could be chosen, it returns
`resolution_failed`. File conflicts and other commit-time checks are outside
this cached-metadata preview. The result is advisory, since the databases can
change during or after the read.

The daemon returns `results.packages` and `results.truncated` for `updates`.
For `upgrade_preview`, it returns `preview.additions`, `preview.removals` and
`preview.replacements`. Removals retain the installed name and version even
though the inventory operation uses a richer, scoped identity.

## Authorized upgrade VM prototype

The disposable QEMU runner compiles a separate helper for one synthetic,
cached full-upgrade transaction. A scoped guest sudo rule authorizes exact
apply and status commands. The helper prepares the transaction under the
package manager's database lock and compares the complete prepared plan,
including package hashes, to the plan supplied for approval before commit.
An in-progress journal survives interruption and requires inspection before
another apply. The guest helper also exposes a read-only transaction status
report that distinguishes an observed lock from a journal requiring recovery.
The opt-in apply progress stream emits versioned phase events. Its observer
can disconnect without controlling the transaction, and the durable journal
remains the source of recovery state.

The runner stages a separate, opt-in `wafflectl` binary. It renders progress
as it arrives and confirms success after the helper emits `committed` and exits
successfully. If the stream ends early, the CLI checks the read-only status
report. The report describes the journal at the time of inspection, so an
older commit cannot confirm the current invocation. The CLI runs directly in
the guest and uses the helper's fixed sudo commands.

The VM runner and recovery boundary are documented in
[Arch validation](../validation/arch/README.md#authorized-upgrade-guest).

The VM's progress record version (1) belongs to the helper's own stream.
It is independent of daemon API 2. The helper and `wafflectl` do not ship
in the development package. They also operate independently of the
`waffle-transactions` library.

## Read-only backend supervision

The packaged systemd user unit requests cgroup v2 delegation. Each command gets
a new direct child of the daemon's own service cgroup. The daemon opens the
child's kill interface before spawning, passes a bounded typed request to its
own executable and retains ownership of cleanup. The single-threaded launcher
checks the caller's unit, the child name and inode, validates the command again,
moves itself and verifies membership before executing the fixed backend.
No shell interprets the request. Preview uses the packaged helper path.

On success, timeout, output failure or cancellation the supervisor stops the
owned subtree and removes the empty child. A failed placement prevents reads
when delegation is required. Direct development runs continue to use Unix
process groups. See [ADR 0009](decisions/ADR-0009-delegated-reads.md).

## Backend cgroup fixture

The optional [backend cgroup fixture](../validation/arch/README.md#backend-cgroup-guest)
runs the Rust supervisor as an ordinary user in a delegated systemd unit. Each
synthetic backend enters its own cgroup v2 child before execution. Cleanup uses
the child cgroup to reach descendants that created a new Unix session or
outlived the backend leader. This is a process-lifetime test inside QEMU.

## Development packaging

A local source bundle generates an x86-64 `waffle-foundation` PKGBUILD with an
actual source checksum. makepkg builds/tests the release binaries, collects
target dependency and Rust standard-library notices, then stages binaries, docs
and an opt-in user unit into its package root. Validation inspects the resulting
archive and runs those packaged binaries directly in a temporary private runtime.
The build/staging workflow never installs a package or enables a host service.
The 0.1.1 disposable VM exercised installation, upgrade, removal, user-manager
lifecycle and cross-user/root refusal for that version. Each new version needs
its own validation. See the [packaging guide](../packaging/README.md) and
[ADR-0005](decisions/ADR-0005-staged-arch-packaging.md).

## Native evidence

The adapters follow the [pacman manual](https://man.archlinux.org/man/pacman.8.en)
and [Flatpak command reference](https://docs.flatpak.org/en/latest/flatpak-command-reference.html).
Native Arch tests covered the pacman and socket paths on 21 October 2026, then
the 0.1.1 package lifecycle on 25 October. The 27 October API 2 run used a signed
user-scope Flatpak catalog with the loopback server stopped. Backend commands
preserve `XDG_CACHE_HOME` so they see the same cache as the user. Separate
30 November tests used Flatpak 1.18.6, a signed system-scope fixture and public
Flathub. See [Testing](TESTING.md) for the versions and limitations of each run.
