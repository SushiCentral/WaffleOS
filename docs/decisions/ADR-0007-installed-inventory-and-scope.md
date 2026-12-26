# ADR-0007: Installed identities, explicit Flatpak scope and protocol 2

Status: Accepted for Foundation 0.2.0, 27 October 2026.

## Context

Search/metadata described repository catalog entries. Reusing that type for
pacman's local database would invent a repository origin or imply that an
installed version matches the catalog. Flatpak also has user and system
namespaces; an application ID alone does not identify an installation.

## Decision

- Add a distinct `InstalledPackage` value and a typed `installed` read operation.
  Pacman installed IDs are package names; their origins are null. Flatpak IDs
  retain application/architecture/branch and carry explicit scope/recorded origin.
- Keep package types in waffle-system-api; configuration reuses its scope enum.
- Select one Flatpak installation per service via `flatpak_scope`, default system
  for existing configurations. Named alternate system installations remain out of
  scope. Clients cannot supply installation paths or grant privilege by scope.
- Enumerate local Flatpak applications without a catalog remote. Existing remote
  configuration enables catalog reads only; inventory includes other recorded
  origins within the selected installation and excludes runtimes.
- Page installed results at 1..100 items with live offsets, total and next offset.
  Preserve provider failures; do not silently report unavailable inventory as empty.
  Offset paging does not promise consistency across external package changes.
- Share the existing one-read gate, subprocess deadlines/output limits and response
  framing limits. Fixed argv queries only; add no root/helper/mutation operation.
- Make candidate scope explicit in protocol 2. The strict version-1 decoder cannot
  safely accept the new shape, so reject version 1 and require matched binaries
  and an explicit daemon restart across an upgrade. Do not add implicit restart.
- Preserve XDG_CACHE_HOME alongside the other user-session paths in the native
  backend environment. Test with private XDG state so accidental default-cache
  use does not make a cache integration pass.

## Validation and consequences

Windows and native Arch suites cover malformed paging, invalid/hostile provider
data, scope, unknown origins, partial failures, paging and framed service dispatch.
Native reads enumerate installed system packages and both Flatpak scopes; the
current fixture installation has no installed Flatpak apps.

A separate explicitly opted-in, non-root, network-isolated container fixture uses
a signed synthetic HTTP catalog. It stops the loopback server before testing
cached adapter and real client/daemon reads. This closes the earlier positive
user-cache integration gap without claiming Flathub/system-cache compatibility,
universal offline operation, application installation or AppStream-rich metadata.

The fixture's remote/signing material is confined to its private ignored test
directories. Production code still never adds or refreshes a remote. The old
file-remote cache failure remains historical evidence. GitHub workflow execution
and a 0.1.x-to-0.2.0 installed-package upgrade require separate actual runs.

## Upstream references

- [pacman query operations](https://man.archlinux.org/man/pacman.8.en)
- [Flatpak command reference: list, scopes, columns and cached catalog reads](https://docs.flatpak.org/en/latest/flatpak-command-reference.html)
- [Pinned checkout action v7.0.1](https://github.com/actions/checkout/tree/3d3c42e5aac5ba805825da76410c181273ba90b1)
