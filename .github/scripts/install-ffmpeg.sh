#!/usr/bin/env bash
# Installs a pinned static ffmpeg and ffprobe into a directory and puts it on PATH for the
# next workflow steps. Works on Linux and on Windows (Git Bash). No package manager is used,
# so the version is exactly the one below and the download is checked against its SHA-256.
#
# Usage: install-ffmpeg.sh <install-dir>
#
# crates/jacana/build.rs pins the same build for the `ffmpeg-vendored` feature: bump both.
#
# To bump the version, pick a tag that BtbN keeps (the last build of each month) and copy the
# digests GitHub reports for its assets:
#   gh api repos/BtbN/FFmpeg-Builds/releases/tags/<tag> \
#     --jq '.assets[] | select(.name | test("-(linux|win)(64|arm64)-gpl-[0-9.]+\\.(tar.xz|zip)$")) | "\(.name) \(.digest)"'
set -euo pipefail

dest=${1:?usage: install-ffmpeg.sh <install-dir>}

tag=autobuild-2026-10-31-12-59
case "$(uname -s)" in
  Linux)
    file=ffmpeg-n9.0.2-39-g7adfbe40dc-linux64-gpl-9.0.tar.xz
    sha256=73e29a56974ae5a651133a04584c7483b21afe941e17dc91d79814a758b608d3
    ;;
  MINGW* | MSYS* | CYGWIN*)
    file=ffmpeg-n9.0.2-39-g7adfbe40dc-win64-gpl-9.0.zip
    sha256=693f3e224bc184b40524a62ca47526cfebaf2504414021b92fe75f677ad868b9
    ;;
  *)
    echo "install-ffmpeg.sh: unsupported OS $(uname -s)" >&2
    exit 1
    ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

start=$SECONDS
curl --fail --location --silent --show-error --retry 3 \
  --output "$work/$file" \
  "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$file"
echo "downloaded $file in $((SECONDS - start)) s"

echo "$sha256  $work/$file" | sha256sum --check --strict -

case "$file" in
  *.tar.xz) tar -xJf "$work/$file" -C "$work" ;;
  *.zip) 7z x -y -bso0 -bsp0 -o"$work" "$work/$file" ;;
esac

mkdir -p "$dest"
cp "$work"/ffmpeg-*/bin/ffmpeg* "$work"/ffmpeg-*/bin/ffprobe* "$dest/"
echo "installed ffmpeg and ffprobe into $dest in $((SECONDS - start)) s"

if [ -n "${GITHUB_PATH:-}" ]; then
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) cygpath -w "$dest" >> "$GITHUB_PATH" ;;
    *) echo "$dest" >> "$GITHUB_PATH" ;;
  esac
fi
