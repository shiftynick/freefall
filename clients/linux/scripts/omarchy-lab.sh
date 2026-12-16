#!/usr/bin/env bash
# Omarchy integration lab. Only "prepare" may fetch dependencies.
set -euo pipefail
umask 077
ulimit -c 0
cd "$(dirname "$0")/../../.."
# Only an explicit app launch opens the control window. Its child receives
# JSON on stdin. No Wayland or D-Bus socket crosses into the worker.
if [[ ${1:-} == app ]]; then
    exec /usr/bin/python3 -B clients/linux/preview/workbench.py
fi
if [[ ${1:-} == workspace || ${1:-} == notes ]]; then
    exec 3<&0
fi
exec </dev/null
cache="$PWD/.scratch/omarchy"
lab="$PWD/clients/linux/omarchy"
mkdir -p "$cache"/{target,cargo,uv}
export CARGO_HOME="$cache/cargo"
export UV_CACHE_DIR="$cache/uv" UV_CONCURRENT_DOWNLOADS=3 UV_CONCURRENT_INSTALLS=2
low=(nice -n 15 ionice -c 3)

# Use a single installed toolchain. Don't switch the user's rustup/mise default.
if [[ -x "$HOME/.cargo/bin/rustup" ]]; then
    cargo=$("$HOME/.cargo/bin/rustup" which --toolchain stable cargo)
else
    cargo=$(command -v cargo)
fi
rust=$(dirname "$(dirname "$(realpath "$cargo")")")
export PATH="$rust/bin:$PATH"
extra=()
limit=105s
case "${1:-test}" in
    prepare)
        "${low[@]}" "$cargo" fetch --locked --manifest-path clients/Cargo.toml --target x86_64-unknown-linux-gnu
        "${low[@]}" uv --no-config venv --allow-existing --python /usr/bin/python3 "$cache/brain"
        "${low[@]}" uv --no-config pip install --python "$cache/brain/bin/python" --only-binary :all: -r pyproject.toml
        exit 0
        ;;
    test) ;;
    vision)
        clients/linux/scripts/omarchy-model.sh verify
        extra=(--ro-bind "$cache/model" /model --setenv OFALL_VISION 1)
        ;;
    tasks)
        clients/linux/scripts/omarchy-model.sh verify-tasks
        extra=(--ro-bind "$cache/model" /model --setenv OFALL_TASKS 1)
        ;;
    workspace|app-test|notes|notes-test)
        clients/linux/scripts/omarchy-model.sh verify-tasks >&2
        extra=(--ro-bind "$cache/model" /model --setenv OFALL_TASKS 1 --setenv OFALL_WORKSPACE 1)
        limit=260s
        if [[ $1 == notes || $1 == notes-test ]]; then
            extra+=(--setenv OFALL_NOTES 1 --ro-bind /etc/libreoffice /etc/libreoffice)
            if [[ $1 == notes-test ]]; then
                case "${2:-write}" in
                    write|read|decline|replay|scope|changed|invalid) extra+=(--setenv OFALL_NOTES_TEST "${2:-write}") ;;
                    *) echo "Choose write, read, decline, replay, scope, changed or invalid." >&2; exit 2 ;;
                esac
            fi
        fi
        if [[ $1 == app-test || $1 == notes-test ]]; then
            extra+=(--setenv OFALL_APP_TEST 1 --ro-bind "$PWD/assets/freefall-logo-dark.png" /opt/logo.png)
        fi
        ;;
    *) echo "Usage: $0 [prepare|test|vision|tasks|app|app-test|notes-test]" >&2; exit 2 ;;
esac
if [[ ! -x "$cache/brain/bin/python" ]]; then
    echo "Run $0 prepare once to populate .scratch/omarchy" >&2
    exit 2
fi

