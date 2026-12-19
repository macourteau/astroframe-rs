#!/usr/bin/env python3
"""Check the files a user downloads: nothing is missing, and the program runs on this machine.

An archive is unpacked and its program run here, so it has to be one for this machine. A `.deb` or
an `.rpm` is installed in a clean container with the distribution's own tool, run there and removed.
The program is also looked at from the outside, since a machine that builds software has more
libraries than a user's: it may ask for none that a clean system lacks.

    python3 cli/tools/check.py FILE...
"""

import os
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path, PurePosixPath

CLI = Path(__file__).resolve().parents[1]
MAN = sorted(page.name for page in (CLI / "man").iterdir())
COMPLETIONS = sorted(script.name for script in (CLI / "completions").iterdir())

# A clean system has these. The C runtime is not among them: `vcruntime140.dll` comes with other
# software.
WINDOWS_LIBRARIES = re.compile(
    r"(kernel32|ntdll|advapi32|bcrypt|bcryptprimitives|userenv|ws2_32|shell32|ole32)\.dll"
    r"|api-ms-win-core-[a-z0-9-]+\.dll"
)

# Where a package puts what an archive holds, the distributions it is tried on, and the commands
# that install, list and remove it. Containers leave documentation out unless told otherwise. The
# second distribution of each has a glibc older than any machine that builds the program.
PACKAGES = {
    ".deb": {
        "images": ["debian:stable", "ubuntu:20.04"],
        "licenses": "/usr/share/doc/astroframe/licenses",
        "zsh": "/usr/share/zsh/vendor-completions/_astroframe",
        "others": {"/usr/share/doc/astroframe/copyright"},
        "install": "rm -f /etc/dpkg/dpkg.cfg.d/excludes && apt-get install -y /packages/{}",
        "list": "dpkg -L astroframe",
        "remove": "apt-get purge -y astroframe",
    },
    ".rpm": {
        "images": ["fedora:latest", "almalinux:8"],
        "licenses": "/usr/share/licenses/astroframe",
        "zsh": "/usr/share/zsh/site-functions/_astroframe",
        "others": set(),
        "install": "dnf install -y --disablerepo='*' --setopt=tsflags= /packages/{}",
        "list": "rpm -ql astroframe",
        "remove": "dnf remove -y astroframe",
    },
}


def fail(message):
    sys.exit(f"FAIL: {message}")


def output(*command, **options):
    """What a command prints. What it says on standard error is shown if it fails."""
    command = [str(c) for c in command]
    done = subprocess.run(
        command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8", **options
    )
    if done.returncode != 0:
        fail(f"{' '.join(command)}: status {done.returncode}\n{done.stdout}{done.stderr}")
    return done.stdout


# ---------------------------------------------------------------- what the program asks for


def check_program(program):
    """It asks the system for nothing that a clean one lacks."""
    content = program.read_bytes()
    if content[:4] == b"\x7fELF":
        # A program that needs any library names the loader that finds it.
        if 3 in elf_segments(content):
            fail(f"{program.name} is not linked statically")
    elif content[:2] == b"MZ":
        strangers = [n for n in pe_imports(content) if not WINDOWS_LIBRARIES.fullmatch(n.lower())]
        if strangers:
            fail(f"{program.name} needs {', '.join(strangers)}")
    else:
        libraries = [line.split()[0] for line in output("otool", "-L", program).splitlines()[1:]]
        strangers = [n for n in libraries if not n.startswith(("/usr/lib/", "/System/Library/"))]
        if strangers or not libraries:
            fail(f"{program.name} needs {', '.join(strangers) or 'nothing, which cannot be'}")


def elf_segments(content):
    """The types of the segments of a 64-bit little-endian ELF file."""
    (offset,) = struct.unpack_from("<Q", content, 0x20)
    size, count = struct.unpack_from("<HH", content, 0x36)
    return [struct.unpack_from("<I", content, offset + i * size)[0] for i in range(count)]


def pe_imports(content):
    """The libraries a 64-bit Windows program is linked with, those loaded on first use included."""
    (header,) = struct.unpack_from("<I", content, 0x3C)
    sections, optional_size = struct.unpack_from("<H12xH", content, header + 6)
    optional = header + 24
    if struct.unpack_from("<H", content, optional)[0] != 0x20B:
        fail("not a 64-bit Windows program")
    table = optional + optional_size

    def at(address):
        for i in range(sections):
            size, start, raw_size, raw = struct.unpack_from("<4I", content, table + 40 * i + 8)
            if start <= address < start + max(size, raw_size):
                return address - start + raw
        fail("a Windows program with an address outside its sections")

    names = []
    # The directory's number, the size of an entry in it, and where the entry has the name.
    for directory, size, name_at in [(1, 20, 12), (13, 32, 4)]:
        (address,) = struct.unpack_from("<I", content, optional + 112 + 8 * directory)
        while address:
            (name,) = struct.unpack_from("<I", content, at(address) + name_at)
            if not name:
                break
            start = at(name)
            names.append(content[start : content.index(0, start)].decode("ascii"))
            address += size
    if not names:
        fail("a Windows program that imports nothing, which cannot be")
    return names


# ---------------------------------------------------------------- what the program does


def frame():
    """A FITS file of 64 by 48 unsigned 16-bit samples, and its data."""
    cards = {
        "SIMPLE": "T", "BITPIX": "16", "NAXIS": "2", "NAXIS1": "64", "NAXIS2": "48",
        "BZERO": "32768", "BSCALE": "1",
    }  # fmt: skip
    header = "".join(f"{key:<8}= {value:>20}".ljust(80) for key, value in cards.items())
    header = (header + "END").ljust(2880).encode("ascii")
    data = b"".join(struct.pack(">h", i * 7 - 10000) for i in range(64 * 48))
    return header, data.ljust(2880 * 3, b"\0")


