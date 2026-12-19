"""What `ffi/tools/package.py` and the scripts in `cli/tools` share: building without the paths of
the machine, collecting licence texts, and writing an archive that is the same every time."""

import gzip
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path


def output(*command, **options):
    command = [str(c) for c in command]
    return subprocess.run(
        command, check=True, stdout=subprocess.PIPE, encoding="utf-8", **options
    ).stdout


def command_target():
    """What `astroframe` is built for on this machine: on Linux musl, so that it is static."""
    version = output("rustc", "-vV").splitlines()
    host = next(line.split()[1] for line in version if line.startswith("host:"))
    return host.replace("-linux-gnu", "-linux-musl")


def source_paths(sources):
    """The directories source files are compiled from, each with the name that stands for it.

    Panic messages hold source paths, which would otherwise name the builder's home directory.
    """
    cargo_home = os.environ.get("CARGO_HOME", Path.home() / ".cargo")
    sysroot = output("rustc", "--print", "sysroot").strip()
    return {sysroot: "rust", cargo_home: "cargo", **sources}


def remap(paths):
    """The compiler flags that put the names in the place of the directories."""
    return [f"--remap-path-prefix={path}={name}" for path, name in paths.items()]


def check_paths(file, paths):
    content = file.read_bytes()
    for path in paths:
        if os.fsencode(path) in content:
            sys.exit(f"{file.name} holds the path {path}")


def copy_licenses(crate, metadata, target, into, without=None):
    """A binary contains its dependencies, whose licences ask for their texts.

    `crate` is the directory of the crate, and `metadata` what `cargo metadata` says there.
    `without` is the one package that needs no text of its own.
    """
    tree = output(
        "cargo", "tree", "--locked", "--target", target, "-e", "normal", "--prefix", "none",
        "--format", "{p}", cwd=crate,
    )  # fmt: skip
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    for package in metadata["packages"]:
        name, version = package["name"], package["version"]
        if (name, f"v{version}") not in linked:
            continue
        source = Path(package["manifest_path"]).parent
        texts = [
            f for f in source.iterdir()
            if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE"))
        ]  # fmt: skip
        if not texts and name == without:
            continue
        if not texts:
            sys.exit(f"{name} {version} ships no licence text, and a package must hold one")
        directory = into / f"{name}-{version}"
        directory.mkdir(parents=True)
        for text in texts:
            shutil.copy(text, directory)
    # The standard library is linked in as well, and its notices come with the toolchain.
    sysroot = Path(output("rustc", "--print", "sysroot").strip())
    shutil.copy(sysroot / "share/doc/rust/COPYRIGHT-library.html", into / "rust-std.html")


def write_archive(package, archive):
    """A `.tar.gz` of the directory `package` that says nothing of the machine or the time."""

    def anonymous(entry):
        entry.mtime = entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        return entry

    with (
        open(archive, "wb") as file,
        gzip.GzipFile("", "wb", fileobj=file, mtime=0) as compressed,
        tarfile.open(fileobj=compressed, mode="w") as tar,
    ):
        tar.add(package, package.name, filter=anonymous)
