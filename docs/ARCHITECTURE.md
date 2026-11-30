# Current architecture

```text
waffle-client diagnostic CLI / future Qt clients
    -> waffle-client typed API
    -> Linux per-user Unix socket (API v1)
    -> waffled: kernel credentials, validation, typed read dispatch
    -> waffle-package-engine: one bounded read slot, providers
    -> fixed /usr/bin/pacman or /usr/bin/flatpak argv invocation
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
| waffle-client | Typed authenticated Linux client plus diagnostic CLI |
| waffled | Dispatcher, bounded Linux listener, signal shutdown |

Package values live in the API crate so clients do not depend on process/provider
implementation. There is no event bus, transaction framework, or empty future
feature crate. Unit tests live with their crates; native integration tests live
under the package-engine crate rather than a disconnected root tests directory.

## Discovery and lifecycle

The socket is `$XDG_RUNTIME_DIR/waffle/waffled.sock`. The login session must supply
an absolute, canonical XDG runtime directory owned by the current non-root UID
with permissions exactly 0700. The service creates only its 0700 child, refuses
symlinks, binds a 0600 socket, and never replaces an existing path. It refuses
root and set-ID execution. Both ends verify kernel peer credentials; the service
accepts only its owner UID. No TCP or Windows fallback is provided.

SIGINT/SIGTERM stop acceptance and cancel/drain connection tasks. Dropped native
process futures use Tokio kill-on-drop. Normal exit removes only the same socket
inode/device that the service created. A crash can leave a stale socket; cleanup
is deliberately manual after verifying the process has stopped. The private
directory remains. See DEVELOPMENT for recovery instructions.

## Wire protocol v1

UTF-8 JSON, one newline-terminated request and response per connection. Request
limit: 16 KiB including newline. Response limit: 1 MiB including newline. No
streaming, multiplexing, progress events, subscriptions, or unsolicited messages.
Binary version `0.1.0` is separate from protocol version `1`.

```json
{"version":1,"id":42,"operation":{"type":"search","query":{"query":"bash","source":"system"}}}
```

Operations are `health`, `system_info`, `installed`, `updates`,
`upgrade_preview`, `search`, and `metadata`. Metadata
requires `source` and `id`. Search source may be `system`, `flatpak`, or null.
Unknown envelope/operation fields are rejected. Version is checked before
operation decoding; unsupported operations return `unsupported_operation`.
Malformed/invalid/unauthenticated frames have a null response ID. A successfully
decoded request gets the original ID even if its backend fails.

```json
{"version":1,"id":42,"outcome":{"status":"ok","data":{"type":"health","version":"0.1.0","mutations_enabled":false}}}
```

```json
{"version":1,"id":null,"outcome":{"status":"error","error":{"code":"malformed_request","message":"The request must be a valid versioned JSON message."}}}
```

Stable error codes are `invalid_input`, `malformed_request`,
`unsupported_version`, `unsupported_operation`, `unauthorized`,
`backend_unavailable`, `backend_failure`, `timeout`, `not_found`, `busy`, and `io`.
Clients should use codes, never parse summaries. A whole-connection deadline or
connection-limit exhaustion can close the socket without a response; the client
returns a bounded transport/timeout error. Protocol changes require a new version
when existing clients cannot safely decode them.

## Package reads

`installed` takes no arguments and queries the local Arch database through
`pacman -Q`. It returns installed names and versions in package-name order,
up to 1,000 entries, with a `truncated` flag. It uses the same read gate as
search and metadata. It works with the existing v1 envelope. Older daemons
return `unsupported_operation` for the new request.

`updates` takes no arguments and uses `pacman -Qu` against the existing
repository databases. It returns the installed and available versions for up
to 750 packages in package-name order, with a `truncated` flag. Entries also
indicate whether pacman marks the update as ignored. The result
reflects the local cache at query time and may be stale. Missing repository
data produces an explicit error. The query neither refreshes databases nor
plans or applies an upgrade.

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

The engine admits one package request at a time; conflicts return `busy` rather
than building an unbounded queue. Health/system-info remain independent. This
read gate is not a system-wide pacman transaction lock. There are no mutations
and no transaction coordination claims.

## Backend cgroup prototype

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
No package installation or service enablement occurs. See packaging/README.md
and ADR-0005. Offline unit verification does not establish manager startup or
runtime enforcement of the unit restrictions.

Pacman searches are literal text escaped for POSIX extended regex and passed
after `--`. Metadata IDs include repository/name. Sync databases are read without
refresh. Native adapters are enabled only when `/etc/os-release` identifies Arch.
Search reports installed markers; metadata installation state is null. A pacman
metadata exit failure is conservatively `backend_failure`, since exit 1 alone
does not prove a missing package.

Flatpak is disabled by default. A validated configured name selects one existing
default **system** remote. `remote-ls --cached --app` supplies explicit full columns;
search is filtered locally, metadata matches an exact application/arch/branch.
Installation state is null. This is basic catalog metadata, not AppStream-rich
details. Cached mode can be stale and may still access a remote; no promise of
offline operation is made. User remotes and alternate installations are deferred.

At most 100 results are returned in deterministic source/ID order, with a
`truncated` flag. A mixed-source search reports failures per source, even if
every source fails; a selected-source search returns its failure directly.
Control characters, invalid IDs, excessive field lengths, malformed tables,
non-UTF-8 output, output over 4 MiB stdout/64 KiB stderr, unsuccessful exits and
timeouts produce structured errors. Raw backend stderr never crosses the API.

Backend contracts were checked against the [pacman manual](https://man.archlinux.org/man/pacman.8.en)
and [Flatpak command reference](https://docs.flatpak.org/en/latest/flatpak-command-reference.html).
Pacman formatting, native process limits, Unix socket behavior and the actual
client/daemon read path passed in the non-root Arch container on 21 October 2026.
Native Flatpak 1.18.6 cached search and exact catalog metadata passed through
the client and daemon against a signed synthetic system remote and the public
Flathub catalog. See [Testing](TESTING.md) for the cache and outage results.
