#!/usr/bin/env python3
"""Step 8 of a release of `astroframe`: the package managers that are told of it.

The recipes are the templates in `cli/packaging/`. What they need of a release, its checksums, is
read from the `SHA256SUMS` that the release publishes.

    channels.py render VERSION DIR  write every recipe into DIR, for a first submission by hand
    channels.py tap VERSION         the Homebrew tap
    channels.py winget VERSION      a pull request to the repository of winget
    channels.py aur VERSION         the AUR

A channel is left alone, with a notice, while its credential is not there, when it has the version
already, and when it has a later one, which a resumed release must not take back.
"""

import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from release_common import CLI, GitHub, fail, notice, parse_sums, request, say, version_key

REPOSITORY = "macourteau/astroframe-rs"
RECIPES = CLI / "packaging"
WINGET_ID = "macourteau.astroframe"
WINGET_PATH = "manifests/m/macourteau/astroframe"
WINGET_REPOSITORY = "microsoft/winget-pkgs"
# From https://api.github.com/meta, and of the fingerprint that https://aur.archlinux.org shows.
HOST_KEYS = """\
github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl
aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN
"""


def release_url(version):
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    return f"{server}/{REPOSITORY}/releases/download/cli-v{version}"


def published_sums(version):
    listed = request("GET", f"{release_url(version)}/SHA256SUMS")
    if listed is None:
        fail(f"cli-v{version} is not published")
    return parse_sums(listed.decode())


def fill(recipe, version, sums):
    """The text of a template, with the version, the addresses and the checksums in their places."""
    text = (RECIPES / recipe).read_text()
    text = text.replace("@VERSION@", version).replace("@RELEASE@", release_url(version))
    return re.sub(r"@SHA256:([^@]+)@", lambda name: sums[name[1]], text)


def homebrew_files(version, sums):
    return {"Formula/astroframe.rb": fill("homebrew/astroframe.rb", version, sums)}


def aur_files(version, sums):
    return {name: fill(f"aur/{name}", version, sums) for name in ("PKGBUILD", ".SRCINFO")}


def winget_files(version, sums):
    names = sorted(path.name for path in (RECIPES / "winget").iterdir())
    return {
        f"{WINGET_PATH}/{version}/{name}": fill(f"winget/{name}", version, sums) for name in names
    }  # fmt: skip


def write(files, directory):
    for name, content in files.items():
        path = Path(directory) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, newline="\n")


def render(version, directory):
    sums = published_sums(version)
    write(homebrew_files(version, sums), Path(directory) / "homebrew-tap")
    write(aur_files(version, sums), Path(directory) / "aur")
    write(winget_files(version, sums), Path(directory) / "winget-pkgs")
    say(f"wrote homebrew-tap, aur and winget-pkgs in {directory}")


def credential(name, channel):
    """Taken out of the environment, so that no program started here is given it."""
    value = os.environ.pop(name, "")
    if not value:
        notice(f"{channel} was not updated: the secret {name} is not set.")
    return value


def has_it(channel, held, version):
    """Whether a channel that holds the version `held` is to be left alone."""
    if held and version_key(held) > version_key(version):
        notice(f"{channel} was not updated: it has {held}, which is later than {version}.")
        return True
    return False


# ---------------------------------------------------------------- channels that are a git repository


def update_repository(channel, remote, branch, key, files, version, held_version, may_be_empty):
    """Commit `files` to a repository that `key` can write to. `held_version` finds the version in
    the content of the first of them."""
    with tempfile.TemporaryDirectory() as scratch:
        scratch = Path(scratch)
        (scratch / "known_hosts").write_text(HOST_KEYS)
        private = scratch / "key"
        private.touch(mode=0o600)
        private.write_text(key.strip() + "\n")
        environment = {
            **os.environ,
            # This key and these host keys alone, whatever the machine is set up with.
            "GIT_SSH_COMMAND": f"ssh -F none -i '{private}' -o IdentitiesOnly=yes "
            f"-o IdentityAgent=none -o StrictHostKeyChecking=yes -o GlobalKnownHostsFile=none "
            f"-o UserKnownHostsFile='{scratch / 'known_hosts'}'",
            **{f"GIT_{who}_NAME": "github-actions[bot]" for who in ("AUTHOR", "COMMITTER")},
            **{
                f"GIT_{who}_EMAIL": "41898282+github-actions[bot]@users.noreply.github.com"
                for who in ("AUTHOR", "COMMITTER")
            },
        }
        work = scratch / "work"

        def git(*arguments, cwd=work, check=True):
            return subprocess.run(
                ["git", *arguments], cwd=cwd, env=environment, check=check,
                stdout=subprocess.PIPE, encoding="utf-8",
            )  # fmt: skip

        git("clone", "--quiet", remote, str(work), cwd=scratch)
        empty = git("rev-parse", "--quiet", "--verify", "HEAD", check=False).returncode != 0
        if empty and not may_be_empty:
            return notice(f"{channel} was not updated: the first submission is made by hand.")
        held = work / next(iter(files))
        found = re.search(held_version, held.read_text(), re.MULTILINE) if held.exists() else None
        if has_it(channel, found and found[1], version):
            return None
        write(files, work)
        git("add", "--all")
        if not git("status", "--porcelain").stdout:
            return say(f"{channel} has {version} already")
        git("commit", "--quiet", f"--message=astroframe {version}")
        git("push", "--quiet", "origin", f"HEAD:{branch}")
        return say(f"{channel} has {version}")


