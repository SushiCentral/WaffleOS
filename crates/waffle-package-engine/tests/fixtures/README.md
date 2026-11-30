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

These are selected upstream catalog fields, not a claim that all pacman versions,
repositories or localized formats have been tested. Flatpak fixtures remain
synthetic until an existing remote is explicitly selected for native validation.

`pacman-7.1.0-query.txt` is a small synthetic `pacman -Q` listing used to verify
the local name/version parser, deterministic ordering and response cap.

`pacman-7.1.0-updates.txt` is a synthetic `pacman -Qu` listing used to verify
the cached update parser, including pacman's optional `[ignored]` marker.
# Flatpak 1.18.4 local fixture — 25 October 2026

`flatpak-1.18.4-local.txt` records actual tab-separated output from the real
Flatpak CLI against a signed synthetic local repository in a disposable Arch
container. The application was exported only for this test; no app/runtime was
installed. Empty summary/version fields are real output, not missing columns.
The parser regression passes. This file remote did not populate the summary
cache required by `--cached`, so the opt-in native cached-catalog integration
failed. Public/HTTP catalog integration remains unverified; see the retained
fixture and failed-run reports in `docs/validation/`.
