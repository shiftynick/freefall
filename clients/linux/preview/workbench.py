"""Native controls for one disposable Freefall desktop per task."""

import json
import re
from pathlib import Path

from PySide6.QtCore import QProcess, Qt, QTimer
from PySide6.QtGui import QIcon, QKeySequence, QPixmap, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QProgressBar,
    QPushButton,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

HERE = Path(__file__).resolve().parent
EXAMPLES = (
    ("Classify the current ticket", ("inbox",)),
    ("Draft the next 2 tickets", ("inbox", "drafts")),
    ("Draft ticket 4821 in Billing", ("drafts",)),
)
DEPARTMENTS = ("Billing", "Shipping")


def label(text, style="hint"):
    item = QLabel()
    item.setTextFormat(Qt.PlainText)
    item.setWordWrap(True)
    item.setObjectName(style)
    item.setText(text)
    return item


def button(text, style, action=None):
    item = QPushButton(text)
    item.setObjectName(style)
    item.setCursor(Qt.PointingHandCursor)
    if action:
        item.clicked.connect(action)
    return item


def choice(text):
    item = button(text, "choice")
    item.setCheckable(True)
    item.setAccessibleName(text)
    item.toggled.connect(lambda on: item.setText(("✓   " if on else "") + text))
    return item


def row(layout):
    line = QHBoxLayout()
    line.setSpacing(10)
    layout.addLayout(line)
    return line


