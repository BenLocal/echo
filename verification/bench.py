"""Build the same release benchmarks on this checkout and an optional git revision."""
from pathlib import Path
import argparse
import os
import shutil
import subprocess
import sys
import tempfile

NATIVE = Path("ext/echo-native")
EXE = ".exe" if os.name == "nt" else ""


def baseline(rev, root):
    rev = subprocess.check_output(["git", "rev-parse", "--verify", "--end-of-options",
                                   rev + "^{commit}"], text=True).strip()
    print("Baseline", rev, flush=True)
    files = subprocess.check_output(["git", "ls-tree", "-r", "--name-only", rev, "--",
                                     NATIVE, "assets/gtcrn", "crates/asr-provider"], text=True)
    for name in files.splitlines():
        out = root / name
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(subprocess.check_output(["git", "show", rev + ":" + name]))
    # Match optional plugin availability without changing the user's checkout.
    plugin = Path("crates/iflytek/src")
    if plugin.is_dir():
        shutil.copytree(plugin, root / plugin)
    crate = root / NATIVE
    shutil.copytree(NATIVE / "examples", crate / "examples", dirs_exist_ok=True)
    if "fn for_codec(" not in (crate / "src/audio/writer.rs").read_text():
        # 241fc96 stages identical raw PCM regardless of the selected container.
        source = crate / "examples/finalize.rs"
        source.write_text(source.read_text().replace(
            'SessionAudioWriter::for_codec(dir.path(), "meeting", codec)',
            'SessionAudioWriter::create(dir.path(), "meeting")'))
    if not (crate / "src/audio/mixer.rs").exists():
        # These versions return an already mixed vector from GTCRN.
        source = crate / "examples/measure.rs"
        code = source.read_text()
        start = code.index('#[path = "../src/audio/mixer.rs"]')
        code = code[:start] + code[code.index("use echo_native::audio::writer", start):]
        start = code.index("    let mut mixer = mixer::Mixer::new")
        code = code[:start] + code[code.index("    let setup =", start):]
        source.write_text(code
            .replace("let (pcm, _) = filter.process", "let pcm = filter.process")
            .replace("let (tail, _) = filter.flush", "let tail = filter.flush")
            .replace("=> gtcrn.process(&pcm, render),", "=> (gtcrn.process(&pcm, render), vec![]),")
            .replace("=> gtcrn.process(&tail, render),", "=> (gtcrn.process(&tail, render), vec![]),")
            .replace("let (pcm, render) = filter.flush();", "let (pcm, render) = (filter.flush(), vec![]);")
            .replace("mixer.process(&pcm, render)", "{ let mut v = pcm; denoise::mix_system_audio(&mut v, render); v }")
            .replace("count += mixer.flush().len();", ""))
    if "struct DenoiseSession" not in (crate / "src/audio/denoise.rs").read_text():
        # Earlier controllers created a fresh filter on each enable.
        source = crate / "examples/measure.rs"
        source.write_text(source.read_text()
                          .replace("let mut session = denoise::DenoiseSession::default();", "")
                          .replace("let mut enable = ", "let enable = ")
                          .replace("Ok(session.prepare(true)?.unwrap())", "denoise::MicDenoiser::new()"))
    if "fn search_archive(" not in (crate / "src/db/mod.rs").read_text():
        source = crate / "examples/measure.rs"
        source.write_text(source.read_text().replace(
            'let page = db.search_archive(query)?;',
            'let sessions = db.list_sessions(Some(query), 200, 0)?; let hits = db.search_segments(query, None)?;'
        ).replace('page.sessions.len(), page.hits.len()', 'sessions.len(), hits.len()'))
    if "fn archive_waveform(" not in (crate / "src/player/mod.rs").read_text():
        source = crate / "examples/measure.rs"
        source.write_text(source.read_text().replace(
            'player.archive_waveform(path, 136, Some((db, "s5")))',
            'let _ = db; player.waveform(path, 136)'))
    return crate


def build(crate, dest):
    names = [args.example] if args.example else ["measure", "finalize"]
    target = Path(os.environ.get("CARGO_TARGET_DIR", NATIVE / "target")).resolve()
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", target,
                    "--manifest-path", crate / "Cargo.toml",
                    *(flag for name in names for flag in ("--example", name))], check=True)
    dest.mkdir()
    for name in names:
        shutil.copy2(target / "release/examples" / (name + EXE), dest)


def measure(bins, minutes):
    if args.example:
        commands = [[bins / (args.example + EXE)]]
        if args.example == "asr_backlog":
            commands[0].append(str(minutes))
    else:
        subprocess.run([bins / ("measure" + EXE)], check=True)
        commands = [[bins / ("finalize" + EXE), str(minutes), codec] for codec in ("flac", "wav")]
    for cmd in commands:
        if sys.platform == "darwin":
            cmd = ["/usr/bin/time", "-l", *cmd]
        result = subprocess.run(cmd, capture_output=True, text=True)
        print(result.stdout, end="", flush=True)
        if result.returncode:
            print(result.stderr, file=sys.stderr)
            result.check_returncode()
        for line in result.stderr.splitlines():
            if "maximum resident set size" in line:
                print("Peak RSS (bytes)", line.split()[0], flush=True)
            if args.example == "sensevoice" and " real " in line and " user " in line:
                print("Process time", line.strip(), flush=True)
        if args.example == "sensevoice":
            return next(line for line in result.stdout.splitlines() if line.startswith("Events "))


parser = argparse.ArgumentParser(description=__doc__)
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--queue", dest="example", action="store_const", const="asr_backlog")
mode.add_argument("--model", dest="example", action="store_const", const="sensevoice")
parser.add_argument("--base", default="")
parser.add_argument("--runs", type=int, default=1)
parser.add_argument("--minutes", type=int, default=30)
args = parser.parse_args()
if min(args.runs, args.minutes) < 1:
    parser.error("--minutes and --runs must be positive")
with tempfile.TemporaryDirectory(prefix="echo-bench-") as tmp:
    temp = Path(tmp)
    versions = []
    if args.base:
        build(baseline(args.base, temp / "old"), temp / "base")
        versions.append("base")
    build(NATIVE, temp / "current")
    versions.append("current")
    expected = None
    for i in range(args.runs):
        for name in versions:
            print(f"\nRun {i + 1} / {name}", flush=True)
            signature = measure(temp / name, args.minutes)
            if expected is not None and signature != expected:
                raise SystemExit("SenseVoice text, timestamps or event order changed")
            expected = signature
        versions.reverse()
