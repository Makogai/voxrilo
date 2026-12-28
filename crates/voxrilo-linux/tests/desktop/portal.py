"""Stands in for the portals of a Wayland desktop, which do not run in tests.

Answers as the documentation of xdg-desktop-portal says and writes what it was
asked for to standard output, one JSON list per line. A line on standard input
presses the shortcut: `down` or `up`. Usage: portal.py allow|refuse|missing
"""
import json
import sys

import dbus
import dbus.lowlevel
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

mode = sys.argv[1]
NAME = "org.freedesktop.portal."
SHORTCUTS, REMOTE = NAME + "GlobalShortcuts", NAME + "RemoteDesktop"


def tell(*what):
    print(json.dumps(what), flush=True)


PATH = "/org/freedesktop/portal/desktop"
bound = []


def on_message(bus, message):
    """Both portals have methods of the same names at one path, which the
    service classes of this library cannot offer."""
    interface, method = message.get_interface(), message.get_member()
    if message.get_type() != 1 or interface not in (SHORTCUTS, REMOTE) or mode == "missing":
        return dbus.lowlevel.HANDLER_RESULT_NOT_YET_HANDLED
    arguments, sender = message.get_args_list(), message.get_sender()
    reply = dbus.lowlevel.MethodReturnMessage(message)
    if method == "NotifyKeyboardKeysym":
        tell("key", int(arguments[2]), int(arguments[3]))
        bus.send_message(reply)
        return dbus.lowlevel.HANDLER_RESULT_HANDLED
    options, results, code = arguments[-1], {}, 0
    owner = sender[1:].replace(".", "_")
    if method == "CreateSession":
        results["session_handle"] = f"{PATH}/session/{owner}/{options['session_handle_token']}"
    elif method == "BindShortcuts":
        name, details = arguments[1][0]
        bound[:] = [arguments[0], name]
        tell("shortcut", details["preferred_trigger"])
        code = int(mode == "refuse")
    elif method == "SelectDevices":
        tell("devices", int(options["types"]), str(options.get("restore_token", "")))
    elif method == "Start":
        results.update(devices=dbus.UInt32(1), restore_token="remember-me")
        code = int(mode == "refuse")
    request = f"{PATH}/request/{owner}/{options['handle_token']}"
    reply.append(dbus.ObjectPath(request))
    bus.send_message(reply)

    def respond():
        signal = dbus.lowlevel.SignalMessage(request, NAME + "Request", "Response")
        signal.append(dbus.UInt32(code), dbus.Dictionary(results, signature="sv"), signature="ua{sv}")
        bus.send_message(signal)

    GLib.timeout_add(20, respond)
    return dbus.lowlevel.HANDLER_RESULT_HANDLED


def on_line(source, _condition):
    line = source.readline().strip()
    if not line:
        loop.quit()
        return False
    member = "Activated" if line == "down" else "Deactivated"
    signal = dbus.lowlevel.SignalMessage(PATH, SHORTCUTS, member)
    signal.append(*bound, dbus.UInt64(0), dbus.Dictionary({}, signature="sv"), signature="osta{sv}")
    bus.send_message(signal)
    return True


bus = dbus.SessionBus(mainloop=DBusGMainLoop())
bus.add_message_filter(on_message)
name = dbus.service.BusName(NAME + "Desktop", bus)
GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, on_line)
tell("ready")
loop = GLib.MainLoop()
loop.run()
