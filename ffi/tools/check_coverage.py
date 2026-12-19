#!/usr/bin/env python3
"""Check that every public item of the Rust crate has its place in the C interface.

The compiler finds what the core removes or changes the type of, since `src/` stops building.
This finds what the core adds. Each public type, function, field, variant and method must have a
counterpart in `include/astroframe.h`, matched by name (`SampleFormat::U8` is
`AF_SAMPLE_FORMAT_U8`), or a line in `core-map.txt` that names it or says why there is none. A
line whose item or counterpart is gone fails too. Implementations of traits are not looked at.
What a counterpart does is for the tests to say.

    python3 tools/check_coverage.py
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def core_items():
    """The public items, as `Type` and `Type::item`, from rustdoc's description of the crate."""
    target = ROOT / "target/coverage"
    # rustdoc's JSON is unstable, and the variable lets the stable toolchain write it. Its layout
    # may change with the toolchain, which shows here as a missing key.
    subprocess.run(
        ["cargo", "rustdoc", "--quiet", "--locked", "--lib", "--target-dir", target,
         "--", "-Z", "unstable-options", "--output-format", "json"],
        cwd=ROOT.parent, env={**os.environ, "RUSTC_BOOTSTRAP": "1"}, check=True,
    )  # fmt: skip
    index = json.loads((target / "doc/astroframe.json").read_text(encoding="utf-8"))
    root, index = index["root"], index["index"]

    def members(kind, inner):
        if kind == "enum":
            yield from inner["variants"]
        if kind == "struct" and "plain" in inner["kind"]:
            yield from inner["kind"]["plain"]["fields"]
        if kind == "trait":
            yield from inner["items"]
        for block in inner.get("impls", []):
            block = index[str(block)]["inner"]["impl"]
            if block["trait"] is None:
                yield from block["items"]

    def walk(module):
        for id in index[str(module)]["inner"]["module"]["items"]:
            item = index[str(id)]
            name = item["name"]
            if "use" in item["inner"]:
                use = item["inner"]["use"]
                name, item = use["name"], index[str(use["id"])]
            kind, inner = next(iter(item["inner"].items()))
            if kind == "module":
                yield from walk(item["id"])
                continue
            yield name
            if kind in ("struct", "enum", "trait"):
                # A private member is not in the index.
                for member in members(kind, inner):
                    if str(member) in index:
                        yield f"{name}::{index[str(member)]['name']}"

    return sorted(set(walk(root)))


def c_names():
    """Functions, enumerators, types, and fields as `struct.field`."""
    header = (ROOT / "include/astroframe.h").read_text(encoding="utf-8")
    header = re.sub(r"//.*", "", header)
    names = set(re.findall(r"\b(af_\w+)\(", header))
    names |= set(re.findall(r"\b(AF_\w+) =", header))
    names |= set(re.findall(r"\(\*(af_\w+)\)", header))
    for struct, body in re.findall(r"struct (af_\w+) \{(.*?)\n\}", header, re.S):
        names.add(struct)
        names |= {f"{struct}.{f}" for f in re.findall(r"(\w+)(?:\[\d+\])*;", body)}
        names |= {f"{struct}.{f}" for f in re.findall(r"\(\*(\w+)\)", body)}
    return names


def snake(name):
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name).lower()


def main():
    items, c = core_items(), c_names()
    if not items or not c:
        sys.exit("no items were found, so nothing was checked")
    problems = []
    types, lines = {}, {}
    for number, line in enumerate((ROOT / "core-map.txt").read_text("utf-8").splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        match = re.fullmatch(r"([\w*]+(?:::[\w*]+)?)(?: = ([\w. ]+)|: (.+))", line)
        if not match:
            sys.exit(f"core-map.txt:{number}: cannot read `{line}`")
        item, counterparts, _ = match.groups()
        if counterparts and "::" not in item:
            types[item] = counterparts.split()
            if not any(i.startswith(f"{item}::") for i in items):
                problems.append(f"core-map.txt:{number}: the crate has no type `{item}`")
            for name in types[item]:
                if not any(n.lower().startswith((f"{name}_", f"{name}.")) for n in c):
                    problems.append(f"core-map.txt:{number}: the header has no `{name}`")
            continue
        for name in (counterparts or "").split():
            if name not in c:
                problems.append(f"core-map.txt:{number}: the header has no `{name}`")
        lines[item] = number

    def by_name(type, member):
        member = snake(member)
        for prefix in [f"af_{snake(type)}", f"af_{snake(type)}_info", *types.get(type, [])]:
            for name in (member, member.removeprefix("with_")):
                names = {f"{prefix}_{name}", f"{prefix}_{name}".upper(), f"{prefix}.{name}"}
                if names & c:
                    return True
        return False

    used = set()
    for item in items:
        type, _, member = item.partition("::")
        if not member:
            # A type that has members is accounted for by them.
            if any(i.startswith(f"{item}::") for i in items):
                continue
            keys = [item]
        else:
            keys = [item, f"{type}::*", f"*::{member}"]
        key = next((k for k in keys if k in lines), None)
        if key:
            used.add(key)
        elif not member or not by_name(type, member):
            problems.append(f"`{item}` is public in the crate, and the C interface has no place for it")
    problems += [
        f"core-map.txt:{number}: the crate has no `{item}`"
        for item, number in lines.items()
        if item not in used
    ]
    if problems:
        print(*problems, sep="\n")
        sys.exit(
            f"{len(problems)} to settle: add it to src/, or say in core-map.txt where it is or why "
            "it does not cross"
        )
    print(f"{len(items)} public items of the crate accounted for")


if __name__ == "__main__":
    main()
