"""One bounded, reviewed request from the isolated Qt workspace."""

import asyncio
import json
import os
import re
import secrets
import sys
from pathlib import Path

if Path(__file__) != Path("/lab/workspace.py") or os.getenv("OFALL_WORKSPACE") != "1":
    raise SystemExit("Use the isolated Omarchy workspace launcher")

# Keep inherited subprocess output and Freefall diagnostics off the Qt protocol.
output = os.fdopen(os.dup(1), "w", encoding="utf-8")
os.dup2(2, 1)


def emit(event, **data):
    print("OFALL " + json.dumps(dict(event=event, **data)), file=output, flush=True)


emit("status", message="Starting the local workspace…")

# tasks also checks the private bus, display, device and task lab guards.
from tasks import act, control, labels, snapshot  # noqa: E402
from model import URL, local_server, wait_ready  # noqa: E402
from planner import NEEDED, plan  # noqa: E402
from routing import Triage  # noqa: E402
from websockets.asyncio.server import serve  # noqa: E402

from freefall.config import Config  # noqa: E402
from freefall.providers._http import aclose_all  # noqa: E402
from freefall.server import Hub  # noqa: E402

WINDOWS = {"inbox": ("ofall-inbox", "Support inbox"), "drafts": ("ofall-drafts", "Local drafts")}
DEPARTMENTS = ("Billing", "Shipping")
COMPLETE = Path("/tmp/tasks-complete")
SHARE = Path("/tmp/share-window")
STOP = Path("/tmp/workspace-stop")


class Stopped(Exception):
    pass


async def read(reader):
    line = await reader.readline()
    if not line:
        raise Stopped
    request = json.loads(line)
    if request == {"op": "stop"}:
        raise Stopped
    if not isinstance(request, dict) or not line.endswith(b"\n"):
        raise ValueError("Invalid workspace request")
    return request


class Review:
    """Only a single, currently displayed proposal may be approved."""

    def __init__(self, deadline):
        self.deadline = deadline
        self.pending = None

    async def watch(self, reader):
        try:
            while True:
                reply = await read(reader)
                if (
                    not self.pending
                    or self.pending.done()
                    or reply.get("op") != "approve"
                    or reply.get("token") != self.token
                ):
                    raise ValueError("Invalid, expired or repeated approval")
                if self.line_count:
                    # A selection can only refer to complete lines from the current capture.
                    chosen = reply.get("selected")
                    if (
                        reply.keys() != {"op", "token", "selected"}
                        or not isinstance(chosen, list)
                        or not chosen
                        or any(type(i) is not int or not 0 <= i < self.line_count for i in chosen)
                        or chosen != sorted(set(chosen))
                    ):
                        raise ValueError("Invalid selection of notes")
                    self.pending.set_result(chosen)
                else:
                    if reply.keys() != {"op", "token", "department"} or reply["department"] not in DEPARTMENTS:
                        raise ValueError("Invalid department")
                    self.pending.set_result(reply["department"])
        except Exception:
            # The client checks this at dispatch too, even if an approved
            # command was already in transit when Qt stopped the request.
            STOP.touch()
            raise

    async def ask(self, **proposal):
        loop = asyncio.get_running_loop()
        seconds = min(60, int(self.deadline - loop.time()))
        if seconds <= 0:
            raise TimeoutError
        self.line_count = len(proposal.get("lines", ()))
        self.token = secrets.token_urlsafe(24)
        self.pending = loop.create_future()
        emit("review", token=self.token, seconds=seconds, **proposal)
        try:
            async with asyncio.timeout(seconds):
                return await self.pending
        except TimeoutError:
            raise ValueError(f"Approval expired after {seconds} seconds") from None
        finally:
            self.pending = None


async def guarded(work, monitor):
    """Cancel in-flight work on stop, EOF, protocol errors or premature client exit."""
    job = asyncio.create_task(work)
    watcher = asyncio.create_task(monitor)
    try:
        await asyncio.wait((job, watcher), return_when=asyncio.FIRST_COMPLETED)
        if watcher.done():
            watcher.result()
            raise RuntimeError("The private app client disconnected")
        return job.result()
    finally:
        job.cancel()
        watcher.cancel()
        await asyncio.gather(job, watcher, return_exceptions=True)


