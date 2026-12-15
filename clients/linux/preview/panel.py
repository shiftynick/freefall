#!/usr/bin/env python3
"""Opt-in, private Wayland dry run. The panel never opens a portal on startup."""

import argparse
from pathlib import Path

from PySide6.QtCore import QProcess, Qt, QTimer
from PySide6.QtGui import QKeySequence, QPixmap, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

STYLE = """
QWidget { background: #171b23; color: #eff2fa; font-size: 14px; }
QLabel#brand { color: #b8c8ff; font-size: 12px; font-weight: 700; letter-spacing: 2px; }
QLabel#state { color: #c1cadb; font-size: 13px; font-weight: 600; }
QLabel#state[live=true] { color: #83e6c0; }
QLabel#heading { font-size: 25px; font-weight: 650; }
QLabel#body { color: #c1cadb; }
QLabel#identity { color: #ecf1ff; font-weight: 600; }
QLabel#reply { background: #232a37; border-radius: 8px; padding: 12px; }
QLineEdit, QPushButton { border-radius: 7px; min-height: 36px; padding: 1px 14px; }
QLineEdit { background: #10141b; border: 1px solid #435066; selection-background-color: #466193; }
QPushButton { color: #f4f6fc; background: #2c3648; font-weight: 600; border: 1px solid #44516a; }
QPushButton:hover { background: #394760; }
QPushButton#primary { background: #b7caff; color: #16213c; border-color: #b7caff; }
QPushButton#primary:hover { background: #d4e0ff; }
QPushButton#stop { color: #ffc0ba; border-color: #814946; background: #3a262a; }
QPushButton#stop:hover { background: #60343b; }
QPushButton:disabled, QPushButton#primary:disabled { background: #272d39; color: #949daf; border-color: #343e50; }
QPushButton:focus, QPushButton#primary:focus, QPushButton#stop:focus, QLineEdit:focus { border: 2px solid #85f0ca; }
QCheckBox { spacing: 9px; padding: 4px 0; }
QCheckBox:focus { color: #85f0ca; }
QCheckBox::indicator { width: 17px; height: 17px; }
QCheckBox::indicator:unchecked { border: 1px solid #a2b4d2; background: #111822; border-radius: 4px; }
QCheckBox::indicator:checked { background: #b7caff; border: 2px solid #e0e9ff; border-radius: 4px; }
QLabel#preview { background: #10141b; border-radius: 7px; padding: 5px; }
"""


def identity(pid: int) -> tuple[str, int]:
    # comm can include spaces and parentheses. Field 22 pins the process lifetime.
    stat = Path(f"/proc/{pid}/stat").read_bytes()
    name, tail = stat.rsplit(b")", 1)
    return name.split(b"(", 1)[1].decode(errors="replace"), int(tail.split()[19])


def label(text: str, kind: str) -> QLabel:
    view = QLabel(text)
    view.setTextFormat(Qt.TextFormat.PlainText)
    view.setObjectName(kind)
    view.setWordWrap(True)
    return view


