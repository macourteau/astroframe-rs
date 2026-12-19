#!/usr/bin/env python3
"""Build the prebuilt package for this machine, and test it as a user would.

Writes `dist/astroframe-ffi-VERSION-TARGET.tar.gz`: the headers, both libraries, the CMake
package and the licence texts. The archive is then unpacked into a scratch directory and the
tests are built against that copy alone, so a file left out fails here. The archive says nothing
of the machine or the time it was built, so building a revision twice gives the same bytes.

    python3 tools/package.py
"""

import gzip
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LIBRARIES = {
    "darwin": ["libastroframe_ffi.a", "libastroframe_ffi.dylib"],
    "win32": ["astroframe_ffi.lib", "astroframe_ffi.dll", "astroframe_ffi.dll.lib"],
}.get(sys.platform, ["libastroframe_ffi.a", "libastroframe_ffi.so"])


# Exact, since any version may change anything.
CONFIG_VERSION = """set(PACKAGE_VERSION "{}")
if(PACKAGE_FIND_VERSION VERSION_EQUAL PACKAGE_VERSION)
  set(PACKAGE_VERSION_COMPATIBLE TRUE)
  set(PACKAGE_VERSION_EXACT TRUE)
endif()
"""


def run(*command, **options):
    return subprocess.run([str(c) for c in command], cwd=ROOT, check=True, **options)


def output(*command):
    return run(*command, stdout=subprocess.PIPE, encoding="utf-8").stdout


def write_archive(package, archive):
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


def copy_licenses(metadata, target, into):
    """The libraries contain their dependencies, whose licences ask for their texts."""
    tree = output(
        "cargo", "tree", "--locked", "--target", target, "-e", "normal", "--prefix", "none",
        "--format", "{p}",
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
        if not texts and name == "astroframe-ffi":
            continue  # The core's, under the same terms, are there.
        if not texts:
            sys.exit(f"{name} {version} ships no licence text, and a package must hold one")
        directory = into / f"{name}-{version}"
        directory.mkdir(parents=True)
        for text in texts:
            shutil.copy(text, directory)
    # The standard library is linked in as well, and its notices come with the toolchain.
    sysroot = Path(output("rustc", "--print", "sysroot").strip())
    shutil.copy(sysroot / "share/doc/rust/COPYRIGHT-library.html", into / "rust-std.html")


def check_libraries(built, paths):
    """What the tests cannot see, since they run where the libraries were built."""
    for library in LIBRARIES:
        content = (built / library).read_bytes()
        for path in paths:
            if os.fsencode(path) in content:
                sys.exit(f"{library} holds the path {path}")
    # A program records this name, and looks for the library under it.
    shared = built / LIBRARIES[1]
    if sys.platform == "darwin":
        name, want = output("otool", "-D", shared), "@rpath/libastroframe_ffi.dylib"
    elif sys.platform == "linux":
        name, want = output("readelf", "-d", shared), "soname: [libastroframe_ffi.so]"
    else:
        return
    if want not in name:
        sys.exit(f"{shared.name} is not named {want}:\n{name}")


def main():
    metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1"))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "astroframe-ffi")
    target = next(
        line.split()[1] for line in output("rustc", "-vV").splitlines() if line.startswith("host:")
    )
    run("cargo", "run", "--locked", "--example", "generate_header", "--", "--check")
    # Panic messages hold source paths, which would otherwise name the builder's home directory.
    cargo_home = os.environ.get("CARGO_HOME", Path.home() / ".cargo")
    sysroot = output("rustc", "--print", "sysroot").strip()
    paths = {sysroot: "rust", cargo_home: "cargo", ROOT.parent: "astroframe"}
    flags = [f"--remap-path-prefix={path}={name}" for path, name in paths.items()]
    built = ROOT / "target/package"
    run(
        "cargo", "build", "--release", "--locked", "--target-dir", built,
        env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)},
    )  # fmt: skip

    check_libraries(built / "release", paths)

    name = f"astroframe-ffi-{version}-{target}"
    archive = ROOT / "dist" / f"{name}.tar.gz"
    archive.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch:
        package = Path(scratch) / name
        shutil.copytree(ROOT / "include", package / "include", ignore=shutil.ignore_patterns("*.txt"))
        shutil.copytree(ROOT / "cmake", package / "lib/cmake/astroframe")
        version_file = package / "lib/cmake/astroframe/astroframe-config-version.cmake"
        version_file.write_text(CONFIG_VERSION.format(version))
        for library in LIBRARIES:
            shutil.copy(built / "release" / library, package / "lib")
        shutil.copy(ROOT / "README.md", package)
        copy_licenses(metadata, target, package / "licenses")
        write_archive(package, archive)

    with tempfile.TemporaryDirectory() as scratch:
        with tarfile.open(archive) as tar:
            tar.extractall(scratch, filter="data")
        build = Path(scratch) / "build"
        prefix = f"-DCMAKE_PREFIX_PATH={Path(scratch) / name}"
        run(
            "cmake", "-S", "tests", "-B", build, prefix, "-DCMAKE_BUILD_TYPE=Release",
            f"-DASTROFRAME_VERSION={version}",
        )  # fmt: skip
        run("cmake", "--build", build, "--config", "Release")
        run("ctest", "--test-dir", build, "-C", "Release", "--output-on-failure")
    print(f"{archive.relative_to(ROOT)}: {os.path.getsize(archive) / 2**20:.1f} MiB")


if __name__ == "__main__":
    main()