def state(name):
    return json.loads(Path(f"/tmp/{name}.json").read_text())


async def bindings(names):
    proc = await asyncio.create_subprocess_exec(
        "hyprctl", "-j", "clients", stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE
    )
    try:
        async with asyncio.timeout(2):
            data, _ = await proc.communicate()
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()
    if proc.returncode:
        raise RuntimeError("Could not verify the selected windows")
    windows = json.loads(data)
    result = {}
    for name in names:
        pid = state(name)["pid"]
        if type(pid) is not int or pid <= 0:
            raise ValueError("Invalid fixture process")
        matches = [w for w in windows if w["pid"] == pid or (w["class"], w["title"]) == WINDOWS[name]]
        if len(matches) != 1:
            raise ValueError(f"Expected one {name} window")
        window = matches[0]
        if (
            window["pid"] != pid
            or (window["class"], window["title"]) != WINDOWS[name]
            or window["xwayland"]
            or not window["mapped"]
            or not window["visible"]
            or not isinstance(window["stableId"], str)
            or not window["stableId"]
        ):
            raise ValueError(f"Unexpected {name} window")
        # Field 22. The process name in parentheses may itself contain spaces.
        ticks = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19])
        result[name] = {"pid": pid, "ticks": ticks, "id": window["stableId"]}
    return result


async def execute(hub, targets, task, review):
    async with asyncio.timeout(15):
        while len(hub.sessions) < len(targets):
            await asyncio.sleep(0.05)
    apps = {s.target_app: s for s in hub.sessions if s.mode == "background" and s.private_capture}
    if apps.keys() != targets.keys() or len(hub.sessions) != len(targets):
        raise ValueError("Unexpected private app sessions")
    tables = {name: await snapshot(app) for name, app in apps.items()}
    rows = state("drafts")["rows"] if "drafts" in apps else []

    async def verify(*, refresh=False):
        # Require a post-review frame of the same controls. Unchanged tables
        # keep object identity as the client advances their frame sequence.
        if refresh:
            seq = {name: table.frame_seq for name, table in tables.items()}
            async with asyncio.timeout(5):
                while any(t.frame_seq <= seq[n] for n, t in tables.items()):
                    if any(apps[n].elements.latest is not t for n, t in tables.items()):
                        raise ValueError("An app changed during review")
                    await asyncio.sleep(0.03)
        if await bindings(targets) != targets or hub.sessions != set(apps.values()):
            raise ValueError("A selected window changed or disconnected")
        if any(apps[n].elements.latest is not t for n, t in tables.items()):
            raise ValueError("An app changed before the action")
        if "drafts" in apps and state("drafts")["rows"] != rows:
            raise ValueError("The saved drafts do not match the reviewed changes")
        if STOP.exists() or Path("/tmp/stop-shortcut").exists() or not Path("/tmp/activity-ready").exists():
            raise Stopped

    model = Triage()
    seen = set()
    for index in range(1, task.count + 1):
        await verify()
        if "inbox" in apps:
            title, message = labels(tables["inbox"])
            match = re.fullmatch(r"Ticket ([0-9]{4})", title)
            if not match or match[1] in seen:
                raise ValueError("Invalid or repeated ticket")
            number = match[1]
            seen.add(number)
            emit("status", message=f"Classifying ticket {number} locally…")
            department = await model.classify(message)
            await verify(refresh=task.kind == "inspect")
            if task.kind == "inspect":
                return dict(
                    number=number, department=department, ticket=message, message=f"{number} · {department} · {message}"
                )
        else:
            number, department = task.number, task.department
            message = f"Create a local draft for ticket {number}."
        if not re.fullmatch(r"[0-9]{4}", number) or department not in DEPARTMENTS:
            raise ValueError("Invalid draft proposal")
        form = tables["drafts"]
        field = control(form, "field", "Ticket number")
        if form.get(field).get("value"):
            raise ValueError("Refusing to overwrite an existing draft")
        for choice in DEPARTMENTS:
            control(form, "button", choice)
        item = dict(number=number, index=index, count=task.count)
        department = await review.ask(**item, department=department, message=message)
        await verify(refresh=True)
        form = tables["drafts"] = await act(apps["drafts"], form, f'type #{field} "{number}"')
        if form.get(control(form, "field", "Ticket number")).get("value") != number:
            raise ValueError("Draft number did not match the approved ticket")
        button = control(form, "button", department)
        await verify()
        form = tables["drafts"] = await act(apps["drafts"], form, f"press #{button}")
        field = control(form, "field", "Ticket number")
        if f"Draft {number} {department}" not in labels(form) or form.get(field).get("value"):
            raise ValueError("Could not confirm the saved draft")
        rows.append([number, department])
        await verify()
        emit("saved", **item, department=department)
        if index < task.count:
            source = tables["inbox"]
            advance = control(source, "button", "Next ticket")
            await verify()
            tables["inbox"] = await act(apps["inbox"], source, f"press #{advance}")
    return dict(message=f"Verified {task.count} local draft{'s' if task.count != 1 else ''}.")