def exercise(run, directory, name):
    """Run the program over a synthetic frame in `directory`. `run` runs it there."""
    version = run("--version").split()[1]
    if not re.search(rf"[-_]{re.escape(version)}[-_]", name.replace("~", "-")):
        fail(f"{name} holds version {version}")
    header, data = frame()
    (directory / "frame.fits").write_bytes(header + data)
    run("convert", "frame.fits", "--to", "xisf", "--codec", "zstd", "--shuffle")
    if b'compression="zstd+sh:' not in (directory / "frame.xisf").read_bytes():
        fail("the XISF file is not compressed with zstd")
    run("convert", "frame.xisf", "--to", "fits", "-o", "back.fits")
    if not (directory / "back.fits").read_bytes().endswith(data):
        fail("the samples changed on the way to XISF and back")
    if "64 x 48" not in run("info", "frame.xisf"):
        fail("`astroframe info` does not say the size of the frame")


# ---------------------------------------------------------------- archives


def check_licenses(files, linux):
    """`files` are the paths of the licence texts, under their directory."""
    holders = {re.sub(r"-\d.*", "", path.split("/")[0]) for path in files}
    wanted = {"astroframe", "astroframe-cli", "clap", "zstd-sys", "rust-std.html"}
    if linux:
        wanted.add("musl")
    if missing := wanted - holders:
        fail(f"no licence text of {', '.join(sorted(missing))}")


def check_archive(archive, scratch):
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as file:
            file.extractall(scratch)
    else:
        with tarfile.open(archive) as file:
            file.extractall(scratch, filter="data")
    name = archive.name.removesuffix(".zip").removesuffix(".tar.gz")
    if os.listdir(scratch) != [name]:
        fail(f"{archive.name} holds {os.listdir(scratch)}, not one directory {name}")
    contents = scratch / name
    program = contents / ("astroframe.exe" if "windows" in name else "astroframe")

    files = {p.relative_to(contents).as_posix() for p in contents.rglob("*") if p.is_file()}
    licenses = {f for f in files if f.startswith("licenses/")}
    wanted = {program.name, "README.md"}
    wanted |= {f"man/{page}" for page in MAN} | {f"completions/{script}" for script in COMPLETIONS}
    compare(archive, files - licenses, wanted)
    check_licenses({f.removeprefix("licenses/") for f in licenses}, "linux" in name)

    check_program(program)
    work = scratch / "work"
    work.mkdir()
    exercise(lambda *arguments: output(program, *arguments, cwd=work), work, archive.name)


def compare(file, has, wanted):
    if has != wanted:
        fail(f"{file.name} lacks {sorted(wanted - has)} and has {sorted(has - wanted)} besides")


# ---------------------------------------------------------------- Linux packages


def check_package(package, scratch, image):
    kind = PACKAGES[package.suffix]
    work = scratch / "work"
    work.mkdir()
    container = output(
        "docker", "run", "--detach", "--rm", "--network=none",
        f"--volume={package.parent}:/packages:ro", f"--volume={work}:/work", "--workdir=/work",
        image, "sleep", "600",
    ).strip()  # fmt: skip
    try:
        # As the user who owns the directory, or it could not be removed.
        user = f"--user={os.getuid()}:{os.getgid()}"
        root = lambda command: output("docker", "exec", container, "sh", "-c", command)  # noqa: E731

        root(kind["install"].format(package.name))
        # The listing has the directories too.
        files = set(
            root(f"{kind['list']} | while read -r f; do [ -d \"$f\" ] || echo \"$f\"; done").split()
        )
        root(f"for f in {' '.join(files)}; do [ -f \"$f\" ] || {{ echo \"no $f\"; exit 1; }}; done")
        licenses = {f for f in files if f.startswith(f"{kind['licenses']}/")}
        wanted = {
            "/usr/bin/astroframe",
            "/usr/share/doc/astroframe/README.md",
            "/usr/share/bash-completion/completions/astroframe",
            "/usr/share/fish/vendor_completions.d/astroframe.fish",
            "/usr/share/astroframe/_astroframe.ps1",
            kind["zsh"],
            *kind["others"],
            *(f"/usr/share/man/man1/{page}.gz" for page in MAN),
        }
        compare(package, files - licenses, wanted)
        check_licenses({str(PurePosixPath(f).relative_to(kind["licenses"])) for f in licenses}, True)

        output("docker", "cp", f"{container}:/usr/bin/astroframe", scratch / "astroframe")
        check_program(scratch / "astroframe")
        exercise(
            lambda *arguments: output("docker", "exec", user, container, "astroframe", *arguments),
            work, package.name,
        )  # fmt: skip

        root(kind["remove"])
        if left := root("find /usr /etc -name '*astroframe*'").split():
            fail(f"removing {package.name} leaves {left}")
    finally:
        subprocess.run(["docker", "rm", "--force", container], stdout=subprocess.DEVNULL)


def main():
    files = [Path(file).resolve() for file in sys.argv[1:]]
    if not files:
        sys.exit(__doc__)
    for file in files:
        for image in PACKAGES.get(file.suffix, {}).get("images", [None]):
            with tempfile.TemporaryDirectory() as scratch:
                # Docker on a Mac mounts the real path alone.
                scratch = Path(scratch).resolve()
                if image:
                    check_package(file, scratch, image)
                else:
                    check_archive(file, scratch)
            print(f"{file.name}: complete, and runs {f'in {image}' if image else 'here'}", flush=True)


if __name__ == "__main__":
    main()
