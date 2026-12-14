"""Exercise --prepare-only in a throwaway workspace with real Cargo fingerprints."""
from pathlib import Path
import itertools
import json
import os
import platform
import plistlib
import random
import shutil
import subprocess
import sys
import tempfile
import time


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
            for name in ("iflytek", "another"):
                put(workspace / f"crates/{name}/src/echo_asr_plugin.rs",
                    'pub fn init() -> anyhow::Result<()> { println!("' + name + '"); Ok(()) }')
        crate = workspace / "ext/echo-native"
        put(crate / "Cargo.toml", """[package]
name = "echo-native"
version = "0.1.0"
edition = "2024"
[dependencies]
anyhow = "1"
[workspace]
[target.'cfg(target_os = "macos")'.build-dependencies]
cc = "1.2"
""")
        put(crate / "src/audio/macos_perm.m", "void fixture(void) {}")
        put(crate / "src/main.rs", """
mod plugins { include!(concat!(env!("OUT_DIR"), "/echo_asr_plugins.rs")); }
fn main() { plugins::init().unwrap(); }
""")
        shutil.copy2("ext/echo-native/build.rs", crate / "build.rs")

    env = {**os.environ, "CARGO_NET_OFFLINE": "true", "CARGO_TARGET_DIR": str(root / "shared")}
    for checkout in ("plain", "plugin", "plain", "plugin", "plugin"):
        workspace = root / checkout
        actual = subprocess.check_output(["cargo", "run", "--quiet"],
                                         cwd=workspace / "ext/echo-native", env=env, text=True)
        expected = ["another", "iflytek"] if (workspace / entry).is_file() else []
        assert actual.splitlines() == expected, checkout
    print("Plugin presence follows the active checkout even with a shared target directory")


def check_launch_stderr(root):
    """Verify afd95a2: ECHO_IST_TIMING forwards stderr via tail and cleans up background pids."""
    ws = root / "launch"
    script = ws / "scripts/dev-macos-app.sh"
    put(script, Path("scripts/dev-macos-app.sh").read_text(), executable=True)
    shutil.copy2("nsh.json", ws / "nsh.json")
    put(ws / ".nsh/rust-describe/Cargo.toml",
        '[package]\nname="nsh-app-echo-native-macos-host"\nversion="0.1.0"\nedition="2024"\n')
    put(ws / ".nsh/rust-describe/src/main.rs", "fn main() {}\n")
    bin_dir = ws / "bin"
    put(bin_dir / "codesign", "#!/bin/sh\nexit 0\n", executable=True)
    pid_file = ws / "nsh.pid"
    put(bin_dir / "nsh", f"""#!/bin/sh
echo $$ > "{pid_file}"
exec sleep 30
""", executable=True)
    put(bin_dir / "nc", f"""#!/bin/sh
test -f "{pid_file}"
""", executable=True)
    open_args = ws / "open_args.json"
    put(bin_dir / "open", f"""#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
args = sys.argv[1:]
Path({str(open_args)!r}).write_text(json.dumps(args))
if "--stderr" in args:
    log = Path(args[args.index("--stderr") + 1])
    log.write_text(os.environ.get("STUB_STDERR", ""))
    time.sleep(0.15)
sys.exit(int(os.environ.get("STUB_EXIT", "0")))
""", executable=True)

    base_env = {
        **os.environ,
        "PATH": str(bin_dir) + os.pathsep + os.environ["PATH"],
        "NSH": str(bin_dir / "nsh"),
        "CARGO_NET_OFFLINE": "true",
    }
    base_env.pop("CARGO_TARGET_DIR", None)
    subprocess.run([script, "--prepare-only"], cwd=ws, env=base_env,
                   check=True, stdout=subprocess.DEVNULL)

    rng = random.Random(202604)
    cases = 0
    for timing in (None, "", "0", "1", "2"):
        for code in (0, 1):
            pid_file.unlink(missing_ok=True)
            open_args.unlink(missing_ok=True)
            for p in (ws / ".nsh/dev").glob("stderr.*"):
                p.unlink()
            lines = [f"trace-{rng.randint(1000, 9999)}-{i}" for i in range(rng.randint(2, 5))]
            payload = "\n".join(lines) + "\n"
            env = {**base_env, "STUB_EXIT": str(code), "STUB_STDERR": payload}
            if timing is None:
                env.pop("ECHO_IST_TIMING", None)
            else:
                env["ECHO_IST_TIMING"] = timing

            res = subprocess.run([script], cwd=ws, env=env, text=True, capture_output=True)
            assert res.returncode == code, (timing, code, res.returncode, res.stderr)
            args = json.loads(open_args.read_text())
            bundle = str(ws / ".nsh/dev/EchoDev.app")
            assert args[:2] == ["-n", "-W"], args
            server_pid = int(pid_file.read_text().strip())
            time.sleep(0.05)
            try:
                os.kill(server_pid, 0)
            except ProcessLookupError:
                pass
            else:
                raise AssertionError(f"leaked nsh pid {server_pid} for {timing=} {code=}")

            stderr_files = list((ws / ".nsh/dev").glob("stderr.*"))
            if timing == "1":
                assert args[2:5] == ["--env", "ECHO_IST_TIMING=1", "--stderr"], args
                log_path = args[5]
                assert args[6] == bundle and args[7] == "--args", args
                assert len(stderr_files) == 1 and str(stderr_files[0]) == log_path, stderr_files
                assert f"EchoDev stderr: {log_path}" in res.stdout, res.stdout
                for line in lines:
                    assert line in res.stdout, (line, res.stdout)
                pg = subprocess.run(["pgrep", "-f", log_path], capture_output=True, text=True)
                assert pg.returncode != 0, f"leaked tail process: {pg.stdout}"
            else:
                assert args[2:4] == [bundle, "--args"], args
                assert not stderr_files, stderr_files
            cases += 1
    print(f"Launch stderr forwarding and cleanup verified across {cases} env/exit cases")


with tempfile.TemporaryDirectory(prefix="echo dev ") as tmp:
    check_capture_metadata(Path(tmp))
    verify(Path(tmp))
    check_launch_stderr(Path(tmp))
    check_plugin_switch(Path(tmp))
