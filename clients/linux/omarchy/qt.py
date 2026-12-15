"""A real Qt Widgets target for the isolated background-mode check."""

import json
import os
from pathlib import Path

if (
    os.environ.get("OFALL_LAB") != "1"
    or os.environ.get("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.environ.get("WAYLAND_DISPLAY") != "wayland-2"
    or os.environ.get("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or "WAYLAND_SOCKET" in os.environ
    or Path("/run/user").exists()
    or Path("/dev/input").exists()
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

from PySide6.QtWidgets import QApplication, QLineEdit, QPushButton, QVBoxLayout, QWidget  # noqa: E402

app = QApplication(["freefall-qt"])
window = QWidget()
window.setWindowTitle("Freefall Qt")
layout = QVBoxLayout(window)
name = QLineEdit()
name.setAccessibleName("Qt name")
password = QLineEdit()
password.setEchoMode(QLineEdit.EchoMode.Password)
password.setAccessibleName("Qt password")
password.setText("qt-hidden-sentinel")
button = QPushButton("Qt save")
for widget in (name, password, button):
    layout.addWidget(widget)

state = {"pid": os.getpid(), "pressed": 0, "name": ""}


def save():
    state["name"] = name.text()
    tmp = Path("/tmp/qt.json.tmp")
    tmp.write_text(json.dumps(state))
    tmp.replace("/tmp/qt.json")


def pressed():
    button.setText("Qt saved")
    state["pressed"] += 1
    save()


button.clicked.connect(pressed)
name.textChanged.connect(save)
window.show()
save()
app.exec()
