# Product foundation

Waffle OS aims to make Linux approachable without hiding advanced tools. Everyday
workflows should not require the terminal. Visual design is intended to combine
roughly 60% macOS inspiration with 40% Waffle identity; no desktop UI is built in
this slice.

## Fixed direction

- Arch Linux, upstream rolling releases. Tested release channels remain planned.
- KDE Plasma on Wayland; retain the Linux desktop and system infrastructure.
- Rust core/services; Qt/QML UI, C++ integration and Python tooling when useful.
- pacman system packages and Flatpak desktop applications, with explicit origins.
- x86-64 VM first. Architecture comes from the target, not hardcoded backend IDs.
- Btrfs, GRUB and Calamares are installation targets requiring VM validation.
  Snapshots alone do not establish bootable recovery.
- Local-first AI later, with typed authorized actions and visible user control.
- No mandatory cloud account, telemetry default, or silent privilege escalation.

## Initial scope

Foundation 0.2.0 exposes read-only system and package information through API 2.
Users can inspect installed packages, cached Arch updates and a proposed full
upgrade. The separate [transaction library](TRANSACTIONS.md) and
[guest experiments](../validation/arch/README.md) test how to handle approval
and interruption. The daemon offers no install, remove, apply, privileged shell
or arbitrary file-write operation.

## Deferred

Store, Hub (including Super+Space), Settings, design tokens, AI, Snap, AUR,
ARM64 images, automatic updates, custom kernels and custom compositors are outside
this slice. AUR is not treated as an official trusted repository. Original Waffle
code and documentation use Apache 2.0; upstream components retain their licenses.
