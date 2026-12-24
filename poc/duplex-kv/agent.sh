#!/bin/sh
set -eu
here="$(cd "$(dirname "$0")" && pwd -P)"
base="$(cd "$here/../../.." && pwd -P)"
assets=${KV_ASSETS:-"$base/local-trial"}
models=${KV_MODELS:-"$base/kv-models"}
if [ ! -x "$assets/.venv/bin/python" ] || [ ! -f "$models/build/libduplex.dylib" ]; then
    echo "Ressources locales absentes. Vérifie KV_ASSETS et KV_MODELS dans le README." >&2
    exit 1
fi
exec /usr/bin/env -i HOME="$HOME" PATH="$PATH" LANG="${LANG:-en_US.UTF-8}" \
    PYTHONPATH="$here/../../python:$base/roomkit/src:$assets/.mic-deps" HF_HUB_OFFLINE=1 \
    TOKENIZERS_PARALLELISM=false PYTHONDONTWRITEBYTECODE=1 \
    /usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)' \
    "$assets/.venv/bin/python" -u "$here/agent.py" "$assets" "$models" "$@"
