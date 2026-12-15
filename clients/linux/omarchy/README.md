# Freefall on Omarchy · Phase 2

The Linux client can now stream a private window through the Hyprland
ScreenCast portal and PipeWire in the disposable lab. It can also interact
with GTK and Qt widgets in the background through AT-SPI. The lab uses a
scripted model, a private window picker and simulated user activity. The
shipping client still refuses headless Drive.

## Run from the repository root

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-lab.sh test
```

Run `prepare` once and after dependency updates. It downloads Cargo's locked
dependencies and installs the project's pinned Python wheels in
`.scratch/omarchy`. The default `test` command works offline. It compiles at
reduced priority with two Cargo jobs, runs unit and session tests, and starts
a fresh graphical session with a 75-second timeout. Interrupting the launcher
also ends the session. Build artifacts stay in the ignored scratch directory.
A nonzero exit means a prerequisite or check failed.

### Tested environment

- x86-64 Omarchy 4.6.1, Hyprland 0.57.2 with matching headers, Aquamarine 0.16,
  Sway 1.12, Wayland 1.26, Intel Mesa and Bubblewrap with unprivileged user namespaces.
- PipeWire 1.6.12 with development headers, WirePlumber 0.5.19,
  xdg-desktop-portal 1.22.1 and xdg-desktop-portal-hyprland 1.5.0.
- Rust 1.99, Clang, GCC with C++26, pkg-config, wayland-scanner, Python 3.14,
  uv, PySide6 6.12 with Qt Wayland support, GTK 3 with PyGObject, AT-SPI,
  jq, wtype, D-Bus and gdbus.

The launcher picks an Intel render node. To try another Mesa device, set
`OFALL_RENDER_NODE` to its render node under `/dev/dri`. Other drivers and
Hyprland releases need separate validation.

## What the five desktop tests cover

| Test | Verified in the lab | Still unverified |
| --- | --- | --- |
| GTK background | Freefall enters text and presses a button with AT-SPI. It filters passwords and rejects stale process identities. | Applications with more complex accessibility trees. |
| Qt background | A scripted session types Unicode and activates Save in Qt Widgets. The renamed button rejects replay. Coordinate clicks are refused. Both background tests check the foreground GTK window, focus events and cursor. | Chromium, Electron and other toolkits. The Qt test uses a synthetic frame and an in-memory peer. |
| Takeover | A virtual keyboard and pointer reach the test app without triggering takeover. Simulated user input, the lab F12 binding and monitor unload each cancel a batch. A delayed keyboard event interrupts a five-second Drive wait. The recorder verifies release of both holds and rejection of pending commands. | Physical devices, hotplug, hardware release, interruption inside blocking system calls and the real stop shortcut. |
| Portal lifecycle | Dismissing the picker makes one request. Closing the share clears the cached frame while the app stays alive. A second use of the same PipeWire remote is refused. | The interactive picker, DMA-BUF, non-Hyprland portals and real display hotplug. |
| Private dry run | Two same-title, same-size GTK windows appear on different virtual outputs. Freefall opens a new share for the second window. The test inspects each of 12 JPEGs for the expected color and rejects pixels from the first window. It checks that the images change, that capture stops on target exit and that stale capture plans fail. | Real providers, voice, model accuracy, production throughput and latency. |

The dry run uses the real Rust Wayland backends and the Python brain over a
loopback WebSocket with `fake:demo`. The portal reports a window-local origin.
The test projects the scripted click back into a verified Hyprland geometry
snapshot. It must land within one logical point of the second window's center
at (450, 225) on two 400×600 outputs scaled by 4/3. No click is posted.

## Capture and consent boundaries

The lab starts its own video-only WirePlumber session, PipeWire server and
desktop portals before launching any GUI toolkit. It requests shared-memory
frames at up to 15 fps. Its temporary XDPH configuration names a test picker
that can only select a listed fixture by PID, stable ID and compositor address.
The launcher never writes that configuration to the host. The picker format
depends on [XDPH 1.5](https://github.com/hyprwm/xdg-desktop-portal-hyprland/blob/v1.5.0/src/shared/ScreencopyShared.cpp).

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
