"""Create one reviewed document in a new, disposable LibreOffice Writer instance."""

import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from contextlib import contextmanager, suppress
from pathlib import Path
from zipfile import ZipFile

if (
    Path(__file__) != Path("/lab/writer.py")
    or os.getenv("OFALL_LAB") != "1"
    or os.getenv("OFALL_NOTES") != "1"
    or os.getenv("HOME") != "/fixture"
    or os.getenv("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.getenv("WAYLAND_DISPLAY") != "wayland-2"
    or os.getenv("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or "WAYLAND_SOCKET" in os.environ
    or "DISPLAY" in os.environ
    or any(Path(p).exists() for p in ("/dev/input", "/dev/snd", "/run/user"))
):
    raise SystemExit("Use the isolated Omarchy lab launcher")

# The system Python includes the bindings for the installed LibreOffice.
import uno  # noqa: E402
from com.sun.star.connection import NoConnectException  # noqa: E402

OUTPUT = Path("/tmp/brief.odt")
TEXT = "{urn:oasis:names:tc:opendocument:xmlns:text:1.0}"


def emit(event, **fields):
    print(json.dumps(dict(event=event, **fields)), flush=True)


def ensure_active():
    if (
        Path("/tmp/workspace-stop").exists()
        or Path("/tmp/stop-shortcut").exists()
        or not Path("/tmp/activity-ready").is_file()
    ):
        raise ValueError("Writer stopped or the activity monitor was lost.")


def window_id(pid):
    data = subprocess.check_output(["hyprctl", "-j", "clients"], stdin=subprocess.DEVNULL, timeout=2)
    windows = [w for w in json.loads(data) if w["pid"] == pid]
    if len(windows) == 1:
        w = windows[0]
        if w["class"] == "libreoffice-writer" and w["mapped"] and w["visible"] and not w["xwayland"]:
            return w["stableId"]
    return None


def wait_for_document(desktop, pid, deadline):
    while time.monotonic() < deadline:
        doc = desktop.getCurrentComponent()
        if doc and doc.supportsService("com.sun.star.text.TextDocument") and (wid := window_id(pid)):
            return doc, wid
        time.sleep(0.05)
    raise ValueError("Writer did not present a document window.")


@contextmanager
def writer(profile):
    # Suppress the first-run popup in just this temporary profile.
    user = profile / "user"
    user.mkdir()
    (user / "registrymodifications.xcu").write_text(
        '<oor:items xmlns:oor="http://openoffice.org/2001/registry">'
        '<item oor:path="/org.openoffice.Office.Common/Misc">'
        '<prop oor:name="ShowTipOfTheDay" oor:op="fuse"><value>false</value></prop></item></oor:items>'
    )
    local = uno.getComponentContext()
    resolver = local.ServiceManager.createInstanceWithContext("com.sun.star.bridge.UnoUrlResolver", local)
    pipe = f"pipe,name=ofall{secrets.token_hex(16)};urp;StarOffice.ComponentContext"
    args = [
        "/usr/lib/libreoffice/program/soffice.bin",
        "--writer",
        "--nologo",
        "--norestore",
        "--nofirststartwizard",
        f"-env:UserInstallation={profile.as_uri()}",
        f"--accept={pipe}",
    ]
    env = dict(os.environ, SAL_USE_VCLPLUGIN="gtk3", MAX_CONCURRENCY="2", OMP_NUM_THREADS="2")
    deadline = time.monotonic() + 15
    desktop = proc = doc = None
    try:
        # The first invocation can initialize the profile and request a restart (81).
        for _ in range(2):
            proc = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
            while time.monotonic() < deadline and proc.poll() is None:
                try:
                    ctx = resolver.resolve("uno:" + pipe)
                except NoConnectException:
                    time.sleep(0.05)
                    continue
                paths = ctx.ServiceManager.createInstanceWithContext("com.sun.star.util.PathSubstitution", ctx)
                desktop = ctx.ServiceManager.createInstanceWithContext("com.sun.star.frame.Desktop", ctx)
                doc, wid = wait_for_document(desktop, proc.pid, deadline)
                yield proc, desktop, doc, wid, paths
                return
            if proc.poll() != 81:
                break
        raise ValueError("Could not start the disposable Writer window.")
    finally:
        if desktop is not None:
            with suppress(Exception):
                # A stop between insertion and save must not open a modal
                # save prompt. Discard only the new scratch document.
                if doc is not None and not doc.URL and doc.isModified():
                    doc.setModified(False)
                desktop.terminate()
        if proc is not None and proc.poll() is None:
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def saved_lines():
    # Writer stores soft breaks and repeated spaces as ODF elements.
    with ZipFile(OUTPUT) as odt:
        if odt.read("mimetype") != b"application/vnd.oasis.opendocument.text":
            raise ValueError("Unexpected Writer output type.")
        root = ET.fromstring(odt.read("content.xml"))
    for space in root.iter(TEXT + "s"):
        space.text = " " * int(space.get(TEXT + "c", 1))
    for br in root.iter(TEXT + "line-break"):
        br.text = "\n"
    return "\n".join("".join(p.itertext()) for p in root.iter(TEXT + "p")).split("\n")


def run(profile):
    with writer(profile) as (proc, desktop, doc, wid, paths):

        def check():
            if (
                proc.poll() is not None
                or window_id(proc.pid) != wid
                or paths.getSubstituteVariableValue("$(user)") != (profile / "user").as_uri()
                or desktop.Frames.Count != 1
                or desktop.getCurrentComponent() != doc
                or doc.isReadonly()
            ):
                raise ValueError("The selected Writer window or document changed.")

        def blank():
            check()
            if doc.URL or doc.isModified() or doc.Text.String or os.path.lexists(OUTPUT):
                raise ValueError("Writer requires a new blank document and unused output path.")

        blank()
        emit("ready", pid=proc.pid)
        written = False
        while line := sys.stdin.buffer.readline(32768):
            request = json.loads(line)
            if written or not line.endswith(b"\n") or not isinstance(request, dict):
                raise ValueError("Unexpected or repeated Writer request.")
            if request == {"op": "check"}:
                blank()
                emit("blank")
                continue
            lines = request.get("lines")
            if (
                request.keys() != {"op", "lines"}
                or request["op"] != "write"
                or not isinstance(lines, list)
                or not 1 <= len(lines) <= 16
                or any(not isinstance(s, str) or not s.strip() or not s.isprintable() or len(s) > 160 for s in lines)
            ):
                raise ValueError("Expected short, printable lines for Writer.")
            text = "\n".join(lines)
            overwrite = uno.createUnoStruct("com.sun.star.beans.PropertyValue")
            overwrite.Name, overwrite.Value = "Overwrite", False
            blank()
            ensure_active()
            doc.Text.String = text
            check()
            if doc.Text.String != text or doc.URL or os.path.lexists(OUTPUT):
                raise ValueError("Writer could not confirm the reviewed text.")
            ensure_active()
            doc.storeAsURL(OUTPUT.as_uri(), (overwrite,))
            check()
            if doc.URL != OUTPUT.as_uri() or doc.isModified() or doc.Text.String != text or saved_lines() != lines:
                raise ValueError("Saved document differs from the reviewed text.")
            written = True
            emit("written", lines=lines)


if __name__ == "__main__":
    try:
        with tempfile.TemporaryDirectory(dir="/tmp", prefix="writer-") as directory:
            run(Path(directory))
    except Exception as exc:
        emit("error", message=str(exc) if type(exc) is ValueError else "Writer could not complete the request.")
        raise SystemExit(1) from None
