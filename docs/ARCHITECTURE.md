# Current architecture

```text
waffle-client diagnostic CLI / future Qt clients
    -> waffle-client typed API
    -> Linux per-user Unix socket (API v2)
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
| waffle-transactions | Internal typed plans, consent/state coordinator and durable Linux journal; simulated backend tests only |

Package values live in the API crate so clients do not depend on process/provider
implementation. The transaction contract is a separate tested library with no
daemon registration or native writable adapter; see [TRANSACTIONS.md](TRANSACTIONS.md).
There is no event bus or empty future feature crate. Unit tests live with their crates; native integration tests live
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

Operations are `health`, `system_info`, `search`, `metadata`, and `installed`. Metadata
requires `source` and `id`. Search source may be `system`, `flatpak`, or null.
Unknown envelope/operation fields are rejected. Version is checked before
operation decoding; unsupported operations return `unsupported_operation`.
Malformed/invalid/unauthenticated frames have a null response ID. A successfully
decoded request gets the original ID even if its backend fails.

```json
{"version":2,"id":42,"outcome":{"status":"ok","data":{"type":"health","version":"0.2.0","mutations_enabled":false}}}
```

```json
{"version":2,"id":null,"outcome":{"status":"error","error":{"code":"malformed_request","message":"The request must be a valid versioned JSON message."}}}
```

Stable error codes are `invalid_input`, `malformed_request`,
`unsupported_version`, `unsupported_operation`, `unauthorized`,
`backend_unavailable`, `backend_failure`, `timeout`, `not_found`, `busy`, and `io`.
Clients should use codes, never parse summaries. A whole-connection deadline or
connection-limit exhaustion can close the socket without a response; the client
returns a bounded transport/timeout error. Protocol changes require a new version
when existing clients cannot safely decode them.

## Package reads

The engine admits one search, metadata or inventory request at a time; conflicts return `busy` rather
than building an unbounded queue. Health/system-info remain independent. This
read gate is not a system-wide pacman transaction lock. There are no mutations
through the daemon. The internal transaction coordinator has a separate local
gate; it makes no system-wide package-lock claim.

## Development packaging

A local source bundle generates an x86-64 `waffle-foundation` PKGBUILD with an
actual source checksum. makepkg builds/tests the release binaries, collects
target dependency and Rust standard-library notices, then stages binaries, docs
and an opt-in user unit into its package root. Validation inspects the resulting
archive and runs those packaged binaries directly in a temporary private runtime.
The build/staging workflow never installs a package or enables a host service.
The separate 0.1.1 disposable-VM report establishes actual install/upgrade/remove,
user-manager lifecycle and cross-user/root refusal for that version. Those
results are not a 0.2.0 upgrade test or a general security audit. See
packaging/README.md, TESTING.md and ADR-0005.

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

## Installed inventory

```json
{"version":2,"id":43,"operation":{"type":"installed","query":{"source":"system","offset":0,"limit":100}}}
```

`query` defaults to both sources, offset 0, limit 100; limit must be 1..100.
`pacman --query --color never` supplies local name/version pairs. Its installed
IDs are package names (for example `bash`), not repository/name catalog IDs.
Origin is null: the local database cannot reliably establish a repository.
Installed versions can differ from versions in a current sync catalog.

`flatpak --system|--user list --app --columns=...` lists all local applications
in that scope, including ones whose recorded origin differs from the configured
catalog remote. No remote/cache refresh is required. Runtimes are excluded.
Flatpak IDs retain application/architecture/branch, and origin/version may be null
if the local tool does not supply them.

The `installed` data has `results.packages`, `failures`, requested `offset`,
`next_offset` and `total`. Items sort by source/scope/ID before paging. Counts
cover successful providers only; failures remain explicit on every combined page.
A selected-source failure fails the request. An offset past the end returns an
empty page with no next offset. Each page re-queries live state; offsets do not
promise snapshot consistency while another program changes installed packages.
All responses retain the 1 MiB framing cap and subprocess output/time limits.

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
The 0.1.1 VM lifecycle also passed on 25 October. On 27 October, 0.2.0 passed a
signed synthetic user-scope HTTP-cache integration, including real adapter and
client/daemon reads after its server stopped. Custom `XDG_CACHE_HOME` is preserved
in the backend environment. Public/system catalogs, production image behavior
and recovery remain unverified. TESTING separates these results.