class Panel(QWidget):
    def __init__(self, client: str, pid: int, port: int):
        super().__init__()
        self.client, self.pid, self.port = client, pid, port
        name, self.ticks = identity(pid)
        self.worker: QProcess | None = None
        self.frames = 0
        self.busy = False
        self.setWindowTitle("Freefall · Window preview")
        self.setStyleSheet(STYLE)
        self.setMinimumWidth(420)
        self.resize(480, 380)
        root = QVBoxLayout(self)
        root.setContentsMargins(24, 22, 24, 22)
        root.setSpacing(13)
        header = QHBoxLayout()
        header.addWidget(label("FREEFALL", "brand"))
        header.addStretch()
        self.status = label("Ready", "state")
        header.addWidget(self.status)
        root.addLayout(header)
        root.addWidget(label("Window preview", "heading"))
        root.addWidget(label(f"{name}  ·  PID {pid}      /      Dry run", "identity"))
        self.disclosure = label(
            "Choose this app’s window in the system picker. The portal can’t verify which app owns it. "
            f"Once you confirm, Freefall sends window images and questions to the brain on 127.0.0.1:{port}. "
            "Its configured provider may also receive them.",
            "body",
        )
        root.addWidget(self.disclosure)
        self.thumb = label("", "preview")
        self.thumb.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.thumb.setAccessibleName("Local window preview")
        root.addWidget(self.thumb)
        self.notice = label("", "reply")
        root.addWidget(self.notice)
        self.consent = QCheckBox("This is the right window. Share for up to five minutes.")
        root.addWidget(self.consent)
        ask = QHBoxLayout()
        self.question = QLineEdit()
        self.question.setPlaceholderText("Ask about this window")
        self.question.setAccessibleName("Ask about this window")
        self.question.setMaxLength(800)
        self.send = QPushButton("Ask")
        ask.addWidget(self.question, 1)
        ask.addWidget(self.send)
        root.addLayout(ask)
        controls = QHBoxLayout()
        root.addStretch()
        root.addLayout(controls)
        self.cancel = QPushButton("Cancel")
        self.primary = QPushButton("Share window")
        self.primary.setObjectName("primary")
        controls.addWidget(self.cancel)
        controls.addStretch()
        controls.addWidget(self.primary)
        self.consent.toggled.connect(self.primary.setEnabled)
        self.primary.clicked.connect(self.activate)
        self.cancel.clicked.connect(self.stop)
        self.question.textChanged.connect(self.update_send)
        self.question.returnPressed.connect(self.ask)
        self.send.clicked.connect(self.ask)
        self.escape = QShortcut(QKeySequence("Esc"), self)
        self.escape.activated.connect(self.stop)
        self.timer = QTimer(self)
        self.timer.setSingleShot(True)
        self.timer.timeout.connect(self.expire)
        self.idle("Ready", "Review the window here before sharing. Freefall won’t click or type.")

    def state(self, text: str, live: bool = False):
        self.status.setText(text)
        self.status.setProperty("live", live)
        self.status.style().polish(self.status)

    def idle(self, state: str, message: str):
        self.timer.stop()
        self.busy = False
        self.state(state)
        self.notice.setText(message)
        self.disclosure.show()
        self.consent.setChecked(False)
        self.consent.hide()
        self.thumb.clear()
        self.thumb.hide()
        self.preview_bytes = 0
        self.question.clear()
        self.question.hide()
        self.send.hide()
        self.primary.setText("Choose again" if state == "Paused" else "Choose window")
        self.primary.setEnabled(True)
        self.cancel.setText("Stop" if state == "Paused" else "Cancel")
        self.cancel.setObjectName("stop" if state == "Paused" else "cancel")
        self.cancel.style().polish(self.cancel)

    def activate(self):
        if self.worker is not None:
            if self.frames:
                if self.end_share():
                    self.idle("Paused", "Sharing ended. Choose a window to begin a fresh session.")
            elif self.consent.isChecked() and self.thumb.isVisible():
                self.consent.hide()
                self.thumb.clear()
                self.thumb.hide()
                self.primary.setEnabled(False)
                self.primary.setText("Pause")
                self.state("Connecting")
                self.notice.setText("Starting a private session…")
                self.timer.start(300_000)
                self.worker.write(b"share\n")
            return
        try:
            same = identity(self.pid)[1] == self.ticks
        except (OSError, ValueError, IndexError):
            same = False
        if not same:
            self.idle("App unavailable", "The selected app exited or restarted. Open a new preview.")
            return
        self.frames = 0
        self.consent.hide()
        self.primary.setEnabled(False)
        self.primary.setText("Share window")
        self.cancel.setText("Stop")
        self.cancel.setObjectName("stop")
        self.cancel.style().polish(self.cancel)
        self.state("Choosing")
        self.notice.setText("Choose the matching window or cancel in the picker.")
        self.worker = worker = QProcess(self)
        worker.setProgram(self.client)
        worker.setArguments(["--preview-window", str(self.pid), str(self.ticks), str(self.port)])
        worker.started.connect(lambda: worker.write(b"pick\n"))
        worker.readyReadStandardOutput.connect(lambda: self.receive(worker))
        worker.finished.connect(lambda *_: self.ended(worker))
        worker.errorOccurred.connect(lambda error: self.ended(worker) if error == QProcess.FailedToStart else None)
        self.timer.start(150_000)
        worker.start()

    def receive(self, worker: QProcess):
        while self.worker is worker:
            if self.preview_bytes:
                if worker.bytesAvailable() < self.preview_bytes:
                    return
                image = QPixmap()
                if not image.loadFromData(worker.read(self.preview_bytes), "JPEG"):
                    self.stop()
                    return
                self.preview_bytes = 0
                self.thumb.setPixmap(image.scaled(360, 148, Qt.KeepAspectRatio, Qt.SmoothTransformation))
                self.thumb.show()
                self.consent.show()
                self.timer.start(60_000)
                self.state("Local preview")
                self.notice.setText("Check the image and app above. Nothing has been sent to the brain.")
                continue
            if not worker.canReadLine():
                return
            line = bytes(worker.readLine()).decode(errors="replace").strip()
            event, _, value = line.partition(" ")
            if event == "preview" and value.isdecimal() and 0 < int(value) <= 8 * 1024 * 1024:
                self.preview_bytes = int(value)
            elif event == "frame" and value.isdecimal():
                self.frames = int(value)
                if self.frames == 1:
                    self.primary.setEnabled(True)
                    self.disclosure.hide()
                    self.question.show()
                    self.send.show()
                    self.notice.setText("Only suggestions. Pause or stop to close the share.")
                    self.update_send()
                self.state(f"Sharing  ·  {self.frames} frame{'s' if self.frames != 1 else ''}", True)
            elif event == "reply":
                self.notice.setText(value[:480])
            elif event == "task":
                self.busy = False
                if value == "stopped":
                    self.notice.setText("The brain stopped this request.")
                self.update_send()

    def update_send(self):
        self.send.setEnabled(bool(self.worker and self.frames and not self.busy and self.question.text().strip()))

    def ask(self):
        if not self.worker or not self.send.isEnabled() or not self.frames:
            return
        text = " ".join(self.question.text().splitlines()).strip()
        if text:
            self.busy = True
            self.question.clear()
            self.notice.setText("Waiting for a suggestion…")
            self.worker.write(f"ask {text}\n".encode())

    def ended(self, worker: QProcess):
        if self.worker is not worker:
            return
        self.worker = None
        detail = bytes(worker.readAllStandardError()).lower()
        worker.deleteLater()
        if b"cancelled" in detail:
            self.idle("Cancelled", "The picker closed without sharing a window.")
        elif b"cannot reach the brain" in detail:
            self.idle("Disconnected", "Could not reach the local brain. Check the port before sharing again.")
        else:
            self.idle("Ended", "Sharing has ended. Check the app, portal and local brain before starting again.")

    def end_share(self) -> bool:
        self.timer.stop()
        if self.worker:
            worker = self.worker
            self.worker = None
            worker.kill()
            if worker.state() != QProcess.NotRunning and not worker.waitForFinished(1500):
                self.worker = worker
                self.state("Stopping")
                self.primary.setEnabled(False)
                self.send.setEnabled(False)
                return False
            worker.deleteLater()
        self.question.clear()
        return True

    def expire(self):
        if self.end_share():
            self.idle("Expired", "The time limit was reached. Choose a window to start again.")

    def stop(self):
        if self.worker or self.cancel.text() == "Stop":
            if self.end_share():
                self.idle("Stopped", "Sharing has ended. Starting again requires fresh permission.")
        else:
            self.close()

    def closeEvent(self, event):
        if not self.end_share():
            event.ignore()
        else:
            event.accept()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", default="freefall-linux", help="PipeWire-enabled freefall-linux binary")
    parser.add_argument("--pid", type=int, required=True, help="app process to bind for this preview")
    parser.add_argument("--port", type=int, default=8765, help="local Freefall brain port")
    args = parser.parse_args()
    if args.pid < 1 or not 1 <= args.port <= 65535:
        parser.error("Use a positive app PID and a port between 1 and 65535")
    app = QApplication([])
    try:
        panel = Panel(args.client, args.pid, args.port)
    except (OSError, ValueError, IndexError):
        parser.error("The selected app is unavailable")
    panel.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