async def run(text, apps, review):
    emit("status", message="Planning your request locally…")
    with local_server(tasks=True) as server:
        await wait_ready(server)
        task = await plan(text, apps)
        names = NEEDED[task.kind]
        if not apps.issuperset(names) or not 1 <= task.count <= (4 if task.kind == "route" else 1):
            raise ValueError("Request exceeds the selected apps or task limit")
        targets = await bindings(names)
        emit("status", message="Opening private sessions for " + " and ".join(names) + "…")
        return await private_session(targets, lambda hub: execute(hub, targets, task, review))


async def private_session(targets, operation, *, note_count=0):
    hub = Hub(
        Config(
            provider="openai-compatible:triage",
            base_urls={"openai-compatible": f"{URL}/v1"},
            decider="local",
            data_dir="/tmp/brain",
            app_notes=False,
        )
    )
    async with serve(hub.websocket, "127.0.0.1", 0, origins=[None], max_size=8 << 20) as listener:
        env = dict(
            os.environ,
            OFALL_TASK_PORT=str(listener.sockets[0].getsockname()[1]),
            OFALL_APPS=",".join(targets),
            OFALL_NOTE_COUNT=str(note_count),
            OFALL_BINDINGS=json.dumps(targets),
        )
        client = await asyncio.create_subprocess_exec(
            "/opt/omarchy_notes" if note_count else "/opt/omarchy_tasks",
            "--ignored",
            "--exact",
            "notes" if note_count else "workspace",
            "--nocapture",
            env=env,
            stdin=asyncio.subprocess.DEVNULL,
        )
        try:
            result = await guarded(operation(hub), client.wait())
            COMPLETE.touch()
            async with asyncio.timeout(8):
                if await client.wait() != 0:
                    raise RuntimeError("Private client verification failed")
            return result
        finally:
            if client.returncode is None:
                client.kill()
                await client.wait()


def clear_markers():
    for path in (COMPLETE, SHARE, STOP):
        path.unlink(missing_ok=True)


async def main():
    reader = asyncio.StreamReader(limit=12288)
    pipe, _ = await asyncio.get_running_loop().connect_read_pipe(
        lambda: asyncio.StreamReaderProtocol(reader), sys.stdin
    )
    try:
        clear_markers()
        async with asyncio.timeout(220) as limit:
            request = await read(reader)
            review = Review(limit.when())
            if os.getenv("OFALL_NOTES") == "1":
                from notes import run_notes

                return await guarded(run_notes(request, review, emit, private_session), review.watch(reader))
            if (
                request.keys() != {"op", "text", "apps"}
                or request["op"] != "plan"
                or not isinstance(request["text"], str)
                or not isinstance(request["apps"], list)
                or not request["apps"]
                or any(not isinstance(a, str) or a not in WINDOWS for a in request["apps"])
                or len(set(request["apps"])) != len(request["apps"])
            ):
                raise ValueError("Select the apps needed for your request")
            return await guarded(run(request["text"], frozenset(request["apps"]), review), review.watch(reader))
    finally:
        pipe.close()
        clear_markers()
        await aclose_all()


if __name__ == "__main__":
    try:
        outcome = asyncio.run(main())
    except Stopped:
        emit("stopped", message="Stopped the workspace request.")
    except TimeoutError:
        emit("error", message="The workspace request timed out.")
    except Exception as exc:
        emit("error", message=str(exc) or "Could not verify the selected apps.")
    else:
        emit("done", **outcome)
