"""Exercise --prepare-only in a throwaway workspace with real Cargo fingerprints."""
from pathlib import Path
import itertools
import json
import os
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile


def put(path, text, *, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    if executable:
        path.chmod(0o755)


def verify(root):
    manifest = json.loads(Path("nsh.json").read_text())
    script = root / "scripts/dev-macos-app.sh"
    script.parent.mkdir()
    shutil.copy2(script.relative_to(root), script)
    source = root / ".nsh/rust-describe"
    host = "nsh-app-echo-native-macos-host"
    put(source / "Cargo.toml", f'[package]\nname="{host}"\nversion="0.1.0"\nedition="2024"\n')
    inputs = ["ext/echo-native/src/audio/macos_perm.m", "crates/asr-provider/src/lib.rs",
              "assets/gtcrn/gtcrn_simple.onnx", "crates/iflytek/src/echo_asr_plugin.rs"]
    # Stand in for a host whose executable changes when any embedded source changes.
    includes = ", ".join(f'include_str!("../../../{p}")' for p in inputs)
    put(source / "src/main.rs", 'fn main(){println!("{}", [' + includes + '].join("|"));}\n')
    values = dict.fromkeys(inputs, "initial")
    for path, value in values.items():
        put(root / path, value)

    # The test validates the unsigned bundle. No signing identity or NSH session needed.
    put(root / "bin/codesign", "#!/bin/sh\nexit 0\n", executable=True)
    env = {**os.environ, "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
           "CARGO_NET_OFFLINE": "true"}
    env.pop("CARGO_TARGET_DIR", None)
    contents = root / ".nsh/dev/EchoDev.app/Contents"
    binary = contents / "MacOS/EchoDev"
    for index, changed in enumerate([None, *inputs, None]):
        if changed:
            values[changed] = f"updated {index}"
            put(root / changed, values[changed])
        # Include a metadata-only update when the binary is unchanged.
        if not changed:
            manifest["macos"]["infoPlist"]["NSAudioCaptureUsageDescription"] = f"test {index}"
            put(root / "nsh.json", json.dumps(manifest))
        subprocess.run([script, "--prepare-only"], cwd=root, env=env,
                       check=True, stdout=subprocess.DEVNULL)
        got = subprocess.check_output([binary], text=True).strip()
        assert got == "|".join(values.values()), (changed, got)
        info = plistlib.loads((contents / "Info.plist").read_bytes())
        assert info["CFBundleIdentifier"] == manifest["id"] + ".dev"
        for key, value in manifest["macos"]["infoPlist"].items():
            assert info[key] == value, key
        entitlements = plistlib.loads((root / ".nsh/dev/entitlements.plist").read_bytes())
        assert entitlements == manifest["macos"]["entitlements"]
    print("Dev bundle tracks host sources, dependencies, assets, plugin and permissions")


def check_capture_metadata(root):
    """Link the real bridge with the release runner's runtime and read only bundle metadata."""
    if sys.platform != "darwin":
        return
    manifest = json.loads(Path("nsh.json").read_text())["macos"]["infoPlist"]
    contents = root / "Probe.app/Contents"
    binary = contents / "MacOS/Probe"
    binary.parent.mkdir(parents=True)
    probe = root / "main.m"
    put(probe, """#import <Foundation/Foundation.h>
int echo_macos_has_mic_usage_desc(void);
int echo_macos_system_audio_capture_status(void);
int main(void) {
    @autoreleasepool {
        printf("%d %d\\n", echo_macos_has_mic_usage_desc(), echo_macos_system_audio_capture_status());
    }
}
""")
    subprocess.run(["clang", "-fobjc-arc", "-nodefaultlibs", "-lSystem", "-lobjc",
                    "-mmacosx-version-min=" + manifest["LSMinimumSystemVersion"],
                    "-framework", "Foundation", "-framework", "AVFoundation",
                    "-framework", "CoreAudio", "-framework", "IOKit",
                    "ext/echo-native/src/audio/macos_perm.m", probe, "-o", binary], check=True)
    supported = tuple(map(int, platform.mac_ver()[0].split(".")[:2])) >= (14, 6)
    for mic, system in itertools.product([None, "", 42, "Audio"], repeat=2):
        info = {"CFBundleExecutable": "Probe", "CFBundlePackageType": "APPL"}
        for key, val in (("NSMicrophoneUsageDescription", mic), ("NSAudioCaptureUsageDescription", system)):
            if val is not None:
                info[key] = val
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        actual = subprocess.check_output([binary], text=True).split()
        expected = [int(mic == "Audio"), (1 if system == "Audio" else -1) if supported else 0]
        assert list(map(int, actual)) == expected, (info, actual)
    print("Release bridge linked and 16 capture metadata combinations verified")


def check_plugin_switch(root):
    """Two pre-existing worktrees share Cargo artifacts but have different plugins."""
    entry = Path("crates/iflytek/src/echo_asr_plugin.rs")
    for checkout in ("plain", "plugin"):
        workspace = root / checkout
        (workspace / "crates").mkdir(parents=True)
        if checkout == "plugin":
            put(workspace / entry, "")
        crate = workspace / "ext/echo-native"
        put(crate / "Cargo.toml", """[package]
name = "echo-native"
version = "0.1.0"
edition = "2024"
[workspace]
[target.'cfg(target_os = "macos")'.build-dependencies]
cc = "1.2"
""")
        put(crate / "src/audio/macos_perm.m", "void fixture(void) {}")
        put(crate / "src/main.rs", 'fn main(){println!("{}",cfg!(echo_iflytek));}')
        shutil.copy2("ext/echo-native/build.rs", crate / "build.rs")

    env = {**os.environ, "CARGO_NET_OFFLINE": "true", "CARGO_TARGET_DIR": str(root / "shared")}
    for checkout in ("plain", "plugin", "plain", "plugin", "plugin"):
        workspace = root / checkout
        actual = subprocess.check_output(["cargo", "run", "--quiet"],
                                         cwd=workspace / "ext/echo-native", env=env, text=True)
        assert actual.strip() == str((workspace / entry).is_file()).lower(), checkout
    print("Plugin presence follows the active checkout even with a shared target directory")


with tempfile.TemporaryDirectory(prefix="echo dev ") as tmp:
    check_capture_metadata(Path(tmp))
    verify(Path(tmp))
    check_plugin_switch(Path(tmp))
