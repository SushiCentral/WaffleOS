# ADR 0006: supervise read-only backend process groups

Status: accepted, implemented in Foundation 0.1.1.

## Context

Tokio's child kill-on-drop terminates the immediate child. A backend can spawn
another process that keeps pipes open or continues after cancellation. The API
still exposes only typed pacman/Flatpak reads; no process selection is accepted
from a caller.

## Decision

On Linux, start every backend in a fresh process group using the safe process
API. A guard owns the child and kills the group before dropping the child on
future cancellation. Timeout and output/read failure explicitly kill the group
before killing/reaping the leader. Group signaling uses nix's safe API and
ordinary Unix permissions; it grants no privileges.

Do not signal a group after the child has been reaped: its numeric identifier
can eventually be reused. On success the completed child's ID is unavailable
and the guard does not send a signal. Retain null stdin, bounded pipes, fixed
executables/argv, cleared environments and the existing deadline.

## Evidence and limits

Native Arch tests launch a Python test leader and a real sleep descendant, then
exercise timeout, output overflow and task cancellation. Both processes cease
executing in all three cases. Python is a test prerequisite and is never an IPC
operation or production backend.

This does not supervise arbitrary process trees. Descendants that deliberately
detach, close pipes and outlive a reaped leader need cgroup ownership. The user
unit also requests KillMode=control-group for manager stop. Neither mechanism
defines safe interruption or recovery for package mutations; authorization and
transaction ownership remain prerequisites for those operations.
