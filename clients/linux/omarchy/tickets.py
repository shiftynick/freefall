"""Two independent fixture apps. Only their widgets connect the inbox to local drafts."""

import json
import os
import random
import sys
from pathlib import Path

if (
    Path(__file__) != Path("/lab/tickets.py")
    or os.getenv("OFALL_LAB") != "1"
    or os.getenv("OFALL_TASKS") != "1"
    or os.getenv("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.getenv("WAYLAND_DISPLAY") != "wayland-2"
    or os.getenv("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or "WAYLAND_SOCKET" in os.environ
    or "DISPLAY" in os.environ
    or any(Path(p).exists() for p in ("/dev/input", "/dev/snd", "/run/user"))
):
    raise SystemExit("Use the isolated Omarchy lab launcher")


def record(name, **state):
    tmp = Path(f"/tmp/{name}.new")
    tmp.write_text(json.dumps(dict(pid=os.getpid(), **state)))
    tmp.replace(f"/tmp/{name}.json")


def inbox():
    import gi

    gi.require_version("Gtk", "3.0")
    from gi.repository import GLib, Gtk

    GLib.set_prgname("ofall-inbox")
    # Random IDs and presentation order. Only the independent Rust test
    # checks the expected queues. The planner sees the labels over AT-SPI.
    cases = [
        ("I was charged twice for the same item.", "Billing"),
        ("Where is my package?", "Shipping"),
        ("I need a copy of my invoice.", "Billing"),
        ("My parcel has not arrived yet.", "Shipping"),
    ]
    random.shuffle(cases)
    ids = random.sample(range(1000, 10000), len(cases))
    expected = [[str(n), queue] for n, (_, queue) in zip(ids, cases, strict=True)]
    window = Gtk.Window(title="Support inbox")
    layout = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
    layout.set_border_width(10)
    number = Gtk.Label()
    message = Gtk.Label()
    message.set_line_wrap(True)
    message.set_max_width_chars(22)
    advance = Gtk.Button(label="Next ticket")
    for widget in (number, message, advance):
        layout.pack_start(widget, False, False, 0)
    window.add(layout)
    index = -1

    def show(*_):
        nonlocal index
        index += 1
        number.set_text(f"Ticket {ids[index]}")
        message.set_text(cases[index][0])
        advance.set_sensitive(index < len(cases) - 1)
        record("inbox", index=index, expected=expected)

    advance.connect("clicked", show)
    show()
    window.show_all()
    Gtk.main()


def drafts():
    from PySide6.QtWidgets import QApplication, QLabel, QLineEdit, QPushButton, QVBoxLayout, QWidget

    app = QApplication(["ofall-drafts"])
    app.setDesktopFileName("ofall-drafts")
    window = QWidget()
    window.setWindowTitle("Local drafts")
    layout = QVBoxLayout(window)
    field = QLineEdit()
    field.setAccessibleName("Ticket number")
    field.setPlaceholderText("Ticket number")
    buttons = [QPushButton("Billing"), QPushButton("Shipping")]
    result = QLabel("No drafts")
    for widget in (field, *buttons, result):
        layout.addWidget(widget)
    rows = []

    def save(button):
        rows.append([field.text(), button.text()])
        result.setText("Draft " + " ".join(rows[-1]))
        field.clear()
        # Make it impossible to keep clicking a cached button number.
        a, b = buttons
        previous = a.text()
        a.setText(b.text())
        b.setText(previous)
        record("drafts", rows=rows)

    for button in buttons:
        button.clicked.connect(lambda _checked=False, button=button: save(button))
    window.show()
    record("drafts", rows=rows)
    app.exec()


if __name__ == "__main__":
    {"inbox": inbox, "drafts": drafts}[sys.argv[1]]()
