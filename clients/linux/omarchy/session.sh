#!/usr/bin/env bash
# Private entry point. The public launcher creates a fresh namespace per run.
set -Eeuo pipefail
umask 077
if [[ ${OFALL_LAB:-} != 1 || ${XDG_RUNTIME_DIR:-} != /run/ofall ||
      -e /run/user || -e /dev/input || -e /dev/snd || -e /dev/dri/card0 ||
      -n ${WAYLAND_DISPLAY:-} || -n ${DISPLAY:-} || -n ${DBUS_SESSION_BUS_ADDRESS:-} ||
      -n ${WAYLAND_SOCKET:-} || ! -f /lab/session.sh || $PWD != /tmp ]]; then
    echo "Refusing to use a host session" >&2
    exit 2
fi

mkdir -p "$XDG_RUNTIME_DIR" /var/lib/dbus /dev/shm "$HOME/.cache"
echo "fixture:x:$(id -u):$(id -g):fixture:$HOME:/bin/bash" > /etc/passwd
echo "fixture:x:$(id -g):" > /etc/group
dbus-uuidgen > /etc/machine-id
export DBUS_SESSION_BUS_ADDRESS=unix:path=/run/ofall/bus
dbus-daemon --session --address="$DBUS_SESSION_BUS_ADDRESS" --fork

xml=/lab/vendor/wlr-virtual-pointer-unstable-v1.xml
wayland-scanner client-header "$xml" pointer.h
wayland-scanner private-code "$xml" pointer-protocol.c
gcc -I. /lab/pointer.c pointer-protocol.c -lwayland-client -o pointer
gcc -fPIC -shared /lab/xdg-shell-v5.c -lwayland-client -o xdg-shell-v5.so
g++ -std=c++26 -shared -fPIC -O0 -o activity.so /lab/activity.cpp $(pkg-config --cflags hyprland) -lhyprutils

wait_for_socket() {
    local pid=$1 socket=$2 log=$3
    for _ in {1..100}; do
        if [[ -S "$socket" ]]; then return; fi
        kill -0 "$pid" 2>/dev/null || break
        sleep .05
    done
    tail -30 "$log" >&2
    exit 1
}
width=800 height=600
if [[ ${OFALL_NOTES:-} == 1 ]]; then
    width=1280 height=960
fi
cat >sway.conf <<SWAY
xwayland disable
output * resolution ${width}x${height}
default_border none
seat seat0 fallback true
SWAY
WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_RENDER_DRM_DEVICE="$OFALL_RENDER_NODE" \
    WLR_LIBINPUT_NO_DEVICES=1 WLR_HEADLESS_OUTPUTS=1 sway -c /tmp/sway.conf >sway.log 2>&1 &
wait_for_socket "$!" /run/ofall/wayland-1 sway.log
export WAYLAND_DISPLAY=wayland-1
./pointer seat &
wtype -s 300000 -k F10 &
sleep .15

cat >hyprland.lua <<'LUA'
hl.monitor({output="", mode="preferred", position="auto", scale=1.3333333})
hl.config({
    animations={enabled=false}, xwayland={enabled=false},
    misc={disable_hyprland_logo=true,disable_splash_rendering=true},
    input={resolve_binds_by_sym=true},
    debug={disable_logs=false,enable_stdout_logs=true}
})
hl.bind("F12",function() hl.exec_cmd("touch /tmp/stop-shortcut") end)
LUA
export XDG_CURRENT_DESKTOP=Hyprland
HYPRLAND_NO_SD_NOTIFY=1 HYPRLAND_NO_RT=1 HYPRLAND_NO_SD_VARS=1 AQ_NO_MODIFIERS=1 \
    LD_PRELOAD=/tmp/xdg-shell-v5.so Hyprland -c /tmp/hyprland.lua >hypr.log 2>&1 &
wait_for_socket "$!" /run/ofall/wayland-2 hypr.log
instances=(/run/ofall/hypr/*)
[[ ${#instances[@]} == 1 && -d ${instances[0]} ]]
export HYPRLAND_INSTANCE_SIGNATURE=${instances[0]##*/} WAYLAND_DISPLAY=wayland-2 GDK_BACKEND=wayland
wait_for_layout() {
    local test=$1
    for _ in {1..100}; do
        if hyprctl -j monitors 2>/dev/null | jq -e "$test" >/dev/null 2>/dev/null; then return; fi
        sleep .05
    done
    tail -20 hypr.log >&2
    exit 1
}
wait_for_layout "length==1 and .[0].width==$width and .[0].height==$height and .[0].scale>1.33"
[[ -z $(hyprctl configerrors | tr -d '[:space:]') ]]
echo "Headless Hyprland ready on private Wayland, D-Bus and network namespaces"