def tap(version):
    channel = "The Homebrew tap"
    if key := credential("TAP_DEPLOY_KEY", channel):
        update_repository(
            channel, os.environ.get("TAP_REMOTE", "git@github.com:macourteau/homebrew-tap.git"),
            "main", key, homebrew_files(version, published_sums(version)), version,
            r"/cli-v([^/]+)/", may_be_empty=True,
        )  # fmt: skip


def aur(version):
    channel = "The AUR"
    if key := credential("AUR_SSH_KEY", channel):
        update_repository(
            channel, os.environ.get("AUR_REMOTE", "ssh://aur@aur.archlinux.org/astroframe.git"),
            "master", key, aur_files(version, published_sums(version)), version,
            r"^pkgver=(\S+)", may_be_empty=False,
        )  # fmt: skip


# ---------------------------------------------------------------- winget


def winget(version):
    """A pull request from the fork that the owner of the token has."""
    channel = "winget"
    token = credential("WINGET_TOKEN", channel)
    if not token:
        return None
    github = GitHub(token)
    upstream = f"/repos/{WINGET_REPOSITORY}"
    listing = github.get(f"{upstream}/contents/{WINGET_PATH}")
    if listing is None:
        return notice(f"{channel} was not updated: the first submission is made by hand.")
    versions = [entry["name"] for entry in listing if entry["type"] == "dir"]
    if version in versions:
        return say(f"{channel} has {version} already")
    if versions and has_it(channel, max(versions, key=version_key), version):
        return None

    owner = github.get("/user")["login"]
    branch = f"astroframe-{version}"
    earlier = github.get(f"{upstream}/pulls?state=all&head={owner}:{branch}")
    if earlier:
        pull = earlier[0]
        return notice(f"{channel} has a pull request already, {pull['state']}: {pull['html_url']}")

    fork = f"/repos/{owner}/winget-pkgs"
    base = github.get(f"{upstream}/git/ref/heads/master")["object"]["sha"]
    files = winget_files(version, published_sums(version))
    title = f"New version: {WINGET_ID} version {version}"
    # A fork has the commits of the repository it was made from, so it need not be brought up to date.
    tree = github.call(
        "POST", f"{fork}/git/trees", base_tree=github.get(f"{upstream}/git/commits/{base}")["tree"]["sha"],
        tree=[
            {"path": path, "mode": "100644", "type": "blob", "content": content}
            for path, content in files.items()
        ],
    )  # fmt: skip
    commit = github.call(
        "POST", f"{fork}/git/commits", message=title, tree=tree["sha"], parents=[base]
    )  # fmt: skip
    # One that an earlier try left behind.
    if github.get(f"{fork}/git/ref/heads/{branch}"):
        github.call("PATCH", f"{fork}/git/refs/heads/{branch}", sha=commit["sha"], force=True)
    else:
        github.call("POST", f"{fork}/git/refs", ref=f"refs/heads/{branch}", sha=commit["sha"])
    pull = github.call(
        "POST", f"{upstream}/pulls", title=title, head=f"{owner}:{branch}", base="master",
        body=f"https://github.com/{REPOSITORY}/releases/tag/cli-v{version}",
    )  # fmt: skip
    return notice(f"{channel} has a pull request: {pull['html_url']}")


COMMANDS = {"tap": tap, "winget": winget, "aur": aur}


def main():
    match sys.argv[1:]:
        case ["render", version, directory]:
            render(version, directory)
        case [name, version] if name in COMMANDS:
            COMMANDS[name](version)
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