class Workbench(QWidget):
    def __init__(self, command, logo):
        super().__init__()
        self.command = command
        self.worker = None
        self.pending = None
        self.state = "ready"
        self.setWindowTitle("Freefall · Isolated workspace")
        self.setObjectName("window")
        self.setStyleSheet((HERE / "workbench.qss").read_text())
        self.setMinimumWidth(480)
        self.resize(550, 550)
        root = QVBoxLayout(self)
        root.setContentsMargins(28, 24, 28, 24)
        root.setSpacing(18)
        header = row(root)
        mark = QLabel()
        mark.setAccessibleName("Freefall")
        brand = QPixmap(str(logo))
        mark.setPixmap(brand.scaledToHeight(32, Qt.SmoothTransformation))
        self.setWindowIcon(QIcon(brand.copy(0, 0, brand.height(), brand.height())))
        header.addWidget(mark)
        header.addStretch()
        header.addWidget(label("●   Offline lab", "badge"))
        rule = QFrame()
        rule.setObjectName("rule")
        root.addWidget(rule)
        self.stack = QStackedWidget()
        root.addWidget(self.stack, 1)
        self.compose = self.page()
        self.compose.addWidget(label("What should Freefall do?", "title"))
        self.compose.addWidget(
            label("Choose which demo apps to share with the local worker. Your own windows stay outside this session.")
        )
        self.compose.addSpacing(5)
        self.apps = {"inbox": choice("Support inbox"), "drafts": choice("Local drafts")}
        targets = row(self.compose)
        for item in self.apps.values():
            item.toggled.connect(self.update_start)
            targets.addWidget(item, 1)
        self.task = QLineEdit()
        self.task.setPlaceholderText("Describe a task or choose an example below")
        self.task.setAccessibleName("Task")
        self.task.textChanged.connect(self.update_start)
        self.task.returnPressed.connect(self.start)
        self.compose.addWidget(self.task)
        self.compose.addSpacing(6)
        self.compose.addWidget(label("Try a task", "caption"))
        self.examples = []
        for prompt, apps in EXAMPLES:
            sample = button("↗    " + prompt, "example")
            sample.clicked.connect(lambda _, p=prompt, a=apps: self.fill(p, a))
            self.compose.addWidget(sample)
            self.examples.append(sample)
        self.compose.addStretch()
        self.active = self.page()
        self.heading = label("", "title")
        self.active.addWidget(self.heading)
        self.description = label("")
        self.active.addWidget(self.description)
        self.progress = QProgressBar()
        self.progress.setAccessibleName("Verified drafts")
        self.progress.setTextVisible(False)
        self.active.addWidget(self.progress)
        self.sheet = QFrame()
        self.sheet.setObjectName("sheet")
        panel = QVBoxLayout(self.sheet)
        panel.setContentsMargins(18, 16, 18, 18)
        panel.setSpacing(10)
        self.ticket = label("", "ticket")
        self.quote = label("", "quote")
        panel.addWidget(self.ticket)
        panel.addWidget(self.quote)
        self.suggestion = label("", "accent")
        panel.addWidget(self.suggestion)
        self.team = QButtonGroup(self)
        self.teams = {}
        teams = row(panel)
        for name in DEPARTMENTS:
            item = choice(name)
            self.team.addButton(item)
            self.teams[name] = item
            teams.addWidget(item, 1)
        self.active.addWidget(self.sheet)
        self.status = label("")
        self.active.addWidget(self.status)
        self.history = label("", "caption")
        self.active.addWidget(self.history)
        self.result = QFrame()
        self.result.setObjectName("sheet")
        summary = QVBoxLayout(self.result)
        summary.setContentsMargins(18, 16, 18, 18)
        summary.setSpacing(10)
        self.result_title = label("", "accent")
        self.result_body = label("", "quote")
        summary.addWidget(self.result_title)
        summary.addWidget(self.result_body)
        self.active.addWidget(self.result)
        self.active.addStretch()
        footer = row(root)
        self.stop = button("Stop", "stop", self.cancel)
        self.foot = label("", "foot")
        self.primary = button("", "primary", self.activate)
        footer.addWidget(self.stop)
        footer.addWidget(self.foot, 1)
        footer.addWidget(self.primary)
        self.escape = QShortcut(QKeySequence("Esc"), self)
        self.escape.activated.connect(self.cancel)
        self.countdown = QTimer(self)
        self.countdown.setInterval(1000)
        self.countdown.timeout.connect(self.tick)
        self.ready()

    def page(self):
        page = QWidget()
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(10)
        self.stack.addWidget(page)
        return layout

    def ready(self):
        self.state = "ready"
        self.stack.setCurrentIndex(0)
        self.primary.setText("Plan task")
        self.primary.show()
        self.stop.hide()
        self.update_start()
        self.task.setFocus()

    def update_start(self):
        if self.state != "ready":
            return
        picked = any(b.isChecked() for b in self.apps.values())
        text = self.task.text().strip()
        self.primary.setEnabled(picked and 0 < len(text) <= 120)
        if len(text) > 120:
            self.foot.setText("Keep the instruction to 120 characters.")
        elif not picked:
            self.foot.setText("Select an app to get started.")
        elif self.apps["drafts"].isChecked():
            self.foot.setText("Each draft needs your approval.")
        else:
            self.foot.setText("Inbox only · Read-only")

    def fill(self, prompt, apps):
        for name, item in self.apps.items():
            item.setChecked(name in apps)
        self.task.setText(prompt)
        self.task.setFocus()

    def activate(self):
        if self.state == "ready":
            self.start()
        elif self.state == "review":
            self.approve()
        elif not self.worker:
            if self.state == "done":
                self.fill("", ())
            self.ready()

    def send(self, **msg):
        if self.worker:
            self.worker.write(json.dumps(msg).encode() + b"\n")

    def start(self):
        if self.worker or self.state != "ready" or not self.primary.isEnabled():
            return
        text = self.task.text().strip()
        self.plan = dict(op="plan", text=text, apps=[name for name, b in self.apps.items() if b.isChecked()])
        self.stack.setCurrentIndex(1)
        self.description.setText(text)
        self.heading.setText("Preparing your task")
        self.progress.setRange(0, 0)
        self.progress.show()
        self.sheet.hide()
        self.result.hide()
        self.status.setText("Starting a disposable desktop and checking the local model…")
        self.foot.setText("Esc to stop")
        self.primary.hide()
        self.stop.setText("Stop")
        self.stop.setEnabled(True)
        self.stop.show()
        self.history.clear()
        self.rows = []
        self.pending = self.terminal = self.expected = self.report = None
        self.state = "starting"
        self.worker = job = QProcess(self)
        job.setProgram(self.command[0])
        job.setArguments(self.command[1:])
        job.readyReadStandardOutput.connect(lambda: self.receive(job))
        job.readyReadStandardError.connect(lambda: job.readAllStandardError())
        job.finished.connect(lambda *_: self.finished(job))
        job.errorOccurred.connect(lambda e: self.finished(job) if e == QProcess.FailedToStart else None)
        job.start()

    def receive(self, job):
        while self.worker is job and job.canReadLine():
            data = bytes(job.readLine())
            if not data.startswith(b"OFALL ") or self.state == "stopping":
                continue
            try:
                self.event_data(json.loads(data[6:]))
            except (ValueError, KeyError, TypeError, AttributeError):
                self.cancel("Invalid worker response. The task was stopped.")

    def event_data(self, data):
        event = data["event"]
        if event in ("error", "stopped", "done"):
            if event == "done":
                if self.state != "running" or self.pending or self.expected:
                    raise ValueError
                if self.rows:
                    if len(self.rows) != self.progress.maximum():
                        raise ValueError
                    self.report = (data["message"], "\n".join(self.rows))
                else:
                    self.report = (f"Ticket {data['number']}   ·   {data['department']}", data["ticket"])
            self.terminal = (event, data["message"])
            self.countdown.stop()
            self.primary.hide()
            self.state = "closing"
        elif event == "status":
            if self.state == "starting":
                self.send(**self.plan)
                self.state = "running"
            if self.state == "running":
                self.status.setText(data["message"])
        elif event == "review":
            number, dept, index, count = (data[k] for k in ("number", "department", "index", "count"))
            if (
                self.state != "running"
                or self.expected
                or not re.fullmatch(r"[0-9]{4}", number)
                or dept not in DEPARTMENTS
                or not data["token"]
                or index != len(self.rows) + 1
                or not 1 <= index <= count <= 4
            ):
                raise ValueError
            self.state = "review"
            self.pending = data
            self.heading.setText(f"Review draft {index} of {count}")
            self.ticket.setText(f"Ticket {number}")
            self.quote.setText(data["message"])
            self.teams[dept].setChecked(True)
            self.suggestion.setText(f"Proposed department  ·  {dept}")
            self.sheet.show()
            self.progress.setRange(0, count)
            self.progress.setValue(index - 1)
            self.status.setText("Check the department before saving. Drafts only exist in this temporary session.")
            self.stop.setText("Decline")
            self.primary.setText("Approve draft")
            self.primary.setEnabled(True)
            self.primary.show()
            self.stop.setFocus()
            self.seconds = data["seconds"]
            self.foot.setText(f"Expires in {self.seconds}s")
            self.countdown.start()
        elif event == "saved":
            if self.expected != (data["number"], data["department"], data["index"], data["count"]):
                raise ValueError
            self.expected = None
            self.rows.append(f"✓   Ticket {data['number']}    ·    {data['department']}")
            self.history.setText("\n".join(self.rows))
            self.progress.setValue(len(self.rows))
            self.heading.setText("Preparing the next draft" if data["index"] < data["count"] else "Finishing up")
            self.status.setText(
                "Checking the next ticket…" if data["index"] < data["count"] else "Verifying the saved drafts…"
            )
        else:
            raise ValueError

    def tick(self):
        self.seconds -= 1
        self.foot.setText(f"Expires in {self.seconds}s")
        if self.seconds <= 0:
            self.cancel("Approval expired. Start a fresh task to continue.")

    def approve(self):
        if self.state != "review" or not self.pending:
            return
        self.countdown.stop()
        item, self.pending = self.pending, None
        dept = next(k for k, b in self.teams.items() if b.isChecked())
        self.expected = (item["number"], dept, item["index"], item["count"])
        self.state = "running"
        self.heading.setText("Saving draft")
        self.sheet.hide()
        self.primary.hide()
        self.stop.setText("Stop")
        self.foot.setText("Esc to stop")
        self.status.setText(f"Saving ticket {item['number']} in {dept} and checking the result…")
        self.send(op="approve", token=item["token"], department=dept)

    def cancel(self, reason=None):
        if not self.worker or self.state in ("stopping", "closing"):
            return
        self.countdown.stop()
        self.terminal = ("stopped", reason or ("Draft declined." if self.pending else "Task stopped."))
        self.state = "stopping"
        self.pending = None
        self.primary.hide()
        self.stop.setEnabled(False)
        self.sheet.hide()
        self.status.setText("Closing the isolated session…")
        job = self.worker
        self.send(op="stop")
        job.closeWriteChannel()
        QTimer.singleShot(1800, lambda: job.kill() if self.worker is job else None)

    def finished(self, job):
        if self.worker is not job:
            return
        self.receive(job)
        self.worker = None
        self.countdown.stop()
        self.pending = self.expected = None
        self.state, detail = self.terminal or (
            "error",
            "The worker exited. Check the lab prerequisites and local model cache.",
        )
        if self.state == "done" and (job.exitStatus() != QProcess.NormalExit or job.exitCode() != 0):
            self.state, detail = "error", "The worker did not exit cleanly."
        job.deleteLater()
        self.progress.hide()
        self.sheet.hide()
        self.stop.hide()
        self.heading.setText(
            {"done": "Task complete", "stopped": "Task stopped", "error": "Couldn’t finish the task"}[self.state]
        )
        if self.state == "done":
            self.result_title.setText(self.report[0])
            self.result_body.setText(self.report[1])
            self.history.clear()
            self.result.show()
            detail = "The temporary drafts have been discarded." if self.rows else "Read-only · No drafts created."
        self.status.setText(detail)
        self.primary.setText("New task" if self.state == "done" else "Edit task")
        self.primary.setEnabled(True)
        self.primary.show()
        self.foot.setText("Temporary session closed.")
        self.primary.setFocus()

    def closeEvent(self, event):
        if self.worker:
            job = self.worker
            self.cancel()
            if not job.waitForFinished(1800) and self.worker is job:
                job.kill()
                job.waitForFinished(1000)
        event.accept()


def main():
    root = HERE.parents[2]
    app = QApplication([])
    window = Workbench(
        [str(HERE.parent / "scripts/omarchy-lab.sh"), "workspace"], root / "assets/freefall-logo-dark.png"
    )
    window.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
