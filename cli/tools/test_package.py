#!/usr/bin/env python3
"""Run the command's tests over an unpacked package of it, as crates.io has or will have it.

The package leaves the tests out, since they use fixtures of the library. They come from this
checkout, and the command and the library that they test do not: the command is the package's, and the
library is the one on crates.io that its lockfile names. They are compiled for the target that
`build.py` builds.

    python3 cli/tools/test_package.py DIR
"""

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

CLI = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CLI.parent / "tools"))
import packaging_common as common  # noqa: E402

DEPENDENCY = ', path = ".."'


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    package = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as scratch:
        # The tests reach the library's by path, and read its version from its manifest.
        scratch = Path(scratch).resolve()
        shutil.copytree(CLI.parent / "tests/common", scratch / "tests/common")
        shutil.copy(CLI.parent / "Cargo.toml", scratch)
        source = scratch / "cli"
        shutil.copytree(package, source)
        shutil.copytree(CLI / "tests", source / "tests")
        # cargo rewrites the manifest of a package to name no tests. The original names them, and the
        # library beside it, which the one from crates.io is to replace.
        manifest = (source / "Cargo.toml.orig").read_text(encoding="utf-8")
        if manifest.count(DEPENDENCY) != 1:
            sys.exit(f"the manifest does not have{DEPENDENCY} once")
        (source / "Cargo.toml").write_text(manifest.replace(DEPENDENCY, ""), encoding="utf-8")
        subprocess.run(
            [
                "cargo", "test", "--locked", "--target", common.command_target(),
                "--target-dir", str(CLI / "target/package-tests"),
            ],
            cwd=source, check=True,
        )  # fmt: skip


if __name__ == "__main__":
    main()
