# Waffle Foundation — development package

This package supplies an ordinary-user read-only daemon and diagnostic client.
Package installation, removal and upgrades, GUI and AI features are planned.

## Start and inspect

The 0.2.0 binaries use API 2. After upgrading from 0.1.x, update both binaries,
reload the user manager and use `systemctl --user restart waffled.service`.
An old running daemon will reject the new client.

In an ordinary Arch login session, after the package has been installed:

```sh
systemctl --user daemon-reload
systemctl --user start waffled.service
waffle-client health
waffle-client system-info
waffle-client search system bash
waffle-client metadata system core/bash
waffle-client installed
waffle-client installed system
waffle-client installed system 100
waffle-client updates
waffle-client upgrade-preview
# Optional, requires Flatpak
waffle-client installed flatpak
# Requires an existing configured Flatpak remote
waffle-client updates flatpak
```

The user service requires cgroup v2 and systemd delegation for native reads.
If health works but a backend is unavailable, check
`systemctl --user show waffled.service -p Delegate -p ControlGroup`.
The unit should report `Delegate=yes` and run under your user manager.
Reload the user manager and restart the service after replacing package
files. Avoid running the daemon as root. Each backend read gets a temporary
child cgroup. The service cleans it up when that read finishes or is cancelled.

By default, `installed` queries both providers and reports any individual failures.
For the next page, use the same provider and the returned `next_offset`. For
example, `waffle-client installed all 100` starts at the 101st combined item.

The updates list and upgrade preview reflect the existing pacman cache and may
be stale. The preview resolves package metadata without applying changes.

Run user commands without sudo. Do not run waffled as root. Package installation
does not start or enable it. If service startup has been verified in your VM,
optional login enablement is `systemctl --user enable waffled.service`.
Service startup through an actual user manager is not established by static unit
verification or a direct daemon run. No lingering is required.

The default disables Flatpak catalogs; local Flatpak inventory remains available
when the tool is installed. Existing pacman databases are never refreshed. An origin
label is not a publisher-trust endorsement. Search can report explicit partial
provider failures. The installed Arch inventory reports a null origin because the
local database cannot establish it reliably. Flatpak cached mode may access its
selected remote.

## Explicit optional configuration

Copy `waffled.toml.example` from this documentation directory to your own
`~/.config/waffle/waffled.toml` after creating that directory. To enable catalog reads,
name only an existing remote and select `flatpak_scope = "system"` or `"user"`.
System is the default and user means the daemon owner's installation. Waffle
never adds a remote automatically. Inventory does not depend on remote setup.

Run `systemctl --user edit waffled.service` and enter:

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/waffled --config %h/.config/waffle/waffled.toml
```

Then run `systemctl --user daemon-reload` and `systemctl --user restart waffled.service`.
Invalid or missing explicitly selected config stops startup; it never silently
falls back. User config cannot enable privileged operations.

## Stop and remove

```sh
systemctl --user disable --now waffled.service
sudo pacman -R waffle-foundation
systemctl --user daemon-reload
```

The pacman command changes the machine and needs your approval/privileges. It is
not run by Waffle. Dependencies are retained. User configuration and drop-ins
are not package-owned and are not removed automatically.

The socket is `$XDG_RUNTIME_DIR/waffle/waffled.sock`, beneath verified private
0700 directories with mode 0600. Normal shutdown removes its own matching socket.
If a crash leaves a stale socket, establish that your previous daemon has stopped,
inspect only this exact socket's ownership/type in your private directory, then
remove that socket alone. Never delete a complete XDG runtime tree. There is no
automatic restart/recursive runtime cleanup.

## Security and notices

The boundary authenticates users, not individual applications. Same-user malicious
processes share trust. No privileged helper or mutation authorization exists.
See `SECURITY.md`, installed beside the usage notes, for remaining limitations.

Original Waffle code/documentation use Apache 2.0. The package's project license,
NOTICE, dependency inventory and upstream texts are under
`/usr/share/licenses/waffle-foundation/`. Third-party sources retain their own
terms. The local build has no signature and is not a production release.
