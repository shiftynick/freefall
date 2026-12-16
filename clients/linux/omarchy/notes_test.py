"""Exercise the native notes UI against one fresh private desktop per case."""

import json
import os
from pathlib import Path
from xml.etree import ElementTree
from zipfile import ZipFile

if (
    Path(__file__) != Path("/lab/notes_test.py")
    or os.getenv("OFALL_NOTES") != "1"
    or os.getenv("OFALL_NOTES_TEST") not in ("write", "read", "scope", "decline", "replay", "changed", "invalid")
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

# Also enforces all private desktop, session and offscreen toolkit guards.
from workbench_test import QApplication, QTest, Qt, Workbench, click, shares, wait  # noqa: E402

from meeting import SAMPLE  # noqa: E402

OUTPUT = Path("/tmp/brief.odt")


def exercise(window, case):
    window.show()
    QTest.qWait(50)
    assert window.meeting and window.form.isVisible()
    assert shares() == 0 and not Path("/tmp/notes-profile").exists()
    assert not OUTPUT.exists() and window.worker is None
    click(window.ticket_tab)
    assert not window.meeting and window.task.isVisible()
    click(window.notes_tab)
    form = window.form
    form.notes.setPlainText("x" * 97)
    assert not window.primary.isEnabled()
    form.notes.setPlainText("x\n" * 7)
    assert not window.primary.isEnabled()
    form.sample()
    click(form.apps["chromium"])
    assert not window.primary.isEnabled()
    click(form.apps["chromium"])
    if case == "scope":
        click(form.apps["writer"])
        click(window.primary)
        wait(window, "error")
        assert "Select LibreOffice" in window.status.text()
        assert not Path("/tmp/notes-profile").exists() and shares() == 0 and not OUTPUT.exists()
        print("Unselected Writer refused before launching either application", flush=True)
        return
    if case == "read":
        click(form.examples[0])
        assert not form.apps["writer"].isChecked()
        click(form.apps["writer"])
        click(window.primary)
        wait(window, "done")
        assert shares() == 1 and not window.written and not OUTPUT.exists()
        assert window.result_body.text().splitlines() == [SAMPLE[0], SAMPLE[2]]
        print("Read-only Chromium classification matched the two action items", flush=True)
        return

    extra = "Zoë will proofread the <strong>Q&A</strong> chapter."
    form.notes.appendPlainText(extra)
    click(form.examples[3])
    click(window.primary)
    wait(window, "review")
    assert window.review_lines.isVisible() and window.countdown.isActive()
    assert window.pending["lines"] == [*SAMPLE, extra] and shares() == 1
    assert "&lt;strong&gt;Q&amp;A" in Path("/tmp/brief.html").read_text()
    assert window.review_lines.selected()[:4] == [0, 1, 2, 3] and not OUTPUT.exists()
    assert len(list(Path("/tmp").glob("writer-*/user"))) == 1
    print("Verified private Chromium and blank Writer before approval", flush=True)
    if case == "decline":
        click(window.stop)
        wait(window, "stopped")
        assert not OUTPUT.exists()
        print("Declining left no document", flush=True)
        return
    if case == "replay":
        window.send(op="approve", token="expired", selected=[0])
        wait(window, "error")
        assert "repeated approval" in window.status.text() and not OUTPUT.exists()
        print("Rejected a stale approval without writing", flush=True)
        return
    if case == "invalid":
        window.send(op="approve", token=window.pending["token"], selected=[1, 6])
        wait(window, "error")
        assert "Invalid selection" in window.status.text() and not OUTPUT.exists()
        print("Refused an out-of-range line with an otherwise valid approval", flush=True)
        return
    if case == "changed":
        with OUTPUT.open("xb") as existing:
            existing.write(b"another document")
        click(window.primary)
        wait(window, "error")
        assert "unused output path" in window.status.text() and OUTPUT.read_bytes() == b"another document"
        print("Refused to overwrite a new file that appeared during review", flush=True)
        return
    items = window.review_lines.items
    for i in window.review_lines.selected():
        items.setCurrentRow(i)
        QTest.keyClick(items, Qt.Key_Space)
    assert not window.primary.isEnabled() and not OUTPUT.exists()
    for i in (1, 4, 5):
        items.setCurrentRow(i)
        QTest.keyClick(items, Qt.Key_Space)
    assert window.review_lines.selected() == [1, 4, 5] and not OUTPUT.exists()
    click(window.primary)
    wait(window, "done")
    expected = [SAMPLE[1], SAMPLE[4], extra]
    assert window.written and window.result_body.text().splitlines() == expected
    with ZipFile(OUTPUT) as saved:
        tree = ElementTree.fromstring(saved.read("content.xml"))
        for br in tree.findall(".//{*}line-break"):
            br.text = "\n"
        lines = "\n".join("".join(node.itertext()) for node in tree.findall(".//{*}p")).splitlines()
    assert lines == ["Meeting brief", *expected], lines
    pid = json.loads(Path("/tmp/browser.json").read_text())["pid"]
    assert not Path(f"/proc/{pid}").exists()
    assert not list(Path("/tmp").glob("writer-*/user"))
    click(window.primary)
    assert window.meeting and not window.form.notes.toPlainText()
    print("Verified corrected selection, exact Unicode ODT contents and profile cleanup", flush=True)


if __name__ == "__main__":
    app = QApplication([])
    worker = ["/opt/brain/bin/python", "/lab/workspace.py"]
    window = Workbench(worker, "/opt/logo.png", worker)
    try:
        exercise(window, os.environ["OFALL_NOTES_TEST"])
    finally:
        window.close()
