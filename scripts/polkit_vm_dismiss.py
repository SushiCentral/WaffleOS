# SPDX-License-Identifier: Apache-2.0
"""Dismiss exactly one guest polkit prompt. Never prompt for or handle a password."""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path

from polkit_vm_review import ACTION

AGENT = "org.freedesktop.PolicyKit1.AuthenticationAgent"
AUTHORITY = "org.freedesktop.PolicyKit1"
OBJECT = "/org/waffleos/Validation/DismissAgent"
CANCELLED = AUTHORITY + ".Error.Cancelled"
INTERFACE = f"""<node><interface name="{AGENT}">
  <method name="BeginAuthentication">
    <arg type="s" direction="in"/>
    <arg type="s" direction="in"/>
    <arg type="s" direction="in"/>
    <arg type="a{{ss}}" direction="in"/>
    <arg type="s" direction="in"/>
    <arg type="a(sa{{sv}})" direction="in"/>
  </method>
  <method name="CancelAuthentication"><arg type="s" direction="in"/></method>
</interface></node>"""


def valid_prompt(expected, sender, path, interface, method, args) -> bool:
    return (bool(expected) and expected.startswith(":") and expected == sender
            and path == OBJECT and interface == AGENT and method == "BeginAuthentication"
            and len(args) == 6 and args[0] == ACTION and isinstance(args[4], str)
            and 0 < len(args[4]) <= 4096 and args[5] == [("unix-user", {"uid": 10001})])


def dismiss(guest, submit) -> None:
    """Only the requesting process registers, and only for its own test action."""
    if (os.getuid() != 10001 or os.geteuid() != 10001
            or not guest.MARKERS.issubset(Path("/proc/cmdline").read_text().split())):
        raise RuntimeError("Markers")
    Gio, GLib, Polkit = guest.Gio, guest.GLib, guest.Polkit
    authority = Polkit.Authority.get_sync(None)
    bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
    owner = guest.query_bus(bus, "GetNameOwner", "(s)", (AUTHORITY,), "(s)")
    subject = Polkit.UnixProcess.new_for_owner(os.getpid(), 0, os.geteuid())
    loop = GLib.MainLoop.new(None, False)
    results = []

    def reject(_bus, sender, path, interface, method, params, request):
        if not valid_prompt(owner, sender, path, interface, method, params.unpack()) or results:
            request.return_dbus_error("org.freedesktop.DBus.Error.AccessDenied", "Unexpected request.")
            return
        results.append("dismissed")
        request.return_dbus_error(CANCELLED, "Cancelled by the test user.")

    node = Gio.DBusNodeInfo.new_for_xml(INTERFACE)
    registration = bus.register_object(OBJECT, node.interfaces[0], reject)
    try:
        if not authority.register_authentication_agent_sync(subject, "C", OBJECT, None):
            raise RuntimeError("Registration")
        try:
            with ThreadPoolExecutor(max_workers=1) as executor:
                pending = executor.submit(submit)
                pending.add_done_callback(lambda _: GLib.idle_add(loop.quit))
                loop.run()
                pending.result()
            if results != ["dismissed"]:
                raise RuntimeError("Prompt")
        finally:
            if not authority.unregister_authentication_agent_sync(subject, OBJECT, None):
                raise RuntimeError("Unregister")
    finally:
        bus.unregister_object(registration)
