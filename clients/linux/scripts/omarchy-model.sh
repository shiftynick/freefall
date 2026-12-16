#!/usr/bin/env bash
# Only preparation downloads public model files. Inference runs offline in a
# fresh namespace without any host desktop sockets, hardware, or model keys.
set -euo pipefail
umask 077
ulimit -c 0
exec </dev/null
cd "$(dirname "$0")/../../.."
cache="$PWD/.scratch/omarchy"
lab="$PWD/clients/linux/omarchy"
model="$cache/model"
low=(nice -n 15 ionice -c 3)

manifest="$lab/model.sha256"
case "${1:-test}" in
    prepare-tasks|verify-tasks|score-tasks|planner-test|notes-plan-test) manifest="$lab/tasks.sha256" ;;
esac

prepare() {
    local weights=https://huggingface.co/ggml-org/SmolVLM-256M-Instruct-GGUF/resolve/b9e4379657e1450d04d02eec8e345667265b0a00
    local release=https://github.com/ggml-org/llama.cpp/releases/download/b13356
    local planner=https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67
    local digest file url
    mkdir -p "$model"
    cd "$model"
    while read -r digest file; do
        case "$file" in
            llama-*.tar.gz) url="$release/$file" ;;
            qwen*.gguf) url="$planner/$file" ;;
            *.gguf) url="$weights/$file" ;;
            *) exit 2 ;;
        esac
        if [[ -f $file ]] && printf '%s  %s\n' "$digest" "$file" | "${low[@]}" sha256sum --check --status; then
            continue
        fi
        echo "Fetching $file" >&2
        "${low[@]}" curl -q --proto '=https' --proto-redir '=https' --fail --silent --show-error \
            --location --retry 1 --connect-timeout 12 --max-time 300 --limit-rate 4M \
            --max-filesize 491400032 --output "$file.part" "$url"
        printf '%s  %s\n' "$digest" "$file.part" | "${low[@]}" sha256sum --check
        mv "$file.part" "$file"
    done <"$manifest"
}

entry=/lab/model.py
extra=()
case "${1:-test}" in
    prepare|prepare-tasks) prepare; exit 0 ;;
    verify|verify-tasks) cd "$model"; exec "${low[@]}" sha256sum -c --strict "$manifest" ;;
    score-tasks|planner-test|notes-plan-test)
        entry=/lab/routing.py
        extra=(--ro-bind "$lab/tasks.sha256" /lab/tasks.sha256 --ro-bind "$lab/routing.py" "$entry")
        if [[ $1 == notes-plan-test ]]; then
            entry=/lab/notes_plan_test.py
            extra+=(--ro-bind "$lab/notes_plan.py" /lab/notes_plan.py --ro-bind "$lab/notes_plan_test.py" "$entry")
        elif [[ $1 == planner-test ]]; then
            entry=/lab/planner_test.py
            extra+=(--ro-bind "$lab/planner.py" /lab/planner.py --ro-bind "$lab/planner_test.py" "$entry")
        fi
        ;;
    test) ;;
    *) echo "Usage: $0 [prepare|verify|test|prepare-tasks|verify-tasks|score-tasks|planner-test|notes-plan-test]" >&2; exit 2 ;;
esac

if [[ ! -x "$cache/brain/bin/python" || ! -d "$model" ]]; then
    echo "Prepare the lab and model cache first. See clients/linux/omarchy/model.md" >&2
    exit 2
fi

exec "${low[@]}" timeout -k 3s 60s bwrap --unshare-all --new-session --die-with-parent --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 \
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --ro-bind "$model" /model \
    --ro-bind "$lab/model.py" /lab/model.py --ro-bind "$lab/model.sha256" /lab/model.sha256 \
    --ro-bind "$cache/brain" /opt/brain --ro-bind "$PWD/src/freefall" /opt/src/freefall \
    --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv OFALL_MODEL_LAB 1 \
    --setenv PYTHONPATH /opt/src --setenv PYTHONDONTWRITEBYTECODE 1 \
    "${extra[@]}" --chdir /tmp /opt/brain/bin/python "$entry"
