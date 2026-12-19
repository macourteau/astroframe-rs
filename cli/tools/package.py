#!/usr/bin/env python3
"""Make the files a user downloads from a directory that `build.py` wrote.

Writes, beside the directory, a `.zip` for Windows and a `.tar.gz` for everything else, and a `.deb`
and an `.rpm` as well for Linux. It compiles nothing and reads no source, so it can run on another
machine, on a program that has been signed since it was built. The same directory gives the same
bytes every time. The Linux packages are written by nFPM, which needs Docker.

    python3 cli/tools/package.py cli/dist/astroframe-VERSION-TARGET
"""

import gzip
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

CLI = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CLI.parent / "tools"))
import packaging_common as common  # noqa: E402

# By the first word of the target, as nFPM names them.
ARCHITECTURES = {"x86_64": "amd64", "aarch64": "arm64"}
# The time of every file in a Linux package: 1980, as in the zip. Debian's checker takes 1970 for a
# mistake.
TIME = 315532800


def write_zip(contents, archive):
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as file:
        for path in sorted(p for p in contents.rglob("*") if p.is_file()):
            # Without a time, an entry is from 1980, the earliest a zip can say.
            entry = zipfile.ZipInfo(f"{contents.name}/{path.relative_to(contents).as_posix()}")
            entry.compress_type = zipfile.ZIP_DEFLATED
            file.writestr(entry, path.read_bytes())


def write_linux_packages(contents, version, architecture, into):
    with open(CLI / "packaging/Dockerfile") as dockerfile:
        image = common.output("docker", "build", "--quiet", "-", stdin=dockerfile).strip()
    with tempfile.TemporaryDirectory() as scratch:
        files = Path(scratch) / "files"
        shutil.copytree(contents, files)
        for page in (files / "man").iterdir():
            with (
                open(f"{page}.gz", "wb") as file,
                gzip.GzipFile("", "wb", fileobj=file, mtime=0) as compressed,
            ):
                compressed.write(page.read_bytes())
        shutil.copy(CLI / "packaging/copyright", files)
        shutil.copy(CLI / "packaging/nfpm.yaml", files)
        normalize_modes(files)
        for packager in ("deb", "rpm"):
            subprocess.run(
                [
                    "docker", "run", "--rm", "--network=none",
                    f"--user={os.getuid()}:{os.getgid()}",
                    f"--volume={files}:/files:ro", f"--volume={into}:/out", "--workdir=/files",
                    f"--env=VERSION={version}", f"--env=ARCH={architecture}",
                    f"--env=SOURCE_DATE_EPOCH={TIME}",
                    image, "package", f"--packager={packager}", "--target=/out",
                ],
                check=True,
            )  # fmt: skip


def normalize_modes(contents):
    """Neither the umask nor the artifact storage of CI, which keeps no mode, is part of a package."""
    for path in [contents, *contents.rglob("*")]:
        path.chmod(0o755 if path.is_dir() or path.name == "astroframe" else 0o644)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    contents = Path(sys.argv[1]).resolve()
    name = re.fullmatch(r"astroframe-(\d.*)-((x86_64|aarch64)-.*)", contents.name)
    if not name:
        sys.exit(f"{contents.name} is not a directory that build.py wrote")
    version, target, architecture = name.groups()

    normalize_modes(contents)
    if "windows" in target:
        write_zip(contents, contents.with_name(f"{contents.name}.zip"))
    else:
        common.write_archive(contents, contents.with_name(f"{contents.name}.tar.gz"))
    if "linux" in target:
        write_linux_packages(contents, version, ARCHITECTURES[architecture], contents.parent)


if __name__ == "__main__":
    main()
