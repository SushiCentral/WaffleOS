# ADR 0009. Give each packaged read its own cgroup

## Decision

Use the cgroup v2 subtree delegated by the systemd user manager for package
queries and the read-only upgrade preview. Keep the process groups from
[ADR 0006](ADR-0006-backend-process-groups.md). The packaged unit requires
both mechanisms. Direct development builds still use process groups.

## Why

A package tool can leave a helper running after it exits. A new session can
leave the original process group. Waiting for a specific command or sending
signals to the old numeric group after reaping the leader cannot safely stop
such a helper. Stopping the whole service would also interrupt other reads.

## Execution

1. The unit sets `Delegate=yes` and `WAFFLE_DELEGATE_READS=1`.
   The daemon reads its own kernel membership under the matching user
   manager and exact `waffled.service`. The flag supplies no path or UID.
   Missing delegation in this mode makes the backend unavailable.
2. Before spawning, the supervisor creates a new direct child and opens its
   `cgroup.kill`. An existing name is skipped. The service's own cgroup is
   never used as the cleanup target.
3. The process starts its own binary in a private synchronous mode. The only
   input is a generated child name, an inode number and a bounded typed
   request. The launcher reconstructs the executable and argument list from
   the read allowlist. It has no general command, environment or path option.
   It refuses root, mismatched IDs and unexpected service locations.
4. The launcher writes its own membership through a pinned directory handle
   and verifies the resulting kernel path before replacing itself with the
   selected program. The normal daemon socket and Tokio runtime never start
   in this child. This keeps the threaded parent's spawn path free of unsafe
   callbacks and shell evaluation.
5. The owner signals its process group while the leader is still owned.
   It cleans up the cgroup on all return paths, including after a successful
   leader exit. It waits up to two seconds for an empty child to disappear.
   A cleanup failure on a completed read is a backend error. Cancellation
   drops the guard and attempts cleanup without a response channel.

## Limits

A user who controls this session can change their own unit. Trusted tools
with permission to migrate processes could leave the subtree. The service
does not rely on cgroups for access control or elevation. An administrator
may disable delegation. The package requires an ordinary, non-root Arch
user session with the documented systemd and cgroup v2 interfaces.

The [guest fixture](../../validation/arch/README.md#backend-cgroup-guest)
tests detached children under a delegated unit. The installed-package test
observes a real pacman read in a short-lived group and checks the daemon
stays available. A write transaction needs different interruption behavior.
Killing a package writer can leave a deployment incomplete.
