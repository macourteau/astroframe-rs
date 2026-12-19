#!/usr/bin/env python3
"""Raise the one version of the library, the C interface and the command.

    tools/bump-version.py VERSION   write it everywhere, and date the changelog's `Unreleased` entry
    tools/bump-version.py --check   fail unless every place has the version of `Cargo.toml`

Which version comes next is for a person to decide: `CHANGELOG.md` says what is breaking. Nothing is
committed, because merging the change is what releases it.
"""

import datetime
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Where the version is, as what comes before it and after it, and whether `major.minor` is all of it.
PLACES = [
    ("Cargo.toml", r'^version = "', '"', False),
    ("ffi/Cargo.toml", r'^version = "', '"', False),
    ("cli/Cargo.toml", r'^version = "', '"', False),
    ("cli/Cargo.toml", r'^astroframe = \{ version = "=', '"', False),
    ("README.md", r'^astroframe = "', '"', True),
]
LOCKED = [".", "ffi", "cli", "fuzz"]
UNRELEASED = "## [Unreleased]\n"
RELEASES = "https://github.com/macourteau/astroframe-rs/releases/tag"


def find(text, before, after):
    return re.search(f"(?m)({before})([^\"]*){after}", text)


def short(version):
    return ".".join(version.split(".")[:2])


def check():
    """The places that do not have the version of `Cargo.toml`, and that version."""
    version = find((ROOT / "Cargo.toml").read_text(), *PLACES[0][1:3])[2]
    wrong = []
    for name, before, after, is_short in PLACES:
        found = find((ROOT / name).read_text(), before, after)
        wanted = short(version) if is_short else version
        if not found or found[2] != wanted:
            wrong.append(f"{name} has {found[0] if found else 'no line like ' + before}, not {wanted}")
    return version, wrong


def bump(version):
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        sys.exit(f"{version} is not a version like 0.5.2")
    current, wrong = check()
    if wrong:
        sys.exit("\n".join(["the versions differ before the change:", *wrong]))
    if [*map(int, version.split("."))] <= [*map(int, current.split("."))]:
        sys.exit(f"{version} does not come after {current}")
    changelog = (ROOT / "CHANGELOG.md").read_text()
    entry = changelog.partition(UNRELEASED)[2].partition("\n## ")[0]
    if not entry.strip():
        sys.exit("CHANGELOG.md has nothing under `## [Unreleased]`: say what the release changes")

    for name, before, after, is_short in PLACES:
        text = (ROOT / name).read_text()
        found = find(text, before, after)
        wanted = short(version) if is_short else version
        (ROOT / name).write_text(text[: found.start(2)] + wanted + text[found.end(2) :])
    changelog = changelog.replace(UNRELEASED, f"## [{version}] — {datetime.date.today()}\n", 1)
    link = f"[{current}]: "
    changelog = changelog.replace(f"\n{link}", f"\n[{version}]: {RELEASES}/v{version}\n{link}", 1)
    (ROOT / "CHANGELOG.md").write_text(changelog)
    for directory in LOCKED:
        subprocess.run(["cargo", "update", "--workspace", "--quiet"], cwd=ROOT / directory, check=True)
    print(f"{current} -> {version}. The changelog entry must answer for decoded output, rereads and plans.")


def main():
    match sys.argv[1:]:
        case ["--check"]:
            version, wrong = check()
            if wrong:
                sys.exit("\n".join([f"Cargo.toml has {version}:", *wrong]))
            print(f"every place has {version}")
        case [version] if not version.startswith("-"):
            bump(version)
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
