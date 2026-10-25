# ADR-0003: Unprivileged same-user development service first

Status: Accepted for the read-only slice. A privileged system service is planned.

Use a Linux Unix socket with OS credentials and private XDG runtime paths.
Refuse root/set-ID execution and unknown users; provide no Windows/TCP fallback.
Make all current operations read-only. Do not pretend a same-user UID check is
authorization for system package mutations.

Consequences: the first service is per-user rather than the future root system
daemon. This intentionally limits scope until a narrow OS-authorized helper and
transaction ownership are tested. No unit is installed, no privilege elevation
occurs and install/remove cannot be expressed. Client and service verify OS
identity; authentication never comes from JSON. Same-user malicious processes
remain in the same trust domain. See SECURITY for lifecycle and race limitations.
