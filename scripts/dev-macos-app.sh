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
NEED_HOST_BUILD=0
if [[ ! -x "$HOST_BIN" ]] \
  || [[ "$(nm -gU "$HOST_BIN" 2>/dev/null | grep -c "echo_macos_mic_auth_status" || true)" -eq 0 ]] \
  || [[ "$(nm -gU "$HOST_BIN" 2>/dev/null | grep -c "SherpaOnnxCreateOfflineRecognizer" || true)" -eq 0 ]] \
  || [[ -n "$(find "$ROOT/ext/echo-native/src" "$ROOT/ext/echo-native/Cargo.toml" "$ROOT/ext/echo-native/build.rs" -type f -newer "$HOST_BIN" 2>/dev/null | head -n 1)" ]]; then
  NEED_HOST_BUILD=1
fi

if [[ "$NEED_HOST_BUILD" -eq 1 ]]; then
  echo "Building updated macOS native host ($HOST_BIN)..."
  if [[ ! -f "$ROOT/.nsh/rust-describe/Cargo.toml" ]]; then
    "$NSH" check
  fi
  PATH="$HOME/.cargo/bin:$PATH" \
  CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
  RAYON_NUM_THREADS="${RAYON_NUM_THREADS:-2}" \
    cargo build \
      --manifest-path "$ROOT/.nsh/rust-describe/Cargo.toml" \
      -p nsh-app-echo-native-macos-host \
      --target-dir "$ROOT/target"
fi

APP_BUNDLE="$ROOT/.nsh/dev/EchoDev.app"
APP_BIN="$APP_BUNDLE/Contents/MacOS/EchoDev"
PLIST="$APP_BUNDLE/Contents/Info.plist"
ENTITLEMENTS="$ROOT/.nsh/dev/entitlements.plist"

if [[ ! -x "$APP_BIN" || "$HOST_BIN" -nt "$APP_BIN" || ! -f "$PLIST" ]]; then
  mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"
  cp "$HOST_BIN" "$APP_BIN"
  chmod +x "$APP_BIN"

  if [[ -f "$ROOT/package/macos/Echo.app/Contents/Resources/AppIcon.icns" ]]; then
    cp "$ROOT/package/macos/Echo.app/Contents/Resources/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
  fi

  cat > "$PLIST" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>EchoDev</string>
	<key>CFBundleIdentifier</key>
	<string>dev.echo.app.dev</string>
	<key>CFBundleName</key>
	<string>Echo Dev</string>
	<key>CFBundleDisplayName</key>
	<string>Echo Dev</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>CFBundleVersion</key>
	<string>1</string>
	<key>CFBundleSupportedPlatforms</key>
	<array>
		<string>MacOSX</string>
	</array>
	<key>LSMinimumSystemVersion</key>
	<string>14.2</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>NSMicrophoneUsageDescription</key>
	<string>Echo 需要访问麦克风以录制音频并生成实时字幕。</string>
	<key>NSAudioCaptureUsageDescription</key>
	<string>Echo 需要录制系统播放的音频，以转写电脑声音并消除麦克风中的回声。</string>
	<key>NSSpeechRecognitionUsageDescription</key>
	<string>Echo 使用语音识别以生成实时字幕。</string>
</dict>
</plist>
EOF

  cat > "$ENTITLEMENTS" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>com.apple.security.device.audio-input</key>
	<true/>
</dict>
</plist>
EOF

  codesign --force --sign - --entitlements "$ENTITLEMENTS" "$APP_BUNDLE" >/dev/null
fi

if [[ "$PREPARE_ONLY" -eq 1 ]]; then
  echo "Prepared dev bundle: $APP_BUNDLE"
  exit 0
fi

cd "$ROOT"
"$NSH" dev --server-only --port "$PORT" &
SERVER_PID=$!

cleanup() {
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

open -n -W "$APP_BUNDLE" --args \
  --dev-server "ws://127.0.0.1:${PORT}/ws" \
  --name "Echo Dev" \
  --app-id "dev.echo.app.dev" \
  -ApplePersistenceIgnoreState YES \
  --icon "$ROOT/assets/logo.png"
