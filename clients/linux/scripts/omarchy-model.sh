#!/usr/bin/env bash
# Only prepare downloads public model files. Inference runs offline in a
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

prepare() {
    local weights=https://huggingface.co/ggml-org/SmolVLM-256M-Instruct-GGUF/resolve/b9e4379657e1450d04d02eec8e345667265b0a00
    local release=https://github.com/ggml-org/llama.cpp/releases/download/b13356
    local digest file url
    mkdir -p "$model"
    cd "$model"
    while read -r digest file; do
        case "$file" in
            llama-*.tar.gz) url="$release/$file" ;;
            *.gguf) url="$weights/$file" ;;
            *) exit 2 ;;
        esac
        if [[ -f $file ]] && printf '%s  %s\n' "$digest" "$file" | "${low[@]}" sha256sum --check --status; then
            continue
        fi
        echo "Fetching $file" >&2
        "${low[@]}" curl -q --proto '=https' --proto-redir '=https' --fail --silent --show-error \
            --location --retry 1 --connect-timeout 12 --max-time 300 --limit-rate 6M \
            --max-filesize 176000000 --output "$file.part" "$url"
        printf '%s  %s\n' "$digest" "$file.part" | "${low[@]}" sha256sum --check
        mv "$file.part" "$file"
    done <"$lab/model.sha256"
}

case "${1:-test}" in
    prepare) prepare; exit 0 ;;
    verify) cd "$model"; exec "${low[@]}" sha256sum -c --strict "$lab/model.sha256" ;;
    test) ;;
    *) echo "Usage: $0 [prepare|verify|test]" >&2; exit 2 ;;
esac

if [[ ! -x "$cache/brain/bin/python" || ! -d "$model" ]]; then
    echo "Run clients/linux/scripts/omarchy-lab.sh prepare and $0 prepare first" >&2
    exit 2
fi

exec "${low[@]}" timeout -k 3s 60s bwrap --unshare-all --new-session --die-with-parent --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 \
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --ro-bind "$model" /model \
    --ro-bind "$lab/model.py" /lab/model.py --ro-bind "$lab/model.sha256" /lab/model.sha256 \
    --ro-bind "$cache/brain" /opt/brain --ro-bind "$PWD/src/freefall" /opt/src/freefall \
    --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv OFALL_MODEL_LAB 1 \
    --setenv PYTHONPATH /opt/src --setenv PYTHONDONTWRITEBYTECODE 1 \
    --chdir /tmp /opt/brain/bin/python /lab/model.py
