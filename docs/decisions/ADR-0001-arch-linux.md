# ADR-0001: Arch Linux foundation

Status: Accepted product direction; installation/image validation pending.

Use Arch, pacman and Flatpak with KDE Plasma on Wayland. Reuse systemd,
NetworkManager and BlueZ where future features need them. The first native target
is an x86-64 VM. Do not introduce APT/Debian assumptions, a new resolver, kernel
or compositor. Upstream is rolling; Waffle tested channels are future work.

Consequences: real package tests require Arch and existing databases/remotes.
Btrfs, GRUB and Calamares remain targets until installation and recovery tests
establish actual support. No automatic rollback is claimed.
