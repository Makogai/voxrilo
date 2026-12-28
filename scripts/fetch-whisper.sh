#!/bin/sh
# Fetches the pinned whisper.cpp source and verifies the commit.
set -eu
tag=v1.9.6
commit=96ec4d9823e9d0211944172da35f9f29134af990
target="$(dirname "$0")/../third_party/whisper.cpp"
[ -d "$target" ] || git clone -q --depth 1 --branch "$tag" https://github.com/ggml-org/whisper.cpp "$target"
[ "$(git -C "$target" rev-parse HEAD)" = "$commit" ] || { echo "whisper.cpp is not at $commit" >&2; exit 1; }
