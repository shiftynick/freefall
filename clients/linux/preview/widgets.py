"""Small shared Qt controls for the Freefall workbench."""

from PySide6.QtCore import Qt
from PySide6.QtWidgets import QHBoxLayout, QLabel, QPushButton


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
