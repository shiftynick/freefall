"""Meeting-specific controls for the native workbench."""

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QFrame,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QPlainTextEdit,
    QVBoxLayout,
    QWidget,
)

from widgets import button, choice, label, row

SAMPLE = (
    "Maya will send the revised budget by Friday.",
    "We chose Berlin for the team retreat.",
    "Liam will book the meeting room tomorrow.",
    "The team agreed to launch in May.",
    "The call ended at noon.",
)
PRESETS = (
    ("Find actions", "Find action items"),
    ("Draft actions", "Draft action items in Writer"),
    ("Draft decisions", "Draft decisions in Writer"),
    ("Draft brief", "Draft a meeting brief in Writer"),
)


class MeetingForm(QWidget):
    def __init__(self, update, start):
        super().__init__()

        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(10)
        layout.addWidget(label("Turn notes into a brief", "title"))
        layout.addWidget(
            label("Freefall opens temporary apps for this task. Your own windows and profiles stay private.")
        )
        apps = row(layout)
        self.apps = {"chromium": choice("Chromium"), "writer": choice("LibreOffice Writer")}
        for item in self.apps.values():
            item.toggled.connect(update)
            apps.addWidget(item, 1)
        source = row(layout)
        source.addWidget(label("Meeting notes", "caption"))
        source.addStretch()
        source.addWidget(button("Use sample", "link", self.sample))
        source.addWidget(button("Clear", "link", self.clear))
        self.notes = QPlainTextEdit()
        self.notes.setAccessibleName("Meeting notes")
        self.notes.setPlaceholderText("Enter up to six short notes, one per line")
        self.notes.setMinimumHeight(128)
        self.notes.textChanged.connect(update)
        layout.addWidget(self.notes, 1)
        self.limit = label("", "foot")
        layout.addWidget(self.limit)
        layout.addSpacing(4)
        layout.addWidget(label("Task", "caption"))
        self.task = QLineEdit()
        self.task.setAccessibleName("Meeting task")
        self.task.setPlaceholderText("Choose an example or type a meeting task")
        self.task.returnPressed.connect(start)
        self.task.textChanged.connect(update)
        layout.addWidget(self.task)
        presets = row(layout)
        self.examples = []
        for name, instruction in PRESETS:
            item = button(name, "preset")
            item.clicked.connect(lambda _, text=instruction: self.fill(text))
            presets.addWidget(item)
            self.examples.append(item)
        self.sample()
        self.fill(PRESETS[-1][1])

    def sample(self):
        self.notes.setPlainText("\n".join(SAMPLE))

    def clear(self):
        self.notes.clear()
        self.notes.setFocus()

    def fill(self, text):
        self.task.setText(text)
        self.apps["chromium"].setChecked(True)
        self.apps["writer"].setChecked("Writer" in text)

    def request(self):
        return dict(
            op="plan",
            apps=[name for name, button in self.apps.items() if button.isChecked()],
            text=self.task.text().strip(),
            lines=[s.strip() for s in self.notes.toPlainText().split("\n") if s.strip()],
        )

    def validate(self):
        request = self.request()
        lines = request["lines"]
        self.limit.setText(f"{len(lines)} of 6 notes   ·   Up to 96 characters per line")
        if not 1 <= len(lines) <= 6:
            return "Enter one to six notes."
        if any(len(line) > 96 or not line.isprintable() for line in lines):
            return "Use up to 96 printable characters per line."
        if "chromium" not in request["apps"]:
            return "Select Chromium to read your notes."
        if not 1 <= len(request["text"]) <= 120:
            return "Enter a short meeting request."
        return ""


class MeetingReview(QFrame):
    def __init__(self, update):
        super().__init__()

        self.setObjectName("sheet")
        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 16, 16, 16)
        self.heading = label("", "ticket")
        self.items = QListWidget()
        self.items.setAccessibleName("Lines to write")
        self.items.setWordWrap(True)
        self.items.setTextElideMode(Qt.ElideNone)
        self.items.setMinimumHeight(235)
        self.items.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.items.itemChanged.connect(update)
        layout.addWidget(self.heading)
        layout.addWidget(self.items)

    def show_candidates(self, data):
        self.heading.setText(data["heading"])
        self.items.clear()
        for i, line in enumerate(data["lines"]):
            item = QListWidgetItem(line)
            item.setFlags(Qt.ItemIsEnabled | Qt.ItemIsUserCheckable | Qt.ItemIsSelectable)
            item.setCheckState(Qt.Checked if i in data["selected"] else Qt.Unchecked)
            self.items.addItem(item)
        self.show()

    def selected(self):
        return [i for i in range(self.items.count()) if self.items.item(i).checkState() == Qt.Checked]
