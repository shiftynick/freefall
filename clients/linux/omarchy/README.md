# Freefall on Omarchy · Phase 6

The [Qt task window](../preview/workbench.py) can turn short meeting notes
into a reviewed document using Chromium, LibreOffice Writer and a local
model. The support ticket demo is still available. Each task gets its own
offline desktop with disposable profiles. Headless Drive remains disabled.

## Try the task window

From the repository root, prepare the dependencies and the
[local model](model.md#ticket-routing) once. The meeting workflow uses the
same cache as the Phase 4 and 5 ticket demos.

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-model.sh prepare-tasks
```

For a fully offscreen test, run `clients/linux/scripts/omarchy-lab.sh notes-test`.
To open **one visible control window** yourself, run

```sh
clients/linux/scripts/omarchy-lab.sh app
```

Only **Plan task** starts the worker and its headless desktop. Allow time
for the first build. **Stop**, Escape with the panel focused or closing
the panel ends the task. Reviews expire after at most 60 seconds within
a 220-second worker deadline.

### Meeting notes

1. Try the sample or type up to six short notes, one per line, with at most
   96 printable characters each. Blank lines and surrounding spaces are
   ignored. The worker opens the notes as an inert local page in Chromium.
2. Choose a preset or enter a supported request, then press **Plan task**.
   **Find actions** reads the page without opening Writer. You can also type
   `List the decisions`. **Draft actions**, **Draft decisions** and
   **Draft brief** open a blank Writer document for review.
3. Check the selected lines. The model can miss a decision or mistake a
   comment for a task. Add or remove lines before approving the selection.
   The brief includes actions and decisions in their original order.
4. Approval writes the displayed heading and checked source lines to a
   temporary OpenDocument file. The worker compares the open document and
   saved file with the approved text. The file and profiles disappear when
   the task ends. You can select the result text in the panel to keep it.

The [read-only Chromium client](../tests/omarchy_notes.rs) uses a private
portal stream and AT-SPI. It checks the launched process, profile, window
identity and numbered labels. The [worker](notes.py) checks the captured
text against the supplied notes and requires a fresh frame after review.
The [Writer helper](writer.py) uses LibreOffice's UNO API over a private
pipe, with a fresh profile, a single blank document and a fixed output
path inside the sandbox. It refuses an existing file or a changed document.
No browser debugging port or clipboard transfer is used for this workflow.
Existing tabs, arbitrary websites and personal files are outside its scope.

### Support tickets

Select **Support tickets** and choose an example. You can edit the task
and app selection before pressing **Plan task**.

| Example | Apps needed | Result |
| --- | --- | --- |
| Classify the current ticket | Support inbox | Read the message and suggest Billing or Shipping. |
| Draft the next 2 tickets | Support inbox and Local drafts | Review one to four tickets in order. |
| Draft ticket 4821 in Billing | Local drafts | Use the four digits and department from the instruction. |

Check the suggested department and change it if needed. **Approve draft**
authorizes just that draft. For a batch, Freefall verifies the saved row
before advancing the demo inbox and asking again. **Decline** ends the task.
The temporary desktop and drafts disappear at the end. The summary remains
in the control window. No customer receives a message.

The [planner](planner.py) recognizes a small set of English ticket
instructions. An independent parser checks the whole request, app selection,
IDs and counts. Only required apps get private sessions. Each approval is
single-use. The [worker](workspace.py) waits for fresh frames and checks
the controls again before acting. The [Rust client](../tests/omarchy/workspace.rs)
rechecks process and window identities and limits actions to the specific
fields and buttons. These restrictions apply to the sandbox demo. It cannot
select your existing applications.

## Run the desktop regression tests

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-lab.sh test
```

Run `prepare` once and after dependency updates. It downloads Cargo's locked
dependencies and installs the project's pinned Python wheels in
`.scratch/omarchy`. The default `test` command works offline. It compiles at
reduced priority with two Cargo jobs, runs unit and session tests, and starts
a fresh graphical session with a 105-second timeout. Interrupting the launcher
also ends the session. Build artifacts stay in the ignored scratch directory.
A nonzero exit means a prerequisite or check failed.

The default run uses the Python brain with a scripted model. The optional
[`tasks` run](model.md#ticket-routing) uses a real local model to route
four support tickets from a GTK inbox to a Qt draft queue. It starts its own
disposable desktop. The separate [`vision` run](model.md#window-colors)
repeats the default tests and asks SmolVLM about two portal captures.

### Tested environment

- x86-64 Omarchy 4.6.1, Hyprland 0.57.2 with matching headers, Aquamarine 0.16,
  Sway 1.12, Wayland 1.26, Intel Mesa and Bubblewrap with unprivileged user namespaces.
- PipeWire 1.6.12 with development headers, WirePlumber 0.5.19,
  xdg-desktop-portal 1.22.1 and xdg-desktop-portal-hyprland 1.5.0.
- Rust 1.99, Clang, GCC with C++26, pkg-config, wayland-scanner, Python 3.14,
  uv, PySide6 6.12 with Qt Wayland support, GTK 3 with PyGObject, AT-SPI,
  jq, wtype, wl-clipboard, D-Bus and gdbus.
- Chromium 159 and Electron 43 (`chromium` and `electron43`), both with
  Wayland and accessibility enabled. Each opens a local HTML file using
  an empty temporary profile.
- Meeting tasks use Chromium 159 and the Arch LibreOffice 26.8.3 installation
  with its GTK 3 backend and system Python UNO bindings. The notes launcher
  also mounts the system's `/etc/libreoffice` read-only.

The launcher picks an Intel render node. To try another Mesa device, set
`OFALL_RENDER_NODE` to its render node under `/dev/dri`. Other drivers and
Hyprland releases need separate validation.

## What the desktop tests cover

| Test | Verified in the lab | Still unverified |
| --- | --- | --- |
| Meeting notes (`notes-test`) | The offscreen panel changes a selection and checks the exact Unicode text in the saved Writer file. An unrelated GTK window retains focus. | General web pages, existing documents, real user profiles and arbitrary applications. |
| GTK background | Freefall enters text and presses a button with AT-SPI. It filters passwords and rejects stale process identities. | Applications with more complex accessibility trees. |
| Qt background | A scripted session types Unicode and activates Save in Qt Widgets. The renamed button rejects replay. Coordinate clicks are refused. | The Qt test uses a synthetic frame and an in-memory peer. |
| Chromium and Electron | Both browsers receive Unicode text through a private pipe and a Save press over AT-SPI. The page confirms trusted input events and the saved value. Password and stale edits are rejected. The lab clipboard, cursor and foreground app stay unchanged. | These builds lack AT-SPI EditableText on the fixture field. The pipe is limited to lab-owned browsers. |
| Takeover | A parent keyboard event interrupts both a five-second wait and an individual drag command. GTK observes F8 released and the button released where the drag began. The client rejects the interrupted and queued commands. The lab F12 binding and monitor unload also stop the client. | Physical input, hotplug, the real stop shortcut and RemoteDesktop delivery. The lab uses virtual devices. In-flight D-Bus calls must return before the next interruption check. |
| Ticket routing (optional) | Two private clients share separate live windows with the Python brain. A local model chooses a department from each message. An independent check compares every saved ID and department with the source cases, counts all 11 actions, and checks foreground focus and pointer position. | The workflow is predefined and saves local drafts. Real customer data, arbitrary applications and unsupervised work remain outside this test. |
| Task window (`app-test`) | Qt drives the worker offscreen. The test checks app scope, read-only classification, decline, an accelerated countdown, Escape, stale approval, closing the window, correcting a department and two separate saves. | The test reuses a single disposable desktop for the cases. Live desktop input and real applications are outside the test. |
| Portal lifecycle | Dismissing the picker makes one request. Closing the share clears the cached frame while the app stays alive. A second use of the same PipeWire remote is refused. | The interactive picker, DMA-BUF, non-Hyprland portals and real display hotplug. |
| Preview panel | An offscreen Qt panel controls the real client. A TCP listener sees no connection during thumbnail review, cancellation or expiry. The test asks the scripted brain a question and exercises pause, fresh consent, Escape, timeout, loss of the panel connection and close. | A person using the native picker, accessibility of the panel and real model replies in the panel. |
| Private dry run | Two same-title, same-size GTK windows appear on different virtual outputs. Freefall opens a new share for the second window. The test inspects each of 12 JPEGs for the expected color and rejects pixels from the first window. It checks that the images change, that capture stops on target exit and that stale capture plans fail. | Voice, general model accuracy, production throughput and latency. |

The dry run uses the real Rust Wayland backends and the Python brain over a
loopback WebSocket with `fake:demo`. The portal reports a window-local origin.
The test projects the scripted click back into a verified Hyprland geometry
snapshot. It must land within one logical point of the second window's center
at (450, 225) on two 400×600 outputs scaled by 4/3. No click is posted.

### Browser and takeover limits

The browser test starts a fresh profile with an anonymous pipe and a
single local HTML page. The test helper checks the page URL, field identity,
visibility, editability and focus before inserting text. It opens no TCP
debugging port. The normal client still refuses an unsupported AT-SPI edit.
It never tries to attach to a running browser or paste via the clipboard.

The Wayland input backend checks the stop monitor between portal notifications,
including individual key events in one Unicode command. The shared client also
releases held input when it detects a closed connection or a transport error.
The monitor in this lab belongs to the nested compositor. No plugin or stop
shortcut is installed in the user's session.

## Optional preview panel

The lab starts [the panel](../preview/panel.py) offscreen. Running the panel
directly uses **your current desktop** and is unnecessary for the tests.
It needs PySide6, this branch's `freefall-linux` built with the `pipewire`
feature and a separately running Freefall brain.
For a manual session, specify the app's PID and the local brain's port.

```sh
python3 clients/linux/preview/panel.py --client /path/to/freefall-linux --pid 1234 --port 8765
```

1. **Choose window** opens the system picker. The panel checks the process
   start time and shows a local still of the selected window for up to a
   minute. Verify it visually. The portal cannot attest to the window's owner.
2. Check the confirmation box and press **Share window** to connect to the
   brain on `127.0.0.1`. The client sends window frames about once a second.
   Anything visible in the window can be shared. The brain's configured
   provider may receive those images and your questions over the internet.
   The preview skips the app-wide accessibility tree and cannot click or type.
3. **Pause** ends the session. Continuing requires a new pick and confirmation.
   **Stop**, Escape with the panel focused, closing the panel or the five-minute
   limit also ends the share. The preview requests no global shortcut.
   Ending a share cannot retract data already sent.

## Capture and consent boundaries

The lab starts its own video-only WirePlumber session, PipeWire server and
desktop portals before launching any GUI toolkit. It requests shared-memory
frames at up to 15 fps. Its temporary XDPH configuration names a test picker
that can only select a listed fixture by PID, stable ID, class, title and
compositor address.
The launcher never writes that configuration to the host. The picker format
depends on [XDPH 1.5](https://github.com/hyprwm/xdg-desktop-portal-hyprland/blob/v1.5.0/src/shared/ScreencopyShared.cpp).

The dry-run fixture destroys its GTK window and synchronizes with the
compositor before exiting. Abruptly exiting with a shared window open
sometimes crashed the sandbox's Hyprland portal on this setup. The launcher
now checks both private portal processes at shutdown. An unexpected exit
fails the run. Abrupt target loss still needs testing before live use.

On a real desktop the user still chooses the window. The portal supplies no
proof that the window belongs to the process named by `--private`. The client
requires exactly one confirmed window stream, checks the target process
lifetime, and prefers the [ScreenCast v6 stream serial](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
over a reusable node ID. Older portals can supply a node ID alone. The client
waits up to ten seconds for readable pixels. A paused or closed stream cannot
supply the previous frame.

The lab deliberately enables only ScreenCast through the portal. The real
client refuses acting modes without a working stop monitor. The foreground
test uses synthetic Wayland devices and the background tests call the
accessibility backend inside the lab. Neither test authorizes a live session.

## Isolation and maintenance

The launcher runs Cargo builds in a separate Bubblewrap namespace. The test
session receives read-only sources, selected binaries, system libraries, and
one GPU render node with the associated device metadata. It shares CPU, memory
and GPU resources. The host's home, Wayland socket, D-Bus, display controller,
physical input and audio devices are absent. No host keybindings, services or
desktop configuration are changed. The lab never needs model keys.

A headless Sway parent supplies the display surface and simulated user seat.
Nested Hyprland accepts the test client's independent virtual devices. The
test-only plugin listens for activity on the parent's devices and emits a
boolean flag. It records no key values or pointer positions. Loading it in
the user's compositor is outside the scope of this experiment.

The sandbox compiles `xdg-shell-v5.c` for the nested compositor to negotiate
the xdg-shell version supported by this Sway release. It is confined to that
process tree. Recheck this adapter and the plugin ABI after compositor
upgrades. The virtual pointer protocol is vendored from
[wlr-protocols](https://github.com/swaywm/wlr-protocols/blob/b010a03648b88d143236de193bddbfea0c08bc84/unstable/wlr-virtual-pointer-unstable-v1.xml)
under the license retained in the XML.