# libtest exits successfully if an ignored-test filter happens to match zero
# cases. Check the expected test exists and is still excluded by default.
run_probe() {
    local binary=$1 name=$2
    if ! "$binary" --ignored --list --format terse | grep -Fx "$name: test" >/dev/null; then
        echo "Missing isolated test: $name" >&2
        exit 1
    fi
    "$binary" --ignored --exact "$name" --nocapture
}

# The actual portal and media graph live on this namespace's private bus.
# Neither the system portal nor the user's picker is involved. Explicitly
# start both services before toolkits can separately activate a portal.
mkdir -p "$HOME/.config/hypr" "$HOME/.config/xdg-desktop-portal"
cat >"$HOME/.config/hypr/xdph.conf" <<'XDPH'
screencopy {
    custom_picker_binary = /lab/portal-picker.py
    force_shm = 1
    max_fps = 15
}
XDPH
cat >"$HOME/.config/xdg-desktop-portal/portals.conf" <<'XDP'
[preferred]
default=none
org.freedesktop.impl.portal.ScreenCast=hyprland
XDP
wait_for_bus_name() {
    local pid=$1 name=$2 log=$3
    for _ in {1..100}; do
        if gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
                --method org.freedesktop.DBus.NameHasOwner "$name" | grep -q true; then return; fi
        kill -0 "$pid" 2>/dev/null || break
        sleep .05
    done
    tail -30 "$log" >&2
    exit 1
}
pipewire >pipewire.log 2>&1 &
wait_for_socket "$!" "$XDG_RUNTIME_DIR/pipewire-0" pipewire.log
wireplumber -p video-only >wireplumber.log 2>&1 &
/usr/lib/xdg-desktop-portal-hyprland >xdph.log 2>&1 &
xdph_pid=$!
wait_for_bus_name "$xdph_pid" org.freedesktop.impl.portal.desktop.hyprland xdph.log
/usr/lib/xdg-desktop-portal >xdg.log 2>&1 &
portal_pid=$!
wait_for_bus_name "$portal_pid" org.freedesktop.portal.Desktop xdg.log
trap 'tail -n 12 pipewire.log wireplumber.log xdph.log xdg.log >&2' ERR
stop_portals() {
    # Capture is over. Reap both private services while the compositor and
    # PipeWire are still up. A daemon that exited early must fail the test.
    local pid rc
    for pid in "$portal_pid" "$xdph_pid"; do
        kill -TERM "$pid"
        rc=0
        wait "$pid" || rc=$?
        [[ $rc == 0 || $rc == 143 ]]
    done
}
gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop \
    --method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.ScreenCast version >/dev/null
echo "Private ScreenCast portal ready"

/usr/lib/at-spi-bus-launcher --launch-immediately >accessibility.log 2>&1 &
export GTK_A11Y=atspi NO_AT_BRIDGE=0
export FREEFALL_FIXTURE_STATUS=/tmp/target.json FREEFALL_OTHER_STATUS=/tmp/other.json
sleep .3
if [[ ${OFALL_NOTES:-} == 1 ]]; then
    # No profile, browser or document exists until the worker validates a plan.
    gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
        --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' >/dev/null
    hyprctl plugin load /tmp/activity.so
    if [[ -n ${OFALL_NOTES_TEST:-} ]]; then
        QT_QPA_PLATFORM=offscreen python3 /lab/notes_test.py
    else
        /opt/brain/bin/python /lab/workspace.py
    fi
    stop_portals
    exit 0
