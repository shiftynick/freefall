"""Exercise the native panel and actual client worker on disposable Wayland fixtures."""

import json
import os
import select
import socket
import subprocess
import sys
import time
from pathlib import Path

if (
    os.getenv("OFALL_LAB") != "1"
    or os.getenv("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.getenv("WAYLAND_DISPLAY") != "wayland-2"
    or os.getenv("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or os.getenv("QT_QPA_PLATFORM") != "offscreen"
    or "WAYLAND_SOCKET" in os.environ
    or "DISPLAY" in os.environ
    or any(Path(p).exists() for p in ("/dev/input", "/dev/snd", "/run/user"))
    or not Path("/lab/session.sh").is_file()
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

sys.path.insert(0, "/opt/preview")
from panel import Panel  # noqa: E402
from PySide6.QtCore import Qt  # noqa: E402
from PySide6.QtTest import QTest  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402

PICKER = Path("/tmp/picker-calls")
SHARE = Path("/tmp/share-window")
CLIENT = "/opt/freefall-linux"
PID = int(os.environ["OFALL_TARGET_PID"])


def wait_for(panel, condition):
    deadline = time.monotonic() + 8
    while not condition():
        assert time.monotonic() < deadline, (panel.status.text(), panel.notice.text())
        QTest.qWait(20)


def click(button):
    assert button.isVisible() and button.isEnabled(), button.text()
    QTest.mouseClick(button, Qt.MouseButton.LeftButton)


def exercise(port: int):
    calls = PICKER.read_bytes()
    panel = Panel(CLIENT, PID, port)
    panel.show()
    QTest.qWait(50)
    assert not panel.consent.isVisible()
    assert panel.worker is None and PICKER.read_bytes() == calls
    # A restarted app cannot reuse consent, even when its PID matches.
    panel.ticks += 1
    click(panel.primary)
    assert panel.status.text() == "App unavailable" and PICKER.read_bytes() == calls
    panel.ticks -= 1

    # A dismissed system picker never opens a brain session or retries.
    click(panel.primary)
    wait_for(panel, lambda: panel.worker is None)
    assert panel.status.text() == "Cancelled", panel.notice.text()
    assert PICKER.read_bytes() == calls + b"called\n"
    clients = json.loads(subprocess.check_output(["hyprctl", "-j", "clients"]))
    (window,) = [w for w in clients if w["pid"] == PID]
    SHARE.write_text(window["stableId"])

    def choose():
        assert panel.worker is None and not panel.consent.isChecked()
        before = PICKER.read_bytes()
        click(panel.primary)
        wait_for(panel, lambda: panel.thumb.isVisible())
        assert panel.status.text() == "Local preview" and not panel.primary.isEnabled()
        assert not panel.thumb.pixmap().isNull() and panel.frames == 0
        swatch = panel.thumb.pixmap().toImage().pixelColor(8, 8)
        assert swatch.red() > 180 and swatch.blue() < 130, "wrong window in the local preview"
        assert PICKER.read_bytes() == before + b"called\n"

    # Even a TCP handshake to the brain must wait for confirmation.
    with socket.socket() as observer:
        observer.bind(("127.0.0.1", 0))
        observer.listen()
        panel.port = observer.getsockname()[1]
        choose()
        assert not select.select([observer], [], [], 0.2)[0]
        click(panel.cancel)
        assert not panel.thumb.isVisible() and panel.worker is None
        choose()
        panel.timer.start(20)
        wait_for(panel, lambda: panel.worker is None)
        assert panel.status.text() == "Expired" and not panel.thumb.isVisible()
        assert not select.select([observer], [], [], 0.2)[0]
        panel.port = port

    def share():
        choose()
        panel.consent.click()
        click(panel.primary)
        wait_for(panel, lambda: panel.worker is not None and panel.frames >= 1)
        assert panel.status.text().startswith("Sharing")
        return Path(f"/proc/{panel.worker.processId()}")

    child = share()
    panel.question.setText("Show me a dry run")
    click(panel.send)
    wait_for(panel, lambda: not panel.busy and panel.frames >= 2)
    assert "dry run" in panel.notice.text().lower(), panel.notice.text()
    click(panel.primary)
    assert panel.status.text() == "Paused" and not child.exists()
    paused = panel.frames
    QTest.qWait(1100)
    assert panel.frames == paused
    child = share()
    QTest.keyClick(panel, Qt.Key.Key_Escape)
    wait_for(panel, lambda: panel.worker is None)
    assert not child.exists() and panel.status.text() == "Stopped"
    child = share()
    panel.timer.start(20)
    wait_for(panel, lambda: panel.worker is None)
    assert not child.exists() and panel.status.text() == "Expired"
    child = share()
    panel.worker.closeWriteChannel()
    wait_for(panel, lambda: panel.worker is None)
    assert not child.exists(), "worker survived loss of panel connection"
    child = share()
    panel.close()
    assert not child.exists() and panel.worker is None
    SHARE.unlink()
    print("Preview passed · consent, PID change, cancellation, dry run, pause, fresh share, Esc, expiry and close")


app = QApplication([])
app.setQuitOnLastWindowClosed(False)
with subprocess.Popen(
    [os.environ["FREEFALL_PYTHON"], "/opt/fake_brain.py", "--provider", "fake:demo", "--data-dir", "/tmp/panel-brain"],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    text=True,
) as brain:
    line = brain.stdout.readline()
    assert line.startswith("PORT "), "local brain failed to start"
    exercise(int(line.split()[1]))
