# Freefall on Omarchy · Phase 1

Run the Linux integration tests on a disposable Wayland desktop while continuing
to use the machine. The lab has its own input devices, GTK windows, compositor,
accessibility bus and loopback network. The shipping client still refuses
headless Drive.

## Run from the repository root

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-lab.sh test
```

Run `prepare` once and after dependency updates. It downloads Cargo's locked
dependencies and installs the project's pinned Python wheels in
`.scratch/omarchy`. The default `test` command works offline. It compiles at
reduced priority with two Cargo jobs, runs core and Linux unit tests, and starts
an isolated graphical session. The graphical stage has a 75-second timeout.
A nonzero exit means a prerequisite or check failed. Interrupting the launcher
also ends the session. Build artifacts stay in the ignored scratch directory.

Tested on x86-64 Omarchy 4.6.1 with Hyprland 0.57.2, Aquamarine 0.16,
Sway 1.12, Wayland 1.26, Intel Mesa, Python 3.14 and Rust 1.99. Prerequisites
include Bubblewrap with unprivileged user namespaces, uv, a current stable
Rust toolchain, GCC with C++26, pkg-config, matching Hyprland development
headers, wayland-scanner, jq, D-Bus, GTK 3 with PyGObject, AT-SPI, wtype and
grim with `-T`. The launcher picks an Intel render node. To try another Mesa
device, set `OFALL_RENDER_NODE` to its render node under `/dev/dri`. Other
drivers and Hyprland releases need separate validation.

## What the checks establish

| Check | Evidence | Remaining work |
| --- | --- | --- |
| Background | Freefall's AT-SPI backend presses a button and enters text in an unfocused GTK process. The test watches focus events and checks the foreground state, cursor, stale PID rejection and password filtering. | Validate Chromium, Electron, Qt and more complex accessibility trees. |
| Foreground | A virtual keyboard and pointer type into and click a dedicated GTK fixture. The test confirms receipt and checks for false takeover signals. | Integrate a user-approved input backend and confirm the target before each action. |
| Takeover | Parent mouse motion, button and keyboard signals, a sandbox-only F12 binding and plugin unload each stop a Freefall batch. The recording backend checks that the pending commands are rejected and both holds are released. | Physical devices, hotplug, held input on real hardware and cancellation within a single long command remain unverified. |
| Private capture | Two apps on separate outputs have equal size and matching titles. The lab selects by process, start time and Hyprland `stableId`, checks pixel colors before sending JPEGs, and refuses capture after the target exits. | Use a persistent capture stream for production. The test samples with `grim -T` and does not exercise the desktop portal or PipeWire. |
| Planning | The Rust client sends 12 frames of a changing fixture over a loopback WebSocket to the Python brain with `fake:demo`. Its dry-run click must land within one logical point of the target center. No model input reaches the desktop. | Model accuracy, audio, cost and latency with real providers are unmeasured. |
| Display mapping | Two 400×600 outputs at 4/3 scale have logical centers at (150, 225) and (450, 225). Unit tests also cover negative offsets, differing scales, rotation metadata and stale targets. | Validate real mixed-DPI displays, GPU changes and monitor hotplug. |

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
