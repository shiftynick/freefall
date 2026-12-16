#!/usr/bin/python3
"""Script only the picker for the disposable XDPH session, never a host selection."""

import json
import os
import re
import subprocess
from pathlib import Path

if (
    Path(__file__) != Path("/lab/portal-picker.py")
    or os.environ.get("OFALL_LAB") != "1"
    or os.environ.get("XDG_RUNTIME_DIR") != "/run/ofall"
    or os.environ.get("WAYLAND_DISPLAY") != "wayland-2"
    or os.environ.get("DBUS_SESSION_BUS_ADDRESS") != "unix:path=/run/ofall/bus"
    or "WAYLAND_SOCKET" in os.environ
    or Path("/run/user").exists()
    or Path("/dev/input").exists()
):
    raise SystemExit("The lab picker requires the isolated Omarchy lab")

# An absent selection represents a dismissed dialog. Count requests so even a
# retry that returns another refusal is visible to the test.
with Path("/tmp/picker-calls").open("a") as calls:
    calls.write("called\n")
selection = Path("/tmp/share-window")
if not selection.exists():
    raise SystemExit(0)

# XDPH 1.5 sends its window list with both an opaque selection handle and
# the matching compositor address. Only the named fixtures are selectable.
clients = json.loads(subprocess.check_output(["hyprctl", "-j", "clients"]))
pids = {int(pid) for pid in Path("/tmp/fixture-pids").read_text().splitlines()}
stable_id = selection.read_text()
(window,) = (c for c in clients if c["pid"] in pids and c["stableId"] == stable_id and c["mapped"] and c["visible"])
address = int(window["address"], 16)
entries = os.environ["XDPH_WINDOW_SHARING_LIST"].split("[HA>]")
allowed = {("fixture.py", "Identical"), ("ofall-inbox", "Support inbox"), ("ofall-drafts", "Local drafts")}
if os.getenv("OFALL_NOTES") == "1":
    allowed = {("chrome-__tmp_brief.html-Default", "Freefall meeting notes")}
app, title = window["class"], window["title"]
if (app, title) not in allowed:
    raise SystemExit("Unrecognized lab fixture")
pattern = rf"(\d+)\[HC>\]{re.escape(app)}\[HT>\]{re.escape(title)}\[HE>\]{address}"
(handle,) = (m[1] for entry in entries if (m := re.fullmatch(pattern, entry)))
print(f"[SELECTION]/window:{handle}")
