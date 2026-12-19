#!/usr/bin/env python3
"""Build `astroframe` for this machine, with everything that goes into its packages.

Writes `cli/dist/astroframe-VERSION-TARGET/`: the program, its man pages and completions, a README
and the licence texts of what is linked in. `package.py` makes the archive, the `.deb` and the
`.rpm` of that directory and compiles nothing, so the program can be signed in between, on another
machine.

The program depends on nothing that a clean machine lacks: the Linux one is static, and the Windows
one holds the C runtime. It needs a C compiler, and on Linux Rust's musl target and `musl-gcc`.

    python3 cli/tools/build.py [--source DIR]
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

CLI = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CLI.parent / "tools"))
import packaging_common as common  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description="Build astroframe and what its packages hold.")
    parser.add_argument(
        "--source", type=Path, default=CLI,
        help="the crate to build: an unpacked package of it, or by default the checkout",
    )  # fmt: skip
    source = parser.parse_args().source.resolve()

    version_info = common.output("rustc", "-vV").splitlines()
    host = next(line.split()[1] for line in version_info if line.startswith("host:"))
    target = host.replace("-linux-gnu", "-linux-musl")
    metadata = json.loads(
        common.output("cargo", "metadata", "--locked", "--format-version", "1", cwd=source)
    )
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "astroframe-cli")

    # The later of two that match is the one the compiler takes.
    paths = common.source_paths({CLI.parent: "astroframe", source: "astroframe-cli"})
    flags = common.remap(paths)
    if target.endswith("-windows-msvc"):
        flags.append("-Ctarget-feature=+crt-static")
    built = CLI / "target/dist"
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--target", target, "--target-dir", str(built)],
        cwd=source, check=True,
        env={
            **os.environ,
            "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags),
            "CARGO_PROFILE_RELEASE_STRIP": "symbols",
        },
    )  # fmt: skip
    program = built / target / "release" / ("astroframe.exe" if "windows" in target else "astroframe")
    common.check_paths(program, paths)

    contents = CLI / "dist" / f"astroframe-{version}-{target}"
    shutil.rmtree(contents, ignore_errors=True)
    contents.mkdir(parents=True)
    shutil.copy(program, contents)
    shutil.copy(CLI / "packaging/README.md", contents)
    shutil.copytree(source / "man", contents / "man")
    shutil.copytree(source / "completions", contents / "completions")
    common.copy_licenses(source, metadata, target, contents / "licenses")
    if "musl" in target:
        # The notices of Rust's standard library name only the parts of musl that it holds itself.
        (contents / "licenses/musl").mkdir()
        shutil.copy(CLI / "packaging/musl-COPYRIGHT", contents / "licenses/musl/COPYRIGHT")
    print(contents.relative_to(CLI.parent))


if __name__ == "__main__":
    main()