fi
if [[ ${OFALL_TASKS:-} == 1 ]]; then
    # Both task targets stay in the background. A third, unrelated app
    # keeps focus. Only the two fixture PIDs below may open a portal share.
    python3 /lab/tickets.py inbox &
    inbox=$!
    for _ in {1..100}; do [[ -s /tmp/inbox.json ]] && break; sleep .04; done
    QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 QT_QPA_PLATFORM=wayland python3 /lab/tickets.py drafts &
    drafts=$!
    for _ in {1..100}; do [[ -s /tmp/drafts.json ]] && break; sleep .04; done
    printf "%s\n" "$inbox" "$drafts" >/tmp/fixture-pids
    python3 /opt/gtk_fixture.py "$FREEFALL_OTHER_STATUS" --name freefall-other &
    for _ in {1..100}; do [[ -s $FREEFALL_OTHER_STATUS ]] && break; sleep .04; done
    hyprctl plugin load /tmp/activity.so
    if [[ ${OFALL_APP_TEST:-} == 1 ]]; then
        QT_QPA_PLATFORM=offscreen python3 /lab/workbench_test.py
    elif [[ ${OFALL_WORKSPACE:-} == 1 ]]; then
        /opt/brain/bin/python /lab/workspace.py
    else
        timeout -k 2s 80s /opt/brain/bin/python /lab/tasks.py
    fi
    stop_portals
    exit 0
fi
python3 /opt/gtk_fixture.py "$FREEFALL_FIXTURE_STATUS" --name freefall-fixture --color '#2050c0' &
first=$!
for _ in {1..100}; do [[ -s $FREEFALL_FIXTURE_STATUS ]] && break; sleep .04; done
sleep .15
QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 QT_QPA_PLATFORM=wayland python3 /lab/qt.py &
qt=$!
for _ in {1..100}; do [[ -s /tmp/qt.json ]] && break; sleep .04; done
sleep .15
python3 /opt/gtk_fixture.py "$FREEFALL_OTHER_STATUS" --name freefall-other --color '#e02020' &
second=$!
for _ in {1..100}; do [[ -s $FREEFALL_OTHER_STATUS ]] && break; sleep .04; done
sleep .3
run_probe /opt/omarchy_atspi background_actions_leave_foreground_alone
run_probe /opt/omarchy_qt qt_background_session
kill "$first" "$second" "$qt"
wait "$first" "$second" "$qt" || true

(source /lab/web.sh)

export NO_AT_BRIDGE=1
python3 /lab/fixture.py input &
input_pid=$!
wait_for_focus() {
    local pid=$1
    for _ in {1..100}; do
        if hyprctl -j activewindow | jq -e --argjson pid "$pid" '.pid==$pid' >/dev/null; then return; fi
        sleep .04
    done
    echo "Fixture failed to receive focus" >&2
    exit 1
}
wait_for_focus "$input_pid"
hyprctl plugin load /tmp/activity.so
run_probe /opt/omarchy_takeover takeover
kill "$input_pid"
wait "$input_pid" || true

# Sway tiles the two nested outputs. Each 400x600 buffer covers 300x450
# logical points. The two apps deliberately have the same title and size.
hyprctl output create wayland
wait_for_layout 'length==2 and all(.[]; .width==400 and .height==600 and .scale>1.33)'
hyprctl eval 'hl.dispatch(hl.dsp.focus({monitor="WAYLAND-1"}))'
python3 /lab/fixture.py other &
export OFALL_OTHER_PID=$!
wait_for_focus "$OFALL_OTHER_PID"
hyprctl eval 'hl.dispatch(hl.dsp.focus({monitor="WAYLAND-2"}))'
NO_AT_BRIDGE=0 python3 /lab/fixture.py target &
export OFALL_TARGET_PID=$!
wait_for_focus "$OFALL_TARGET_PID"
printf "%s\n" "$OFALL_TARGET_PID" "$OFALL_OTHER_PID" >/tmp/fixture-pids
run_probe /opt/omarchy_brain portal_lifecycle
# The panel must not switch on desktop accessibility or read an app-wide
# tree for a single-window share. These calls address only the private bus.
a11y=(gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus)
"${a11y[@]}" --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<false>' >/dev/null
QT_QPA_PLATFORM=offscreen python3 /lab/panel_test.py
"${a11y[@]}" --method org.freedesktop.DBus.Properties.Get org.a11y.Status IsEnabled | grep -F '<false>'
"${a11y[@]}" --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' >/dev/null
run_probe /opt/omarchy_brain private_window_dry_run
stop_portals
if [[ ${OFALL_VISION:-} == 1 ]]; then
    timeout -k 2s 60s /opt/brain/bin/python /lab/model.py /tmp/model-a.jpg /tmp/model-b.jpg
fi
