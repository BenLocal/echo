"""Run the real NSH frontend against a disposable archive of 10,000 rows."""
from pathlib import Path
import argparse
import os
from contextlib import closing
import shutil
import sqlite3
import subprocess
import tempfile


def drive(profile, *args, steps=""):
    nsh = os.getenv("NSH") or shutil.which("nsh") or Path.home() / ".local/bin/nsh"
    subprocess.run([nsh, "test", *args], check=True, input=steps, text=True,
                   env={**os.environ, "ECHO_DATA_DIR": profile})


def exercise(profile, fixture, timing_only=False):
    # Only register this test when its private database has been seeded.
    with tempfile.NamedTemporaryFile(dir="src", prefix="long-", suffix=".test.tsx",
                                     delete=False) as test:
        test.write(b"const timingOnly = true;\n" if timing_only else b"const timingOnly = false;\n")
        test.write(Path(__file__).with_name(fixture + ".tsx").read_bytes())
    try:
        drive(profile, str(Path(test.name).relative_to(Path.cwd())), "--verbose")
    finally:
        Path(test.name).unlink()


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--timing-only", action="store_true",
                    help="stop after the common timings when testing a pre-virtualization checkout")
args = parser.parse_args()

with tempfile.TemporaryDirectory(prefix="echo-desktop-") as tmp:
    drive(tmp, "src/App.tsx", steps='await app.waitFor("id:empty-workspace");')
    archive = Path(tmp) / "echo.db"
    with closing(sqlite3.connect(archive)) as db, db:
        db.execute("""
            INSERT INTO sessions(id,title,source_type,status,asr_provider,audio_path,started_at,duration_ms)
            VALUES('test','会议','mixed','completed','local','audio/test.flac',1,20000000)
        """)
        db.executemany("""
            INSERT INTO segments(session_id,start_ms,end_ms,text,is_bookmarked,created_at)
            VALUES('test',?,?,?,?,?)
        """, ((2000*i, 2000*i + 1900, f"字幕内容 {i+1} 记录", int(i % 25 == 0), i)
              for i in range(10_000)))
    exercise(tmp, "desktop", args.timing_only)
    if args.timing_only:
        raise SystemExit(0)
    with closing(sqlite3.connect(archive)) as db, db:
        db.executemany("""
            INSERT INTO sessions(id,title,source_type,status,asr_provider,audio_path,started_at,duration_ms)
            VALUES(?,?,'mic','completed','local','audio/other.flac',?,90000)
        """, ((f"old{n}", f"历史会话 {n}", -n) for n in range(1, 400)))
    exercise(tmp, "sidebar")
