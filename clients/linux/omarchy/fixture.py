"""Two deliberately indistinguishable windows apart from their pixels and identity."""

import itertools
import os
import sys
from pathlib import Path

import gi

if (
    os.environ.get("OFALL_LAB") != "1"
    or os.environ.get("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.environ.get("WAYLAND_DISPLAY") != "wayland-2"
    or "WAYLAND_SOCKET" in os.environ
    or Path("/run/user").exists()
    or Path("/dev/input").exists()
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

target = sys.argv[1] == "target"
color = "#dd3255" if target else "#1174e9"
window = Gtk.Window(title="Identical")
window.set_default_size(260, 200)
window.set_decorated(False)
style = Gtk.CssProvider()
style.load_from_data(f"window {{ background-image: none; background-color: {color}; }}".encode())
Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
if target:
    # A changing label lets the Rust test detect a capture loop stuck on
    # its first buffer even though the background color remains correct.
    ticks = itertools.count()
    label = Gtk.Label()
    window.add(label)

    def update():
        label.set_text(f"Frame {next(ticks)}")
        return True

    GLib.timeout_add(100, update)
elif sys.argv[1] == "input":
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    button = Gtk.Button(label="Press after typing")
    entry = Gtk.Entry()

    def clicked(_button):
        if entry.get_text() == "hello":
            Path("/tmp/clicked-after-text").touch()

    button.connect("clicked", clicked)
    box.pack_start(button, True, True, 0)
    box.pack_end(entry, False, False, 0)
    window.add(box)
    entry.grab_focus()
window.show_all()


def check_close():
    if Path("/tmp/close-target").exists():
        Gtk.main_quit()
        return False
    return True


if target:
    GLib.timeout_add(25, check_close)
Gtk.main()
