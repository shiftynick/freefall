"""Read a private Chromium page and optionally write reviewed excerpts in Writer."""

import asyncio
import html
import json
import os
from contextlib import AsyncExitStack, asynccontextmanager
from pathlib import Path

if (
    Path(__file__) != Path("/lab/notes.py")
    or os.getenv("OFALL_NOTES") != "1"
    or os.getenv("OFALL_WORKSPACE") != "1"
    or os.getenv("HOME") != "/fixture"
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

# Importing tasks checks the lab, private bus, Wayland and device guards.
from tasks import snapshot  # noqa: E402
from model import local_server, wait_ready  # noqa: E402
from notes_plan import classify, plan  # noqa: E402

PAGE = Path("/tmp/brief.html")
TITLE = "Freefall meeting notes"
HEADINGS = {"actions": "Action items", "decisions": "Decisions", "brief": "Meeting brief"}


def validate(request):
    if (
        request.keys() != {"op", "text", "apps", "lines"}
        or request["op"] != "plan"
        or not isinstance(request["text"], str)
        or request["apps"] not in (["chromium"], ["chromium", "writer"])
    ):
        raise ValueError("Select Chromium to read the meeting notes.")
    lines = request["lines"]
    if (
        not isinstance(lines, list)
        or not 1 <= len(lines) <= 6
        or any(not isinstance(s, str) or not 1 <= len(s) <= 96 or not s.isprintable() or s.strip() != s for s in lines)
    ):
        raise ValueError("Use 1–6 lines of plain text with up to 96 characters each.")


def render(lines):
    # Local, static, inert HTML. Chromium exposes each full numbered label
    # as one accessible element, even when the visible text wraps.
    rows = []
    for index, text in enumerate(lines, 1):
        name = f"Note {index}. {html.escape(text)}"
        rows.append(f'<button type="button" aria-label="{name}">{name}</button>')
    with PAGE.open("x") as page:
        page.write(
            '<!doctype html><meta charset="utf-8">'
            """<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">"""
            f"<title>{TITLE}</title>"
            "<style>body{margin:10px;font:14px sans-serif;background:#f5f5f7;color:#24242b}"
            "button{display:block;width:100%;margin:5px 0;padding:6px;text-align:left;font:inherit;"
            "border:1px solid #ccc;border-radius:6px;background:white;white-space:pre-wrap;overflow-wrap:anywhere}"
            "</style><strong>Meeting notes</strong>" + "".join(rows)
        )


@asynccontextmanager
async def child(*args, pipe=False, **env):
    proc = await asyncio.create_subprocess_exec(
        *args,
        env=dict(os.environ, **env),
        stdin=asyncio.subprocess.PIPE if pipe else asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE if pipe else asyncio.subprocess.DEVNULL,
    )
    try:
        yield proc
    finally:
        if proc.returncode is None:
            if pipe:
                proc.stdin.close()
            else:
                proc.terminate()
            try:
                async with asyncio.timeout(3):
                    await proc.wait()
            except TimeoutError:
                proc.kill()
                await proc.wait()


async def writer_request(writer, event, **request):
    async with asyncio.timeout(20):
        if request:
            writer.stdin.write(json.dumps(request).encode() + b"\n")
            await writer.stdin.drain()
        line = await writer.stdout.readline()
        if not line:
            raise ValueError("The private Writer session ended.")
        reply = json.loads(line)
        if reply["event"] != event:
            raise ValueError(reply.get("message", "Writer did not confirm the request."))
        return reply


async def browser_window(browser):
    async with asyncio.timeout(10):
        while browser.returncode is None:
            proc = await asyncio.create_subprocess_exec(
                "hyprctl", "-j", "clients", stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE
            )
            data, _ = await proc.communicate()
            windows = [w for w in json.loads(data) if w["pid"] == browser.pid]
            if len(windows) == 1 and windows[0]["title"] == TITLE and windows[0]["visible"]:
                ticks = int(Path(f"/proc/{browser.pid}/stat").read_text().rsplit(")", 1)[1].split()[19])
                return dict(pid=browser.pid, ticks=ticks, id=windows[0]["stableId"])
            await asyncio.sleep(0.1)
    raise ValueError("The isolated browser closed before the notes loaded.")


async def process(hub, task, source, writer, review, emit):
    async with asyncio.timeout(15):
        while not hub.sessions:
            await asyncio.sleep(0.04)
    (app,) = hub.sessions
    if app.target_app != "chromium" or not app.private_capture or app.mode != "background":
        raise ValueError("Expected a private Chromium session.")
    table = await snapshot(app)
    titles = [e["title"] for e in table.elements.values() if e["role"] == "button"]
    if titles != [f"Note {i}. {line}" for i, line in enumerate(source, 1)]:
        raise ValueError("The browser did not show the exact notes you provided.")
    lines = [title.split(". ", 1)[1] for title in titles]

    async def verify():
        previous = table.frame_seq
        async with asyncio.timeout(6):
            while True:
                if hub.sessions != {app} or app.elements.latest is not table:
                    raise ValueError("The shared meeting page changed.")
                if table.frame_seq > previous:
                    break
                await asyncio.sleep(0.03)
        if (
            Path("/tmp/workspace-stop").exists()
            or Path("/tmp/stop-shortcut").exists()
            or not Path("/tmp/activity-ready").is_file()
        ):
            raise ValueError("The workspace was stopped.")

    emit("status", message=f"Reading {len(lines)} notes from Chromium with the local model…")
    labels = await classify(lines)
    await verify()
    heading = HEADINGS[task.kind]
    include = {"actions": {"action"}, "decisions": {"decision"}, "brief": {"action", "decision"}}[task.kind]
    selected = [i for i, label in enumerate(labels) if label in include]
    if not task.write:
        return dict(heading=heading, lines=[lines[i] for i in selected], written=False, message="Read-only result.")
    await writer_request(writer, "blank", op="check")
    selected = await review.ask(heading=heading, lines=lines, selected=selected)
    approved = [lines[i] for i in selected]
    emit("status", message="Checking the page and blank document before writing…")
    await writer_request(writer, "blank", op="check")
    await verify()
    document = [heading, *approved]
    reply = await writer_request(writer, "written", op="write", lines=document)
    if reply["lines"] != document:
        raise ValueError("The saved document differs from the approved text.")
    await verify()
    return dict(heading=heading, lines=approved, written=True, message="Verified the temporary Writer document.")


async def run_notes(request, review, emit, private_session):
    validate(request)
    emit("status", message="Checking your meeting request locally…")
    with local_server(tasks=True) as server:
        await wait_ready(server)
        task = await plan(request["text"])
        if task.write and "writer" not in request["apps"]:
            raise ValueError("Select LibreOffice Writer to draft a document.")
        source = request["lines"]
        if Path("/tmp/notes-profile").exists():
            raise ValueError("Chromium requires an unused temporary profile.")
        render(source)
        emit("status", message="Opening Chromium with a fresh temporary profile…")
        async with AsyncExitStack() as stack:
            browser = await stack.enter_async_context(
                child(
                    "chromium",
                    "--ozone-platform=wayland",
                    "--force-renderer-accessibility=complete",
                    "--disable-gpu",
                    "--user-data-dir=/tmp/notes-profile",
                    "--disable-background-networking",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--app=file:///tmp/brief.html",
                    ACCESSIBILITY_ENABLED="1",
                )
            )
            binding = await browser_window(browser)
            Path("/tmp/browser.json").write_text(json.dumps({"pid": browser.pid}))
            Path("/tmp/fixture-pids").write_text(f"{browser.pid}\n")
            writer = None
            if task.write:
                emit("status", message="Opening a blank document in a private Writer profile…")
                writer = await stack.enter_async_context(child("/usr/bin/python3", "/lab/writer.py", pipe=True))
                await writer_request(writer, "ready")
            # A third window holds focus throughout capture and writing.
            await stack.enter_async_context(
                child("python3", "/opt/gtk_fixture.py", os.environ["FREEFALL_OTHER_STATUS"], "--name", "freefall-other")
            )
            async with asyncio.timeout(6):
                while not Path(os.environ["FREEFALL_OTHER_STATUS"]).is_file():
                    await asyncio.sleep(0.05)
            emit("status", message="Verifying the private Chromium window…")
            return await private_session(
                {"chromium": binding},
                lambda hub: process(hub, task, source, writer, review, emit),
                note_count=len(source),
            )
