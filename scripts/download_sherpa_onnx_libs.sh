#!/usr/bin/env bash
#
# Pre-fetch the prebuilt sherpa-onnx static native libraries used by echo-native
# into third_party/sherpa-onnx/ so Cargo/NSH builds work offline without hitting GitHub.
#
# Usage:
#   scripts/download_sherpa_onnx_libs.sh [--version <X.Y.Z>] [--os <linux|macos|windows>] [--arch <x86_64|aarch64>] [--dest <dir>]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

VERSION="${VERSION:-1.13.3}"
ARCH="${ARCH:-}"
OS="${OS:-}"
DEST="${DEST:-$REPO_ROOT/third_party/sherpa-onnx}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) VERSION="$2"; shift ;;
    --arch)    ARCH="$2"; shift ;;
    --os)      OS="$2"; shift ;;
    --dest)    DEST="$2"; shift ;;
    -h|--help)
      sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
      exit 0 ;;
    *) echo "Unknown argument: $1" >&2; exit 1 ;;
  esac
  shift
done

if [[ -z "$OS" ]]; then
  case "$(uname -s)" in
    Linux)  OS="linux" ;;
    Darwin) OS="macos" ;;
    MINGW*|MSYS*|CYGWIN*) OS="windows" ;;
    *) echo "Cannot detect OS from '$(uname -s)'; pass --os" >&2; exit 1 ;;
  esac
fi

if [[ -z "$ARCH" ]]; then
  case "$(uname -m)" in
    x86_64|amd64) ARCH="x86_64" ;;
    aarch64|arm64) ARCH="aarch64" ;;
    *) echo "Cannot detect arch from '$(uname -m)'; pass --arch" >&2; exit 1 ;;
  esac
fi

case "$OS:$ARCH" in
  linux:x86_64)   ARCHIVE="sherpa-onnx-v${VERSION}-linux-x64-static-lib.tar.bz2" ;;
  linux:aarch64)  ARCHIVE="sherpa-onnx-v${VERSION}-linux-aarch64-static-lib.tar.bz2" ;;
  macos:x86_64)   ARCHIVE="sherpa-onnx-v${VERSION}-osx-x64-static-lib.tar.bz2" ;;
  macos:aarch64)  ARCHIVE="sherpa-onnx-v${VERSION}-osx-arm64-static-lib.tar.bz2" ;;
  windows:x86_64) ARCHIVE="sherpa-onnx-v${VERSION}-win-x64-static-MT-Release-lib.tar.bz2" ;;
  *) echo "Unsupported target: $OS/$ARCH" >&2; exit 1 ;;
esac

STEM="${ARCHIVE%.tar.bz2}"
URL="https://github.com/k2-fsa/sherpa-onnx/releases/download/v${VERSION}/${ARCHIVE}"
LIB_DIR="$DEST/$STEM/lib"

if [[ -d "$LIB_DIR" ]] && ls "$LIB_DIR"/lib* >/dev/null 2>&1; then
  echo "sherpa-onnx static libs already present at $LIB_DIR"
  exit 0
fi

mkdir -p "$DEST"
ARCHIVE_PATH="$DEST/$ARCHIVE"
echo "Downloading $URL ..."
curl -fL --retry 5 --retry-delay 3 --retry-connrefused -C - -o "$ARCHIVE_PATH" "$URL"
echo "Extracting to $DEST ..."
tar -xjf "$ARCHIVE_PATH" -C "$DEST"
rm -f "$ARCHIVE_PATH"

echo "Ready: export SHERPA_ONNX_LIB_DIR=\"$LIB_DIR\""
