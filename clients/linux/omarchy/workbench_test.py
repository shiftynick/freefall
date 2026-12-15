"""Exercise the Qt controls over the real offline worker and private app sessions."""

import json
import os
import sys
import time
from pathlib import Path

if (
    Path(__file__) != Path("/lab/workbench_test.py")
    or any(os.getenv(flag) != "1" for flag in ("OFALL_LAB", "OFALL_TASKS", "OFALL_WORKSPACE", "OFALL_APP_TEST"))
    or os.getenv("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.getenv("WAYLAND_DISPLAY") != "wayland-2"
    or os.getenv("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or os.getenv("QT_QPA_PLATFORM") != "offscreen"
    or "WAYLAND_SOCKET" in os.environ
    or "DISPLAY" in os.environ
    or any(Path(p).exists() for p in ("/dev/input", "/dev/snd", "/run/user"))
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

sys.path.insert(0, "/opt/preview")
from workbench import Workbench  # noqa: E402
from PySide6.QtCore import Qt  # noqa: E402
from PySide6.QtTest import QTest  # noqa: E402
from PySide6.QtWidgets import QApplication  # noqa: E402


def state(name):
    return json.loads(Path(f"/tmp/{name}.json").read_text())


def shares():
    calls = Path("/tmp/picker-calls")
    return len(calls.read_text().splitlines()) if calls.exists() else 0


def click(button):
    assert button.isVisible() and button.isEnabled(), button.text()
    QTest.mouseClick(button, Qt.MouseButton.LeftButton)


def wait(window, target):
    deadline = time.monotonic() + 45
    while window.state != target:
        assert window.worker and time.monotonic() < deadline, (target, window.state, window.status.text())
        QTest.qWait(25)
    if target in ("done", "stopped", "error"):
        assert window.worker is None and window.pending is None and not window.countdown.isActive()


def exercise(window):
    window.show()
    QTest.qWait(50)
    assert not window.primary.isEnabled() and not window.worker and shares() == 0
    click(window.examples[2])
    assert window.apps["drafts"].isChecked() and not window.apps["inbox"].isChecked()
    window.task.setText("Draft the next ticket" + " " * 120 + "and send it")
    assert not window.primary.isEnabled()
    click(window.examples[2])
    click(window.apps["drafts"])
    assert not window.primary.isEnabled()
    click(window.apps["inbox"])
    click(window.primary)
    wait(window, "error")
    assert "needs access" in window.status.text() and shares() == 0
    click(window.primary)
    click(window.examples[0])
    # Even with both apps selected, the read-only plan shares just the inbox.
    click(window.apps["drafts"])
    QTest.keyClick(window.task, Qt.Key_Return)
    wait(window, "done")
    expected = state("inbox")["expected"]
    assert shares() == 1 and all(part in window.result_title.text() for part in expected[0])
    assert window.result.isVisible() and window.result_body.text() and "Read-only" in window.status.text()
    assert not state("drafts")["rows"] and state("inbox")["index"] == 0
    print("Verified task scope and read-only classification", flush=True)

    for action in ("decline", "expire", "escape", "replay", "close"):
        click(window.primary)
        click(window.examples[2])
        click(window.primary)
        wait(window, "review")
        assert window.pending["number"] == "4821" and window.teams["Billing"].isChecked()
        assert window.stop.text() == "Decline" and window.countdown.isActive()
        if action == "decline":
            previous = window.pending["token"]
            print("Waiting for draft approval", flush=True)
            QTest.qWait(400)
            click(window.stop)
        elif action == "expire":
            window.seconds = 1
            window.tick()
        elif action == "escape":
            QTest.keyClick(window, Qt.Key_Escape)
        elif action == "replay":
            window.send(op="approve", token=previous, department="Billing")
        else:
            window.close()
            window.show()
        wait(window, "error" if action == "replay" else "stopped")
        if action == "replay":
            assert "repeated approval" in window.status.text()
        assert not state("drafts")["rows"] and state("inbox")["index"] == 0
    assert shares() == 6
    print("Verified decline, countdown, Escape, stale approval and close without saving", flush=True)

    click(window.primary)
    click(window.examples[1])
    click(window.primary)
    wait(window, "review")
    assert shares() == 8 and not state("drafts")["rows"] and state("inbox")["index"] == 0
    first = window.pending
    assert first["number"] == expected[0][0] and first["count"] == 2
    correction = "Shipping" if first["department"] == "Billing" else "Billing"
    click(window.teams[correction])
    click(window.primary)
    wait(window, "review")
    saved = [[first["number"], correction]]
    second = window.pending
    assert state("drafts")["rows"] == saved and state("inbox")["index"] == 1
    assert window.progress.value() == 1 and correction in window.history.text()
    assert first["token"] != second["token"] and second["number"] == expected[1][0]
    click(window.primary)
    wait(window, "done")
    saved.append([second["number"], second["department"]])
    assert state("drafts")["rows"] == saved and state("inbox")["index"] == 1
    assert len(window.rows) == 2 and "Verified 2" in window.result_title.text()
    assert window.result.isVisible() and correction in window.result_body.text()
    click(window.primary)
    assert not window.task.text() and not any(b.isChecked() for b in window.apps.values())
    print("Verified correction, separate approvals, progress and saved drafts", flush=True)


if __name__ == "__main__":
    app = QApplication([])
    app.setQuitOnLastWindowClosed(False)
    window = Workbench(["/opt/brain/bin/python", "/lab/workspace.py"], "/opt/logo.png")
    try:
        exercise(window)
    finally:
        window.close()