# The compositor needs DMA-BUF. Pass only a render node, never KMS or a seat.
gpu=${OFALL_RENDER_NODE:-}
if [[ -z $gpu ]]; then
    for path in /sys/class/drm/renderD*; do
        [[ -e "$path/device/vendor" ]] || continue
        if [[ $(<"$path/device/vendor") == 0x8086 ]]; then
            gpu=/dev/dri/${path##*/}
            break
        fi
    done
fi
if [[ ! $gpu =~ ^/dev/dri/renderD[0-9]+$ || ! -c $gpu || -L $gpu || ! -w $gpu ]]; then
    echo 'No usable Intel render node. Select a Mesa device via OFALL_RENDER_NODE=/dev/dri/renderD<n>.' >&2
    exit 2
fi
node="/sys/class/drm/${gpu##*/}"
device=$(realpath -e "$node/device")
render=$(realpath -e "$node")
devno=$(<"$node/dev")
[[ $device == /sys/devices/* && $render == "$device/drm/"* && $devno == 226:* ]]

# No network or session sockets. Build scripts see just the Rust workspace
# and toolchain, with writable Cargo caches restricted to this checkout.
box=(bwrap --unshare-all --new-session --die-with-parent --clearenv
     --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64
     --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run
     --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv PATH /usr/bin)
build=("${low[@]}" "${box[@]}" --ro-bind "$rust" /rust --ro-bind "$PWD/clients" /src/clients
       --bind "$cache/cargo" /cargo --bind "$cache/target" /target
       --setenv CARGO_HOME /cargo --setenv CARGO_TARGET_DIR /target --setenv CARGO_BUILD_JOBS 2
       --setenv CARGO_PROFILE_TEST_DEBUG 0 --setenv CARGO_PROFILE_DEV_DEBUG 0
       --setenv PATH /rust/bin:/usr/bin --chdir /src/clients)
bins=(--ro-bind "$PWD/clients/linux/preview" /opt/preview)
if [[ ${1:-} == notes || ${1:-} == notes-test ]]; then
    tests=(omarchy_notes)
    targets=(--test omarchy_notes)
elif [[ ${1:-} == workspace || ${1:-} == app-test ]]; then
    # Build directly from this invocation. A second open window must not
    # race another build for a shared list of test binaries.
    tests=(omarchy_tasks)
    targets=(--test omarchy_tasks)
else
    tests=(omarchy_atspi omarchy_brain omarchy_qt omarchy_takeover omarchy_tasks omarchy_web)
    targets=(--tests)
    "${build[@]}" cargo test --frozen --features pipewire -p freefall-linux -p freefall-client-core --lib --test session_fake --quiet
fi
catalog=$(mktemp "$cache/binaries.XXXXXX")
trap 'rm -f "$catalog"' EXIT
"${build[@]}" cargo test --frozen --features pipewire -p freefall-linux "${targets[@]}" --no-run \
    --message-format=json-render-diagnostics >"$catalog"

if [[ ${#tests[@]} -gt 1 ]]; then
    client=$(jq -er 'select(.target.name=="freefall-linux" and .profile.test==false and .executable) | .executable' "$catalog")
    [[ $client == /target/debug/freefall-linux ]] || exit 2
    bins+=(--ro-bind "$cache$client" /opt/freefall-linux)
fi
for test in "${tests[@]}"; do
    exe=$(jq -er --arg name "$test" 'select(.target.name==$name and .profile.test and .executable) | .executable' "$catalog")
    [[ $exe =~ ^/target/debug/deps/${test}-[a-f0-9]+$ ]] || exit 2
    bins+=(--ro-bind "$cache$exe" "/opt/$test")
done
rm -f "$catalog"
trap - EXIT
if [[ ${1:-} == workspace || ${1:-} == notes ]]; then
    exec 0<&3 3<&-
fi

exec "${low[@]}" timeout -k 3s "$limit" "${box[@]}" "${bins[@]}" "${extra[@]}" \
    --dev-bind "$gpu" "$gpu" --ro-bind "$device" "$device" --dir /sys/bus/pci \
    --symlink "$render" "/sys/dev/char/$devno" --symlink "$render" "$node" \
    --ro-bind /etc/fonts /etc/fonts \
    --ro-bind /etc/ld.so.cache /etc/ld.so.cache --ro-bind /etc/os-release /etc/os-release \
    --ro-bind "$lab" /lab --ro-bind "$PWD/clients/scripts/fake_brain.py" /opt/fake_brain.py \
    --ro-bind "$PWD/clients/linux/fixtures/gtk_fixture.py" /opt/gtk_fixture.py \
    --ro-bind "$cache/brain" /opt/brain --ro-bind "$PWD/src/freefall" /opt/src/freefall \
    --setenv FREEFALL_PYTHON /opt/brain/bin/python --setenv PYTHONPATH /opt/src --setenv PYTHONDONTWRITEBYTECODE 1 \
    --dir /fixture --setenv HOME /fixture --setenv USER fixture --setenv LOGNAME fixture \
    --setenv OFALL_LAB 1 --setenv OFALL_RENDER_NODE "$gpu" --setenv XDG_RUNTIME_DIR /run/ofall \
    --setenv XDG_SESSION_TYPE wayland --setenv LP_NUM_THREADS 2 --setenv SHELL /bin/bash \
    --chdir /tmp /bin/bash /lab/session.sh
