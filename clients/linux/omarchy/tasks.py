"""Route disposable GTK tickets to Qt drafts using two private Freefall sessions."""

import asyncio
import os
import re
from pathlib import Path

if (
    Path(__file__) != Path("/lab/tasks.py")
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

from model import URL, local_server, wait_ready  # noqa: E402
from routing import Triage  # noqa: E402
from websockets.asyncio.server import serve  # noqa: E402

from freefall.config import Config  # noqa: E402
from freefall.providers._http import aclose_all  # noqa: E402
from freefall.server import Hub  # noqa: E402


def control(table, role, title):
    (n,) = (
        i
        for i, el in table.elements.items()
        if el["role"] == role and el.get("title") == title and el.get("enabled", True)
    )
    return n


async def snapshot(session, *, after=None):
    # Wait for the client to send a matching portal frame and accessibility
    # table. A successful command acknowledgement alone never advances a task.
    async with asyncio.timeout(6):
        while True:
            frame = session.ring.newest()
            table = session.elements.latest
            if (
                frame
                and table
                and table.frame_seq == frame.seq
                and table.fits(frame.width, frame.height)
                and not table.truncated
                and table is not after
            ):
                return table
            await asyncio.sleep(0.03)


async def act(session, table, line):
    if session.elements.latest is not table:
        raise ValueError("Interface changed before the action")
    result = await session.call("act", lines=[line])
    if len(result) != 1 or not result[0].endswith(" (ok)"):
        raise RuntimeError(f"Freefall refused the action: {result}")
    return await snapshot(session, after=table)


def labels(table):
    return [e["title"] for e in table.elements.values() if e["role"] == "text" and e.get("title")]


async def route(hub):
    async with asyncio.timeout(12):
        while len(hub.sessions) < 2:
            await asyncio.sleep(0.05)
    apps = {s.target_app: s for s in hub.sessions if s.mode == "background" and s.private_capture}
    inbox, drafts = apps["inbox"], apps["drafts"]
    model = Triage()
    source = await snapshot(inbox)
    form = await snapshot(drafts)
    seen = set()
    for index in range(4):
        number_label, message = labels(source)
        match = re.fullmatch(r"Ticket ([0-9]{4})", number_label)
        if not match or match[1] in seen:
            raise ValueError("Invalid or repeated inbox item")
        # The ID comes directly from the source widget. No model output is typed.
        number = match[1]
        seen.add(number)
        department = await model.classify(message)
        if source is not inbox.elements.latest:
            raise ValueError("Inbox changed during inference")
        field = control(form, "field", "Ticket number")
        control(form, "button", department)
        if form.get(field).get("value"):
            raise ValueError("Refusing to overwrite an existing draft")
        form = await act(drafts, form, f'type #{field} "{number}"')
        if source is not inbox.elements.latest:
            raise ValueError("Inbox changed before saving")
        if form.get(control(form, "field", "Ticket number")).get("value") != number:
            raise ValueError("Ticket number did not reach the intended field")
        button = control(form, "button", department)
        form = await act(drafts, form, f"press #{button}")
        if f"Draft {number} {department}" not in labels(form):
            raise ValueError("Draft did not appear in the target app")
        print(f"Qwen · ticket {number} drafted in {department}", flush=True)
        if index < 3:
            advance = control(source, "button", "Next ticket")
            source = await act(inbox, source, f"press #{advance}")
    Path("/tmp/tasks-complete").touch()


async def run(server):
    await wait_ready(server)
    cfg = Config(
        provider="openai-compatible:triage",
        base_urls={"openai-compatible": f"{URL}/v1"},
        decider="local",
        data_dir="/tmp/brain",
        app_notes=False,
    )
    hub = Hub(cfg)
    async with serve(hub.websocket, "127.0.0.1", 0, origins=[None], max_size=8 << 20) as listener:
        port = listener.sockets[0].getsockname()[1]
        client = await asyncio.create_subprocess_exec(
            "/opt/omarchy_tasks",
            "--ignored",
            "--exact",
            "triage",
            "--nocapture",
            env={**os.environ, "OFALL_TASK_PORT": str(port)},
        )
        try:
            await route(hub)
            if await client.wait() != 0:
                raise RuntimeError("Independent app verification failed")
        finally:
            if client.returncode is None:
                client.kill()
                await client.wait()
            await aclose_all()


if __name__ == "__main__":
    with local_server(tasks=True) as server:
        asyncio.run(asyncio.wait_for(run(server), 70))
