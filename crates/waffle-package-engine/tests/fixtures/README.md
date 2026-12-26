# Recorded pacman output

Captured on 21 October 2026 in the approved non-root Arch test container, using
pacman 7.1.0 / libalpm 16.0.1 and its existing core sync database. No refresh was
performed by these commands. Locale: `LC_ALL=C`.

```text
pacman --sync --search --color never -- bash
pacman --sync --info --color never -- core/bash
```

The search fixture retains the exact core/bash header and description. The
metadata fixture retains the exact Repository, Name, Version and Description
lines; other package fields are omitted. Both describe repository version
5.3.20-1. This snapshot validates parser formatting independently of whatever
package versions exist on future test machines.

These fixtures cover selected upstream fields in one pacman version, repository
and locale.

`pacman-7.1.0-query.txt` is a small synthetic `pacman -Q` listing used to verify
the local name/version parser and deterministic inventory ordering.

`pacman-7.1.0-updates.txt` is a synthetic `pacman -Qu` listing used to verify
the cached update parser, including pacman's optional `[ignored]` marker.

# Flatpak 1.18.4 local fixture — 25 October 2026

`flatpak-1.18.4-local.txt` records actual tab-separated output from the real
Flatpak CLI against a signed synthetic local repository in a disposable Arch
container. The application was exported only for this test; no app/runtime was
installed. Empty summary/version fields are real output, not missing columns.
The parser regression passes. This file remote did not populate the summary
cache required by `--cached`, so the opt-in native cached-catalog integration
failed. See the [file fixture](../../../../docs/validation/flatpak-local-fixture-2026-10-25.json)
and [failed cached run](../../../../docs/validation/flatpak-cached-failed-2026-10-25.json).

Later HTTP fixtures warmed the cache successfully for
[user](../../../../docs/validation/flatpak-cache-0.2.0-2026-10-27.json) and
[system](../../../../docs/validation/flatpak-cached-2026-11-30.json) remotes.
The [public Flathub run](../../../../docs/validation/flathub-catalog-2026-11-30.json)
also exercised a warmed cache after network disconnection.
