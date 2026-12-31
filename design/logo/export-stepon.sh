#!/usr/bin/env bash
# Rebuild the desktop, window, toolbar and Windows icons from VectorCraft.
set -euo pipefail
# The Windows installer does not add VectorCraft to PATH.
PATH="$PATH:/c/Program Files/ArtCraft/VectorCraft"
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for size in 16 24 32 48 64 128 256; do
    vectorcraft-cli run --in design/logo/stepon.vectorcraft --width "$size" --export "$work/$size.png"
done
magick "$work/64.png" -depth 8 rgba:- | gzip -n -9 > "$work/stepon-64.rgba.gz"
magick "$work"/{16,24,32,48,64,128,256}.png "$work/stepon.ico"
cp "$work/256.png" assets/logo/stepon-256.png
cp "$work"/stepon* assets/logo/
