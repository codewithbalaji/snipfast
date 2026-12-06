#!/usr/bin/env bash
# Dev-time only: fetch the two ocrs models into models/ (gitignored). The snip binary never uses the network.
# Models: Robert Knight, https://huggingface.co/robertknight/ocrs, licence CC-BY-SA-4.0.
# sha256 + sizes = git-LFS pointers at the commit below (2024-01-30), confirmed out of band (plan-m5 §7).
# Run before every `--features ocr` build: when the files match it prints "ok" and uses no network.
set -euo pipefail
command -v curl >/dev/null && command -v sha256sum >/dev/null || { echo "needs curl and sha256sum" >&2; exit 1; }
cd -- "$(dirname -- "$0")/.."
REV=df0edd170279ab971b53e094c627255a87e1a503
BASE="https://huggingface.co/robertknight/ocrs/resolve/$REV"
MODELS=(   # local name, remote name, sha256, size in bytes
  "text-detection.onnx   text-detection-ssfbcj81.onnx      c15df092060abe9417929b04eaf552b98946e15144036b3c83b09a3bf4d5d5a7 2518158"
  "text-recognition.onnx text-rec-checkpoint-s52qdbqt.onnx 3774cdfe8ba082a17c181d5ab0698f3ff2fd0def07cd2b9134faec9b1a191919 9713787"
)
umask 022
mkdir -p models
tmp=$(mktemp -d models/.fetch.XXXXXX)          # same filesystem: mv is an atomic rename
trap 'rm -rf -- "$tmp"' EXIT
good() { printf '%s  %s\n' "$1" "$2" | sha256sum -c --status -; }
todo=()
for m in "${MODELS[@]}"; do
  read -r name remote sum size <<<"$m"
  if [ -f "models/$name" ] && good "$sum" "models/$name"; then echo "ok   models/$name"; continue; fi
  # Redirects must be HTTPS (any host; the hash is what we trust). -q first: ignore ~/.curlrc.
  curl -q --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 \
       --max-filesize "$size" -o "$tmp/$name" -- "$BASE/$remote"
  good "$sum" "$tmp/$name" || { echo "sha256 mismatch for $remote; models/$name not installed" >&2; exit 1; }
  todo+=("$name")
done
for name in "${todo[@]}"; do mv -f -- "$tmp/$name" "models/$name"; echo "got  models/$name"; done
