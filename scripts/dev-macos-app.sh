#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NSH="${NSH:-$(command -v nsh 2>/dev/null || echo "$HOME/.local/bin/nsh")}"
PORT="${PORT:-8790}"
PREPARE_ONLY=0

if [[ -z "${SHERPA_ONNX_LIB_DIR:-}" ]]; then
  AUTO_LIB_DIR="$(find "$ROOT/third_party/sherpa-onnx" -maxdepth 2 -type d -name lib 2>/dev/null | head -n 1 || true)"
  if [[ -n "$AUTO_LIB_DIR" ]]; then
    export SHERPA_ONNX_LIB_DIR="$AUTO_LIB_DIR"
  fi
fi

for arg in "$@"; do
  case "$arg" in
    --prepare-only) PREPARE_ONLY=1 ;;
  esac
done

HOST_BIN="$ROOT/target/debug/nsh-app-echo-native-macos-host"
# Cargo fingerprints include path dependencies, build.rs inputs and the embedded
# model. A source-directory timestamp check misses changed or removed plugins.
MANIFEST="$ROOT/.nsh/rust-describe/Cargo.toml"
if [[ ! -f "$MANIFEST" ]]; then
  (cd "$ROOT" && "$NSH" check)
fi
PATH="$HOME/.cargo/bin:$PATH" \
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
RAYON_NUM_THREADS="${RAYON_NUM_THREADS:-2}" \
  cargo build --manifest-path "$MANIFEST" -p nsh-app-echo-native-macos-host --target-dir "$ROOT/target"

APP_BUNDLE="$ROOT/.nsh/dev/EchoDev.app"
# macOS ships a bash whose -nt comparison can miss two rebuilds within one
# second. Check nanosecond timestamps and record success only after signing.
python3 - "$ROOT" "$HOST_BIN" "$APP_BUNDLE" <<'PY'
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys

root, host, bundle = map(Path, sys.argv[1:])
contents = bundle / "Contents"
binary = contents / "MacOS/EchoDev"
plist = contents / "Info.plist"
entitlements = bundle.parent / "entitlements.plist"
stamp = bundle.parent / "signed"
icon = root / "package/macos/Echo.app/Contents/Resources/AppIcon.icns"
manifest = root / "nsh.json"
inputs = [manifest, host, root / "scripts/dev-macos-app.sh"]
if icon.is_file():
    inputs.append(icon)
if stamp.is_file() and os.access(binary, os.X_OK) and plist.is_file() and entitlements.is_file():
    if max(p.stat().st_mtime_ns for p in inputs) <= stamp.stat().st_mtime_ns:
        sys.exit(0)

binary.parent.mkdir(parents=True, exist_ok=True)
(contents / "Resources").mkdir(exist_ok=True)
shutil.copy(host, binary)
if icon.is_file():
    shutil.copy(icon, contents / "Resources")
app = json.loads(manifest.read_text())
plist.write_bytes(plistlib.dumps({
    **app["macos"]["infoPlist"],
    "CFBundleDevelopmentRegion": "en",
    "CFBundleExecutable": "EchoDev",
    "CFBundleIdentifier": app["id"] + ".dev",
    "CFBundleName": "Echo Dev",
    "CFBundleDisplayName": "Echo Dev",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": app["version"],
    "CFBundleVersion": str(app["build"]),
    "CFBundleSupportedPlatforms": ["MacOSX"],
    "NSHighResolutionCapable": True,
    "NSPrincipalClass": "NSApplication",
    "CFBundleIconFile": "AppIcon",
}))
entitlements.write_bytes(plistlib.dumps(app["macos"]["entitlements"]))
subprocess.run(["codesign", "--force", "--sign", "-", "--entitlements", entitlements, bundle], check=True)
stamp.touch()
PY

if [[ "$PREPARE_ONLY" -eq 1 ]]; then
  echo "Prepared dev bundle: $APP_BUNDLE"
  exit 0
fi

cd "$ROOT"
"$NSH" dev --server-only --port "$PORT" &
SERVER_PID=$!
LOG_PID=""

cleanup() {
  if [[ -n "$LOG_PID" ]]; then
    kill "$LOG_PID" 2>/dev/null || true
    wait "$LOG_PID" 2>/dev/null || true
  fi
  if kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
}
trap cleanup INT TERM EXIT

ready=0
for _ in $(seq 1 60); do
  if nc -z 127.0.0.1 "$PORT" 2>/dev/null; then
    ready=1
    break
  fi
  sleep 0.25
done

if [[ "$ready" -ne 1 ]]; then
  echo "Error: NSH dev server failed to start on port $PORT." >&2
  exit 1
fi

# LaunchServices discards stderr by default, including the IST timing trace.
set -- -n -W
if [[ "${ECHO_IST_TIMING:-}" == 1 ]]; then
  log=$(mktemp "$ROOT/.nsh/dev/stderr.XXXXXX")
  echo "EchoDev stderr: $log"
  tail -n +1 -f "$log" &
  LOG_PID=$!
  set -- "$@" --env ECHO_IST_TIMING=1 --stderr "$log"
fi

open "$@" "$APP_BUNDLE" --args \
  --dev-server "ws://127.0.0.1:${PORT}/ws" \
  --name "Echo Dev" \
  --app-id "dev.echo.app.dev" \
  -ApplePersistenceIgnoreState YES \
  --icon "$ROOT/assets/logo.png"
