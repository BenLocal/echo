#!/usr/bin/env bash
#
# Download Silero VAD and SenseVoice Small (INT8 + tokens.txt) models for Echo.
# SenseVoice uses its own built-in punctuation/ITN (no extra CT-Transformer punctuation model).
#
# Usage:
#   scripts/download_asr_models.sh [--dest <models_dir>]
set -euo pipefail

if [[ -n "${1:-}" ]]; then
  case "$1" in
    --dest) DEST="$2" ;;
    -h|--help)
      sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
      exit 0 ;;
    *) echo "Unknown argument: $1" >&2; exit 1 ;;
  esac
fi

if [[ -z "${DEST:-}" ]]; then
  if [[ -n "${ECHO_DATA_DIR:-}" ]]; then
    DEST="$ECHO_DATA_DIR/models"
  elif [[ "$(uname -s)" == "Darwin" ]]; then
    DEST="$HOME/Library/Application Support/dev.echo.app/models"
  else
    DEST="${XDG_DATA_HOME:-$HOME/.local/share}/dev.echo.app/models"
  fi
fi

BASE="${ASR_MODELS_BASE_URL:-https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models}"
SENSE_VOICE_RELEASE="${SENSE_VOICE_MODEL:-sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17}"

mkdir -p "$DEST/sensevoice-small"

dl() {
  local url="$1" out="$2"
  curl -fL --retry 5 --retry-delay 3 --retry-connrefused -C - -o "$out" "$url"
}

VAD="$DEST/silero_vad.onnx"
if [[ -f "$VAD" ]]; then
  echo "Silero VAD already present: $VAD"
else
  echo "Downloading silero_vad.onnx ..."
  dl "$BASE/silero_vad.onnx" "$VAD"
fi

SV_DIR="$DEST/sensevoice-small"
if [[ -f "$SV_DIR/model.int8.onnx" && -f "$SV_DIR/tokens.txt" ]]; then
  echo "SenseVoice Small already present: $SV_DIR"
else
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  TARBALL="$TMP_DIR/$SENSE_VOICE_RELEASE.tar.bz2"
  echo "Downloading $SENSE_VOICE_RELEASE.tar.bz2 (~1 GB, resumable) ..."
  dl "$BASE/$SENSE_VOICE_RELEASE.tar.bz2" "$TARBALL"
  echo "Extracting model.int8.onnx & tokens.txt ..."
  tar -xjf "$TARBALL" -C "$TMP_DIR"
  cp "$TMP_DIR/$SENSE_VOICE_RELEASE/model.int8.onnx" "$SV_DIR/model.int8.onnx"
  cp "$TMP_DIR/$SENSE_VOICE_RELEASE/tokens.txt" "$SV_DIR/tokens.txt"
fi

echo "Echo ASR models ready under $DEST"
