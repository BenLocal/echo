"""Reproducible physical production lines: python3 verification/size.py [base revision]."""
from pathlib import Path
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args], text=True)


def size(rev=None, *, include_tests=False):
    paths = (git("ls-tree", "-r", "--name-only", rev) if rev
             else git("ls-files", "--cached", "--others", "--exclude-standard"))
    result = {}
    extensions = {".ts", ".tsx", ".rs", ".m", ".sh"}
    if include_tests:
        extensions.update({".py", ".mjs"})
    for name in paths.splitlines():
        path = Path(name)
        if path.suffix not in extensions:
            continue
        if not include_tests and ({"tests", "examples", "verification"} & set(path.parts)
                                  or ".test." in name or path.name == "properties.rs"):
            continue
        if not rev and not path.is_file():
            continue
        body = git("show", rev + ":" + name) if rev else path.read_text()
        # The production modules put inline unit tests at the bottom.
        if not include_tests and path.suffix == ".rs":
            body = body.partition("\n#[cfg(test)]\n")[0]
        lines = [s.strip() for s in body.splitlines()]
        comments = ("#",) if path.suffix == ".py" else ("//", "{/*")
        result[name] = sum(bool(s) and not s.startswith(comments) for s in lines)
    return result


revision = sys.argv[1] if len(sys.argv) > 1 else "241fc96"
base = size(revision)
new = size()
for path in sorted(set(base) | set(new), key=lambda k: -new.get(k, 0)):
    before, after = base.get(path, 0), new.get(path, 0)
    print(f"{before:5d} {after:5d} {after-before:+5d}  {path}")
for label, before, after in [
    ("Including tests and verification", size(revision, include_tests=True), size(include_tests=True)),
    ("Production", base, new),
]:
    old, current = sum(before.values()), sum(after.values())
    print(f"{label}  {old} -> {current} ({(current-old)/old:+.2%})")
