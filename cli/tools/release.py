#!/usr/bin/env python3
"""Steps 1 and 5 to 7 of a release of `astroframe`, for `.github/workflows/release-cli.yml`.

Each command finds out by itself whether its step is done already, so a release that stopped is
resumed by running the same commands again. `docs/releasing-the-command.md` has the procedure.

    release.py plan                 what this run is to do
    release.py library              wait until crates.io has the library of this version
    release.py sums DIR             check that every file of the release is in DIR, write SHA256SUMS
    release.py draft [DIR]          the draft GitHub release holds exactly the files in DIR
    release.py crate-wanted [FILE]  does FILE have to be published?
    release.py crate FILE           publish FILE, a package of this commit, to crates.io
    release.py publish              make the draft public, which creates the tag

A checksum on crates.io says whether a version there is this run's package. The commit inside that
package says whether this commit published it, when there is no package here to compare with.
"""

import os
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path

from release_common import (
    CLI,
    CRATE,
    GitHub,
    Registry,
    fail,
    manifest_version,
    notice,
    output,
    parse_sums,
    request,
    say,
    sha256,
    version_key,
)

SUMS = "SHA256SUMS"
NOTES = """\
Convert FITS and XISF astronomical image frames, and show what they hold.

How to use the command: https://github.com/{repository}/tree/{tag}/cli

`SHA256SUMS` has the checksum of every file. To check that a file was built from this repository:

    gh attestation verify FILE --repo {repository} \\
      --signer-workflow {repository}/.github/workflows/release-cli.yml
"""


def crate_name(version):
    return f"{CRATE}-{version}.crate"


def expected_files(version):
    """Every file of a release but `SHA256SUMS`."""
    targets = {
        "aarch64-apple-darwin": "tar.gz",
        "x86_64-apple-darwin": "tar.gz",
        "aarch64-pc-windows-msvc": "zip",
        "x86_64-pc-windows-msvc": "zip",
        "aarch64-unknown-linux-musl": "tar.gz",
        "x86_64-unknown-linux-musl": "tar.gz",
    }
    return {
        crate_name(version),
        *(f"astroframe-{version}-{target}.{suffix}" for target, suffix in targets.items()),
        *(f"astroframe_{version}-1_{arch}.deb" for arch in ("amd64", "arm64")),
        *(f"astroframe-{version}-1.{arch}.rpm" for arch in ("x86_64", "aarch64")),
    }


# ---------------------------------------------------------------- what a run is to do


def decide(event, asked, enabled, on_main, published_from, commit):
    """Whether to build and whether to publish, and why.

    `asked` is the `publish` input of a run started by hand. `published_from` is the commit that
    this version was published to crates.io from, or `None` if it is not there.
    """
    if event == "workflow_dispatch" and not asked:
        return True, False, "A trial: every step up to the checksums, and nothing is published."
    if not enabled:
        if asked:
            fail("The variable CLI_RELEASE_ENABLED is not `true`, so this run may not publish.")
        return False, False, "Releases are off: the variable CLI_RELEASE_ENABLED is not `true`."
    if not on_main:
        fail("Only a run on `main` may publish.")
    if published_from is None:
        return True, True, "Releasing."
    if published_from == commit:
        # All jobs were run again, which loses the files of the run, or a second run was started.
        # The draft was complete before the crate went out, so it has what is left to publish.
        return False, True, "This commit's package is on crates.io: finishing from the draft."
    return False, False, "Another commit published this version. Raise it to release again."


def plan():
    version = manifest_version()
    registry = Registry()
    build, publish, why = decide(
        event=os.environ["GITHUB_EVENT_NAME"],
        asked=os.environ.get("PUBLISH") == "true",
        enabled=os.environ.get("ENABLED") == "true",
        on_main=os.environ["GITHUB_REF"] == "refs/heads/main",
        published_from=registry.commit(version) if registry.checksum(version) else None,
        commit=os.environ["GITHUB_SHA"],
    )
    notice(f"{CRATE} {version}. {why}")
    output(version=version, build=build, publish=publish)


def library(attempts=90):
    """The package is built with the library from crates.io. One push releases both, and the library's
    own workflow tests it before it publishes."""
    version = manifest_version()
    for attempt in range(attempts):
        if attempt:
            time.sleep(30)
        if Registry("astroframe").checksum(version):
            return say(f"astroframe {version} is on crates.io")
        say(f"waiting for astroframe {version} on crates.io")
    fail(
        f"crates.io does not have astroframe {version}, which `release.yml` publishes. Once it does, "
        "re-run the failed job."
    )


