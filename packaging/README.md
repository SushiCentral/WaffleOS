# Local Arch development package

Status: build recipe, source-bundle preparation, staged installer and per-user
systemd unit implemented. Native outcomes are in [TESTING](../docs/TESTING.md).
This is a local development package, not a signed release or OS image.

## Build without installing

In an ordinary-user x86-64 Arch environment with existing Rust >=1.94, Python
>=3.11, base-devel/makepkg, pacman and systemd tools:

```sh
python scripts/arch_package.py prepare --output "$PWD/.local/package-review"
cd .local/package-review
makepkg --noconfirm --nocolor --log
```

The output directory must be new. Preparation also works on Windows; only Linux
building/staging requires Arch. It snapshots current source, including uncommitted
work, from an explicit directory allowlist. It excludes Git, private local data,
builds, environment files, logs and Python bytecode. It produces a normalized tar
archive, SHA-256 manifest and runnable PKGBUILD with its real source checksum.
No fake URL, skipped checksum or remote Git ref is invented. Review the snapshot
before sharing it. The archive is deterministic for identical file contents; that
does not establish reproducible binaries with rolling toolchains/repositories.

The template is `packaging/arch/PKGBUILD.in`. The generated recipe uses Cargo.lock,
collects licenses, runs release tests and stages into makepkg's empty package root.
It produces `waffle-foundation-0.2.0-1-x86_64.pkg.tar.zst`. Cargo may download locked
crates. No Arch dependencies are installed automatically; do not add `--syncdeps`,
`--install` or run makepkg as root as a shortcut.

For automated build, archive inspection and staged execution:

```sh
python scripts/validate_package.py
```

Each run uses a new `.local/arch-package/<UTC timestamp>/` directory, builds with
makepkg, checks archive ownership/modes/paths, binary linkage and license hashes,
then validates user-unit syntax offline. It runs staged binaries for health and
native pacman search, metadata, installed inventory, updates and upgrade
preview with a temporary private runtime and clean shutdown.
It never installs the package, changes the live pacman database, enables a service
or deletes a prior stage. Evidence is saved to `validation.json`.

## Installed layout

| Path | Purpose |
| --- | --- |
| `/usr/bin/waffled` | Ordinary-user read-only daemon |
| `/usr/bin/waffle-client` | Diagnostic client |
| `/usr/bin/waffle-upgrade-preview` | Ordinary-user libalpm preview helper |
| `/usr/lib/systemd/user/waffled.service` | Opt-in user unit, never root/system unit |
| `/usr/share/doc/waffle-foundation/` | Example config, usage and security notes |
| `/usr/share/licenses/waffle-foundation/` | Project license/NOTICE, dependency inventory/texts |

Runtime dependencies are glibc, gcc-libs, pacman and systemd. Flatpak is optional.
Running the binaries does not require Python or a Rust compiler. No files go to
`/etc`; there is no polkit policy, install script, preset, wants-link, root helper
or auto-start hook. Flatpak inventory uses the local system installation by
default. Catalog reads need a configured remote. The package omits the VM-only
upgrade command and its privileged test helper.

The license collector traverses the resolved Linux normal/build dependency closure
of the binaries, excluding dev-only edges. It records versions, origins, upstream
expressions, selected alternatives and notice hashes. MIT is selected where the
upstream expression offers MIT; Unicode-3.0 is retained where additionally required.
All available upstream license/notice texts are copied, including unused alternate
texts for transparency. New expressions or missing texts stop packaging for review.
Rust standard-library copyright/MIT notices from the Arch toolchain are included
separately with their hashes and compiler version. System libraries and an OS
image have separate obligations; this inventory is not a legal certification.

## Optional installation in an authorized disposable Arch VM

These commands change the VM and require authorization. They are documentation,
not actions performed by the scripts. Use the exact reviewed archive:

```sh
sudo pacman -U ./waffle-foundation-0.2.0-1-x86_64.pkg.tar.zst
systemctl --user daemon-reload
systemctl --user start waffled.service
waffle-client health
waffle-client search system bash
```

Start is separate from optional enablement after verification:

```sh
systemctl --user enable waffled.service
```

Run user-service commands as the ordinary login user without sudo. Do not enable
lingering or turn this into a root unit. Root is refused. The 0.1.0→0.1.1
install, service lifecycle, reinstall, upgrade and removal flow passed in the
isolated QEMU guest recorded at
`../docs/validation/system-vm-upgrade-2026-10-25.json`. This build guide remains
non-mutating; repeat package transactions only in a disposable VM.
The current 0.2.0/API 2 transition needs matching client/daemon binaries and an
explicit service restart. The [December guest](../docs/validation/system-vm-upgrade-2026-12-26.json)
verified this transition and the refusal of incompatible clients. Use the
[package upgrade guest](../validation/arch/README.md#installed-package-and-api-upgrade-guest)
to validate the transition.

## Unit behavior and configuration

The manager supplies `XDG_RUNTIME_DIR=%t`. The daemon validates it and creates its
0700 child and 0600 socket. No `RuntimeDirectory=` or cleanup command recursively
removes the directory. Normal shutdown removes only the daemon's matching socket
inode. `Restart=no` avoids retry loops on stale paths; inspect a crash-left socket
as documented in DEVELOPMENT before restarting. `KillMode=control-group` is intended
to bound descendants during systemd stop; the packaged user unit's lifecycle passed
in the recorded QEMU VM test.

The unit requests no-new-privileges, set-ID restrictions, locked personality,
no realtime scheduling, no writable/executable mappings, native syscall architecture,
explicit socket families and umask 0077. Network families remain available for an
explicitly selected Flatpak remote. It does not promise a filesystem sandbox or
protection against the same user. Namespace-dependent restrictions are avoided
for a per-user unit; runtime enforcement and backend compatibility passed in the
recorded disposable user-session test, within that VM's stated limits.

To use a config, create `~/.config/waffle/waffled.toml` from the installed example,
select only an existing remote if needed, and run `systemctl --user edit waffled.service`.
Use this drop-in (create the configuration file first):

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/waffled --config %h/.config/waffle/waffled.toml
```

Reload/restart the user unit afterwards. User settings never authorize privileged
operations. See DEVELOPMENT and SECURITY for defaults and remaining boundaries.

## Removal in that authorized VM

```sh
systemctl --user disable --now waffled.service
sudo pacman -R waffle-foundation
systemctl --user daemon-reload
```

Dependencies are not removed automatically. User config/drop-ins and crash-left
runtime paths are not package-owned; retain them or inspect individual files
separately. Never delete the whole XDG runtime tree. Staging-only validation has
no system installation to undo: only its own build and evidence artifacts exist.

Conventions follow [PKGBUILD](https://man.archlinux.org/man/PKGBUILD.5.en),
[makepkg](https://man.archlinux.org/man/makepkg.8.en) and
[systemd.exec](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html).
