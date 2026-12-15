# Sourced by session.sh inside the lab only.
if [[ ${OFALL_LAB:-} != 1 || ${XDG_RUNTIME_DIR:-} != /run/ofall ||
      ${WAYLAND_DISPLAY:-} != wayland-2 || -n ${DISPLAY:-} || -n ${WAYLAND_SOCKET:-} ||
      ${DBUS_SESSION_BUS_ADDRESS:-} != unix:path=/run/ofall/bus ||
      ${HOME:-} != /fixture || -e /run/user || -e /dev/input || -e /dev/snd || $PWD != /tmp ||
      ${BASH_SOURCE[0]} != /lab/web.sh ]]; then
    echo "Use the isolated Omarchy lab launcher" >&2
    exit 2
fi

# Announce accessibility before either browser creates its renderer.
web_fixture() (
    local browser=$1 pid foreground ready=0
    local flags=(--ozone-platform=wayland --force-renderer-accessibility=complete --disable-gpu
        --user-data-dir="/tmp/$browser-profile" --disable-background-networking --no-first-run --no-default-browser-check)
    export ACCESSIBILITY_ENABLED=1
    if [[ $browser == chromium ]]; then
        chromium "${flags[@]}" --app=file:///lab/web.html >"$browser.log" 2>&1 &
    else
        electron43 "${flags[@]}" /lab/web.cjs >"$browser.log" 2>&1 &
    fi
    pid=$!
    for _ in {1..120}; do
        if hyprctl -j clients | jq -e --argjson pid "$pid" 'any(.[]; .pid==$pid and .title=="Web fixture ready")' >/dev/null; then
            ready=1
            break
        fi
        kill -0 "$pid" 2>/dev/null || break
        sleep .05
    done
    if (( ! ready )); then
        echo "$browser fixture failed to open" >&2
        tail -16 "$browser.log" >&2
        exit 1
    fi
    export OFALL_WEB_PID=$pid FREEFALL_OTHER_STATUS="/tmp/$browser-other.json"
    python3 /opt/gtk_fixture.py "$FREEFALL_OTHER_STATUS" --name freefall-other --color '#e02020' &
    foreground=$!
    for _ in {1..100}; do [[ -s $FREEFALL_OTHER_STATUS ]] && break; sleep .04; done
    echo "Checking $browser with a focused GTK window"
    run_probe /opt/omarchy_web web_background
    kill "$foreground" "$pid"
    wait "$foreground" "$pid" || true
)

gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
    --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' >/dev/null
web_fixture chromium
web_fixture electron