# ---------------------------------------------------------------- the files


def sums(directory):
    version = manifest_version()
    files = {p.name: p for p in Path(directory).iterdir() if p.name != SUMS}
    wanted = expected_files(version)
    if files.keys() != wanted:
        fail(f"missing {sorted(wanted - files.keys())}, unexpected {sorted(files.keys() - wanted)}")
    lines = [f"{sha256(files[name].read_bytes())}  {name}\n" for name in sorted(files)]
    (Path(directory) / SUMS).write_text("".join(lines), newline="\n")
    say("".join(lines))


# ---------------------------------------------------------------- the GitHub release


class Release:
    """The GitHub release of one version, a draft or public, and whether this run may touch it."""

    def __init__(self):
        self.version = manifest_version()
        self.tag = f"cli-v{self.version}"
        self.commit = os.environ["GITHUB_SHA"]
        self.repository = os.environ["GITHUB_REPOSITORY"]
        self.github = GitHub(os.environ["GITHUB_TOKEN"])
        self.path = f"/repos/{self.repository}"
        self.read()

    def read(self):
        """Drafts have no tag, so only the list has them."""
        self.all = list(self.github.pages(f"{self.path}/releases"))
        found = [release for release in self.all if release["tag_name"] == self.tag]
        if len(found) > 1:
            fail(f"{self.tag} has {len(found)} releases. Delete the drafts that are not wanted.")
        self.found = found[0] if found else None

    @property
    def public(self):
        return bool(self.found) and not self.found["draft"]

    def assets(self):
        """The files it holds, each with its checksum. One that was cut short has none."""
        return {
            a["name"]: (a.get("digest") or "").removeprefix("sha256:") if a["state"] == "uploaded" else ""
            for a in self.found["assets"]
        }  # fmt: skip

    def files(self):
        """What its `SHA256SUMS` lists, or `None` unless it holds exactly that."""
        assets = self.assets()
        own = next((a for a in self.found["assets"] if a["name"] == SUMS), None)
        if not own or not assets[SUMS]:
            return None
        listed = parse_sums(self.download(own))
        whole = assets == {**listed, SUMS: assets[SUMS]}
        return listed if whole and listed.keys() == expected_files(self.version) else None

    def download(self, asset):
        content = request(
            "GET", asset["url"], self.github.token, accept="application/octet-stream"
        )  # fmt: skip
        return content.decode()

    def check_tag(self, must_exist):
        tag = self.github.get(f"{self.path}/git/ref/tags/{self.tag}")
        if tag is None:
            if must_exist:
                fail(f"the release is public and {self.tag} does not exist")
        elif tag["object"]["sha"] != self.commit:
            fail(f"{self.tag} is on {tag['object']['sha']}, and this run releases {self.commit}")


def draft(directory=None):
    """Step 5. Once the crate is published the draft is what is left to publish, so it stays as it
    is, even if a job that ran again gave this run other files."""
    release = Release()
    release.check_tag(must_exist=release.public)
    published = Registry().checksum(release.version)
    here = parse_sums((Path(directory) / SUMS).read_text()) if directory else None
    crate = crate_name(release.version)
    files = release.files() if release.found else None
    own = release.found and release.found["target_commitish"] == release.commit

    if release.public:
        if not files or files[crate] != published:
            fail(f"{release.tag} is public, and its files are not of the package on crates.io")
        return say(f"{release.tag} is public already")
    if published:
        if own and files and files[crate] == published:
            return say("the draft is complete, and its crate is the one on crates.io")
        if not here or here[crate] != published:
            fail(
                f"{crate} on crates.io was not published from the files of this run, and no draft "
                "has the files that belong to it. Raise the version to release again."
            )
    elif not here:
        fail("there are no files to upload")
    if own and files == here:
        return say("the draft has every file already")
    upload(release, Path(directory), here)


def upload(release, directory, here):
    """Make the draft hold the files in `directory` and nothing else."""
    if release.found:
        say(f"completing or replacing the draft of {release.found['target_commitish']}")
        path = f"{release.path}/releases/{release.found['id']}"
        release.github.call("PATCH", path, target_commitish=release.commit)
    else:
        release.found = release.github.call(
            "POST", f"{release.path}/releases", tag_name=release.tag, draft=True,
            target_commitish=release.commit, name=f"astroframe {release.version}",
            body=NOTES.format(repository=release.repository, tag=release.tag),
        )  # fmt: skip
    wanted = {**here, SUMS: sha256((directory / SUMS).read_bytes())}
    has = release.assets()
    for asset in release.found["assets"]:
        if has[asset["name"]] != wanted.get(asset["name"]):
            release.github.call("DELETE", f"{release.path}/releases/assets/{asset['id']}")
    to = release.found["upload_url"].partition("{")[0]
    for name, checksum in wanted.items():
        if has.get(name) != checksum:
            say(f"uploading {name}")
            request(
                "POST", f"{to}?name={urllib.parse.quote(name)}", release.github.token,
                (directory / name).read_bytes(), "application/octet-stream",
            )  # fmt: skip
    release.read()
    if release.files() != here:
        fail("the draft does not hold what was uploaded")
    say(f"the draft of {release.tag} is complete")


def publish():
    """Step 7."""
    release = Release()
    files = release.files() if release.found else None
    if not files or files[crate_name(release.version)] != Registry().checksum(release.version):
        fail("there is no complete release whose crate is the one on crates.io")
    if release.public:
        say(f"{release.tag} is public already")
    else:
        release.check_tag(must_exist=False)
        # A release that is resumed after a later one is out is not the latest.
        others = [r["tag_name"] for r in release.all if not r["draft"] and r is not release.found]
        later = [
            tag for tag in others
            if tag.startswith("cli-v")
            and version_key(tag.removeprefix("cli-v")) > version_key(release.version)
        ]  # fmt: skip
        release.github.call(
            "PATCH", f"{release.path}/releases/{release.found['id']}",
            draft=False, make_latest="false" if later else "true",
        )  # fmt: skip
    release.check_tag(must_exist=True)
    say(f"{release.tag} is public")


# ---------------------------------------------------------------- crates.io


def crate_is_published(registry, version, file):
    """Step 6 is done. Fails if another package has the version."""
    published = registry.checksum(version)
    if published is None:
        return False
    if file:
        same = sha256(Path(file).read_bytes()) == published
    else:
        same = registry.commit(version) == os.environ["GITHUB_SHA"]
    if not same:
        fail(f"{CRATE} {version} on crates.io is not the package this release was built from")
    say(f"{CRATE} {version} is on crates.io already")
    return True


def crate_wanted(file=None):
    """Asked first, so that no token is requested when there is nothing to publish."""
    version = manifest_version()
    registry = Registry()
    wanted = not crate_is_published(registry, version, file)
    if wanted and not registry.exists:
        fail(
            f"crates.io has no crate {CRATE}, and takes the first version only with a token. Publish "
            "the `crate` artifact of this run by hand, then choose `Re-run failed jobs`. "
            "docs/releasing-the-command.md says how."
        )
    output(wanted=wanted)


def crate(file):
    """Step 6. cargo packages the commit itself and takes no file, so its package is compared with
    `file` before anything is sent."""
    version = manifest_version()
    if crate_is_published(Registry(), version, file):
        return
    wanted = sha256(Path(file).read_bytes())
    with tempfile.TemporaryDirectory() as target:
        options = ["--locked", "--no-verify", "--target-dir", target]
        subprocess.run(["cargo", "package", *options], cwd=CLI, check=True)
        packaged = Path(target) / "package" / crate_name(version)
        if sha256(packaged.read_bytes()) != wanted:
            fail(
                f"packaging this commit does not give {Path(file).name} again. Is this the commit "
                "of that file, and is this the Rust version that packaged it? If so, start a new run."
            )
        subprocess.run(["cargo", "publish", *options], cwd=CLI, check=True)
    for _ in range(30):
        if crate_is_published(Registry(), version, file):
            return
        time.sleep(10)
    fail("cargo published the crate and the index does not have it yet. Re-run the failed job.")


COMMANDS = {
    "plan": (plan, 0, 0),
    "library": (library, 0, 0),
    "sums": (sums, 1, 1),
    "draft": (draft, 0, 1),
    "crate-wanted": (crate_wanted, 0, 1),
    "crate": (crate, 1, 1),
    "publish": (publish, 0, 0),
}


def main():
    name, *arguments = sys.argv[1:] or [None]
    run, least, most = COMMANDS.get(name, (None, 0, 0))
    if not run or not least <= len(arguments) <= most:
        sys.exit(__doc__)
    run(*arguments)


if __name__ == "__main__":
    main()
