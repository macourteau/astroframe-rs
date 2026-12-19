"""What a release does at each step, and that one which stopped anywhere can be finished.

`release.py` and `channels.py` run as the workflow runs them, against stand-ins: an HTTP server for
GitHub, crates.io and winget's repository, git repositories in a directory for the tap and the AUR,
and a `cargo` that hands out a package made here.
"""

import contextlib
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

TOOLS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(TOOLS), str(TOOLS / "tests")]
import channels  # noqa: E402
import release  # noqa: E402
import release_common  # noqa: E402
import stand_ins  # noqa: E402

COMMIT, OTHER = "a" * 40, "b" * 40
VERSION = release_common.manifest_version()
TAG = f"cli-v{VERSION}"
CRATE = f"astroframe-cli-{VERSION}.crate"
SECRETS = {"TAP_DEPLOY_KEY": "tap key", "AUR_SSH_KEY": "aur key", "WINGET_TOKEN": "winget token"}

CARGO = """#!/bin/sh
# cargo package|publish ... --target-dir DIR
for last; do :; done
mkdir -p "$last/package" && cp "$STAND_IN_PACKAGE" "$last/package/" || exit 1
[ "$1" = package ] || curl --silent --fail --output /dev/null --data-binary "@$STAND_IN_PACKAGE" "$STAND_IN_PUBLISH"
"""


# The settings of whoever runs the tests stay out of them.
os.environ["GIT_CONFIG_GLOBAL"] = os.devnull


def git(*arguments, cwd=None):
    return subprocess.run(
        ["git", *map(str, arguments)], cwd=cwd, check=True, stdout=subprocess.PIPE, encoding="utf-8"
    ).stdout  # fmt: skip


@unittest.skipIf(sys.platform == "win32", "a release is published from Linux")
class Case(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        """The tap and the AUR as they are before a first release: a README, and nothing."""
        templates = tempfile.TemporaryDirectory()
        cls.addClassCleanup(templates.cleanup)
        cls.templates = Path(templates.name)
        for name, branch in (("tap", "main"), ("aur", "master")):
            git("init", "--quiet", "--bare", f"--initial-branch={branch}", cls.templates / name)
        cls.commit(cls.templates / "tap", "README.md", "")
        shutil.copytree(cls.templates / "aur", cls.templates / "aur-used")
        cls.commit(cls.templates / "aur-used", "PKGBUILD", "pkgver=0.0.1\n")

    @staticmethod
    def commit(repository, name, content):
        with tempfile.TemporaryDirectory() as work:
            git("init", "--quiet", work)
            if git("for-each-ref", cwd=repository):
                git("pull", "--quiet", repository, "HEAD", cwd=work)
            (Path(work) / name).parent.mkdir(exist_ok=True)
            (Path(work) / name).write_text(content)
            git("add", "--all", cwd=work)
            identity = ["-c", "user.name=Somebody", "-c", "user.email=somebody@example.org"]
            git(*identity, "commit", "--quiet", "--message=earlier", cwd=work)
            branch = git("symbolic-ref", "HEAD", cwd=repository).strip()
            git("push", "--quiet", repository, f"HEAD:{branch}", cwd=work)

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.runs = 0
        self.reset()

    def reset(self):
        """A world in which nothing of this version is released."""
        self.runs += 1
        self.place = self.scratch / str(self.runs)
        self.place.mkdir()
        self.world = stand_ins.World()
        original = self.world.serve

        def serve(method, path, query, body, headers):
            if path == "/publish":
                self.world.publish_crate(VERSION, body)
                return {}
            return original(method, path, query, body, headers)

        self.world.serve = serve
        self.world.start()
        self.addCleanup(self.world.stop)
        for name in ("tap", "aur"):
            shutil.copytree(self.templates / name, self.place / f"{name}.git")
        self.environment = {
            "PATH": f"{self.place}{os.pathsep}{os.environ['PATH']}",
            "GITHUB_API_URL": f"{self.world.url}/api",
            "GITHUB_SERVER_URL": self.world.url,
            "GITHUB_REPOSITORY": stand_ins.REPOSITORY,
            "GITHUB_SHA": COMMIT,
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_TOKEN": "token",
            "GITHUB_OUTPUT": str(self.place / "output"),
            "ENABLED": "true",
            "CRATES_INDEX": f"{self.world.url}/index",
            "TAP_REMOTE": str(self.place / "tap.git"),
            "AUR_REMOTE": str(self.place / "aur.git"),
            "STAND_IN_PUBLISH": f"{self.world.url}/publish",
            **SECRETS,
        }
        cargo = self.place / "cargo"
        cargo.write_text(CARGO)
        cargo.chmod(0o755)
        self.files = self.build("signed once")

    def build(self, signature, commit=COMMIT):
        """The files of a release. Building again gives the same crate and other signatures."""
        files = self.place / f"files {signature}"
        files.mkdir()
        for name in release.expected_files(VERSION):
            (files / name).write_bytes(f"{name}, {signature}".encode())
        (files / CRATE).write_bytes(stand_ins.crate(VERSION, commit))
        self.run_command(release.sums, files)
        self.environment["STAND_IN_PACKAGE"] = str(files / CRATE)
        return files

    def run_command(self, command, *arguments, **changed):
        """Like a step of the workflow: whether it succeeded. `self.said` is its log."""
        log = io.StringIO()
        environment = {**self.environment, **changed}
        succeeded = True
        Path(self.environment["GITHUB_OUTPUT"]).write_text("")
        with (
            mock.patch.dict(os.environ, environment),
            mock.patch.object(release.time, "sleep"),
            contextlib.redirect_stdout(log),
        ):
            try:
                command(*arguments)
            except SystemExit:
                succeeded = False
            except subprocess.CalledProcessError as error:
                print(error)
                succeeded = False
        self.said = log.getvalue()
        for secret in SECRETS.values():
            self.assertNotIn(secret, self.said)
        return succeeded

    def outputs(self):
        lines = Path(self.environment["GITHUB_OUTPUT"]).read_text().splitlines()
        return dict(line.split("=", 1) for line in lines)

    def does(self, command, *arguments, **changed):
        self.assertTrue(self.run_command(command, *arguments, **changed), self.said)
        return self.said

    def refuses(self, why, command, *arguments, **changed):
        self.assertFalse(self.run_command(command, *arguments, **changed), self.said)
        self.assertIn(why, self.said)

    # ------------------------------------------------------------ the workflow

    def publish_job(self, files, stop_after=None):
        """Steps 5 to 7, in one job, up to the first that fails."""
        directory = [files] if files else []
        package = [files / CRATE] if files else []
        if not self.run_command(release.draft, *directory) or stop_after == 5:
            return False
        if not self.run_command(release.crate_wanted, *package):
            return False
        if self.outputs()["wanted"] == "true" and not self.run_command(release.crate, *package):
            return False
        return stop_after != 6 and self.run_command(release.publish) and stop_after != 7

    def channel_jobs(self):
        """Step 8. Each runs whatever becomes of the others."""
        done, said = [], ""
        for channel in (channels.tap, channels.winget, channels.aur):
            done.append(self.run_command(channel, VERSION))
            said += self.said
        self.said = said
        return all(done)

    def established(self):
        """A crate with an earlier version, and channels that took it."""
        self.world.crates["0.0.1"] = stand_ins.crate("0.0.1", OTHER)
        self.world.winget_versions = ["0.0.1"]
        self.environment["AUR_REMOTE"] = str(self.place / "aur-used.git")
        shutil.copytree(self.templates / "aur-used", self.place / "aur-used.git")

    def history(self, repository):
        """The messages of its commits, the latest first."""
        there = Path(self.environment[f"{repository}_REMOTE"])
        return git("log", "--format=%s", cwd=there).splitlines() if git("branch", cwd=there) else []

    def held(self, repository, name):
        return git("show", f"HEAD:{name}", cwd=self.environment[f"{repository}_REMOTE"])

    def assert_released(self, files):
        """All of it is out, once, and every part belongs to the others."""
        self.assertEqual(len(self.world.releases), 1)
        public = self.world.releases[0]
        self.assertFalse(public["draft"])
        self.assertEqual(self.world.tags, {TAG: COMMIT})
        assets = {a["name"]: a["content"] for a in public["assets"]}
        self.assertEqual(assets, {p.name: p.read_bytes() for p in files.iterdir()})
        self.assertEqual(self.world.crates[VERSION], assets[CRATE])
        crates = [c for c in self.world.effects if c.startswith("crate")]
        self.assertEqual(len(crates), 1, crates)

        for repository in ("TAP", "AUR"):
            self.assertEqual(self.history(repository), [f"astroframe {VERSION}", "earlier"])
        self.assertEqual([p["head"] for p in self.world.pulls], [f"robot:astroframe-{VERSION}"])
        formula = self.held("TAP", "Formula/astroframe.rb")
        for name in assets:
            if "linux" in name or "darwin" in name:
                self.assertIn(hashlib.sha256(assets[name]).hexdigest(), formula)
        package = hashlib.sha256(assets[CRATE]).hexdigest()
        self.assertIn(package, self.held("AUR", "PKGBUILD"))
        self.assertIn(package, self.held("AUR", ".SRCINFO"))


class Resumed(Case):
    """A release failed on purpose, then resumed."""

    def test_nothing_fails(self):
        self.established()
        self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
        self.assert_released(self.files)
        done = list(self.world.changes)
        # Everything again changes nothing.
        self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
        self.assertEqual(self.world.changes, done)
        self.assert_released(self.files)

    def test_stopped_after_a_step(self):
        for step in (5, 6, 7):
            with self.subTest(step=step):
                self.reset()
                self.established()
                self.assertFalse(self.publish_job(self.files, stop_after=step))
                done = list(self.world.changes)
                self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
                self.assert_released(self.files)
                # What was done before the stop was not done again.
                again = set(done) & set(self.world.changes[len(done) :])
                self.assertEqual(again, set())

    def changes_of_a_release(self):
        self.reset()
        self.established()
        self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
        return len(self.world.changes)

    def test_any_change_fails(self):
        """The same run again, after each request that changes something failed, whether or not it
        had taken effect."""
        for change in range(self.changes_of_a_release()):
            for silently in (False, True):
                with self.subTest(change=change, silently=silently):
                    self.reset()
                    self.established()
                    self.world.failing, self.world.silently = change, silently
                    stopped = not (self.publish_job(self.files) and self.channel_jobs())
                    self.assertTrue(stopped, "the failure went unnoticed")
                    self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
                    self.assert_released(self.files)

    def test_all_jobs_run_again(self):
        """GitHub then drops the files of the run. Whatever is built again has other signatures."""
        for change in range(self.changes_of_a_release()):
            with self.subTest(change=change):
                self.reset()
                self.established()
                self.world.failing = change
                self.publish_job(self.files) and self.channel_jobs()
                crate_is_out = VERSION in self.world.crates
                self.does(release.plan)
                plan = self.outputs()
                self.assertEqual(plan["publish"], "true")
                self.assertEqual(plan["build"], "false" if crate_is_out else "true")
                files = None if crate_is_out else self.build("signed twice")
                self.assertTrue(self.publish_job(files) and self.channel_jobs(), self.said)
                self.assert_released(files or self.files)

    def test_the_first_release(self):
        """crates.io has no such crate: the maintainer publishes the package of the run by hand."""
        self.assertFalse(self.publish_job(self.files))
        self.assertIn("takes the first version only with a token", self.said)
        self.assertEqual(self.world.crates, {})
        self.assertTrue(self.world.releases[0]["draft"])
        # By hand, with no environment but cargo's.
        self.does(release.crate, self.files / CRATE)
        self.assertTrue(self.publish_job(self.files) and self.channel_jobs(), self.said)
        self.assertFalse(self.world.releases[0]["draft"])
        # Nothing was submitted to winget or the AUR before.
        self.assertEqual((self.world.pulls, self.history("AUR")), ([], []))
        self.assertEqual(self.history("TAP"), [f"astroframe {VERSION}", "earlier"])

    def test_one_job_run_again_after_the_crate_is_out(self):
        """It gives the run other files, and the draft keeps the ones that were checked."""
        self.established()
        self.assertFalse(self.publish_job(self.files, stop_after=6))
        self.assertTrue(
            self.publish_job(self.build("signed twice")) and self.channel_jobs(), self.said
        )
        self.assert_released(self.files)


class Plan(Case):
    def decides(self, build, publish, **changed):
        self.does(release.plan, **changed)
        version = {"version": VERSION}
        self.assertEqual(self.outputs(), {**version, "build": build, "publish": publish})

    def test_by_hand_is_a_trial_unless_asked(self):
        by_hand = {"GITHUB_EVENT_NAME": "workflow_dispatch"}
        for publish in ("", "false"):
            for enabled in ("", "true"):
                self.decides("true", "false", PUBLISH=publish, ENABLED=enabled, **by_hand)
        self.decides("true", "true", PUBLISH="true", **by_hand)
        self.refuses("CLI_RELEASE_ENABLED", release.plan, PUBLISH="true", ENABLED="", **by_hand)
        # The version being out does not matter to a trial.
        self.world.crates[VERSION] = stand_ins.crate(VERSION, OTHER)
        self.decides("true", "false", **by_hand)

    def test_the_switch(self):
        for value in ("", "false", "True"):
            self.decides("false", "false", ENABLED=value)
        self.decides("true", "true")

    def test_another_branch(self):
        self.refuses("Only a run on `main`", release.plan, GITHUB_REF="refs/heads/topic")

    def test_who_published_the_version(self):
        self.established()
        self.decides("true", "true")
        for package, expected in [
            (stand_ins.crate(VERSION, OTHER), "false"),
            (stand_ins.crate(VERSION, ""), "false"),
            (stand_ins.crate(VERSION, COMMIT, dirty=True), "false"),
            (stand_ins.crate(VERSION, COMMIT), "true"),
        ]:
            self.world.crates[VERSION] = package
            self.decides("false", expected)


    def test_the_library_comes_first(self):
        """It is published by another workflow, which starts at the same time."""
        def asked():
            return self.said.count("waiting for")

        serve = self.world.serve
        questions = []

        def published_at_the_third_question(method, path, *rest):
            questions.append(path)
            self.world.library = ["0.0.1"] + [VERSION] * (len(questions) >= 3)
            return serve(method, path, *rest)

        with mock.patch.object(self.world, "serve", published_at_the_third_question):
            self.does(release.library)
            self.assertEqual(asked(), 2)
            self.does(release.library)
            self.assertEqual(asked(), 0)
        self.world.library = ["0.0.1"]
        self.refuses("does not have astroframe", release.library, 2)


class Steps(Case):
    """Each step refuses what does not belong together."""

    def test_sums(self):
        (self.files / CRATE).unlink()
        self.refuses(f"missing ['{CRATE}']", release.sums, self.files)
        (self.files / CRATE).write_bytes(b"")
        (self.files / "stray").write_bytes(b"")
        self.refuses("unexpected ['stray']", release.sums, self.files)

    def test_an_altered_file_is_not_uploaded(self):
        (self.files / CRATE).write_bytes(b"altered")
        self.refuses("does not hold what was uploaded", release.draft, self.files)

    def test_a_draft_of_another_commit_is_replaced(self):
        self.does(release.draft, self.build("other", OTHER), GITHUB_SHA=OTHER)
        self.does(release.draft, self.files)
        (draft,) = self.world.releases
        self.assertEqual(draft["target_commitish"], COMMIT)
        assets = {a["name"]: a["content"] for a in draft["assets"]}
        self.assertEqual(assets, {p.name: p.read_bytes() for p in self.files.iterdir()})

    def test_the_same_files_drafted_for_another_commit(self):
        self.does(release.draft, self.files, GITHUB_SHA=OTHER)
        self.does(release.draft, self.files)
        self.assertEqual(self.world.releases[0]["target_commitish"], COMMIT)

    def test_a_file_that_was_cut_short_is_uploaded_again(self):
        self.does(release.draft, self.files)
        asset = self.world.releases[0]["assets"][3]
        asset["state"] = "starter"
        self.does(release.draft, self.files)
        self.assertEqual(self.world.changes[-2:], ["delete", f"file {asset['name']}"])

    def test_a_stray_file_in_the_draft_is_removed(self):
        self.does(release.draft, self.files)
        self.world.upload(self.world.releases[0]["id"], "stray", b"")
        self.refuses("there is no complete release", release.publish)
        self.does(release.draft, self.files)
        self.assertNotIn("stray", [a["name"] for a in self.world.releases[0]["assets"]])

    def test_a_tag_on_another_commit(self):
        self.world.tags[TAG] = OTHER
        self.refuses(f"{TAG} is on {OTHER}", release.draft, self.files)
        self.assertEqual(self.world.changes, [])

    def test_two_drafts(self):
        for _ in range(2):
            self.world.create({"tag_name": TAG, "draft": True, "target_commitish": COMMIT})
        self.refuses("has 2 releases", release.draft, self.files)

    def test_the_draft_is_found_among_many_releases(self):
        self.does(release.draft, self.files)
        for number in range(150):
            self.world.create({"tag_name": f"v{number}", "draft": False, "target_commitish": OTHER})
        before = len(self.world.changes)
        self.does(release.draft, self.files)
        self.assertEqual(len(self.world.changes), before)

    def test_another_commit_published_the_version(self):
        """It happened after this run looked: nothing of this run goes out."""
        self.established()
        self.does(release.draft, self.files)
        self.world.crates[VERSION] = stand_ins.crate(VERSION, OTHER)
        self.refuses("is not the package", release.crate_wanted, self.files / CRATE)
        self.refuses("is not the package", release.crate_wanted)
        self.refuses("is not the package", release.crate, self.files / CRATE)
        self.refuses("there is no complete release", release.publish)
        self.refuses("was not published from the files", release.draft, self.files)
        self.assertTrue(self.world.releases[0]["draft"])

    def test_this_commit_published_another_package(self):
        """The commit is right and the bytes are not."""
        self.world.crates[VERSION] = stand_ins.crate(VERSION, COMMIT, b"other")
        self.refuses("is not the package", release.crate_wanted, self.files / CRATE)

    def test_a_package_that_this_commit_does_not_give(self):
        self.established()
        other = self.place / "other.crate"
        other.write_bytes(b"other")
        self.refuses("does not give other.crate again", release.crate, other)
        self.assertEqual(self.world.changes, [])

    def test_nothing_is_public_before_the_crate(self):
        self.established()
        self.does(release.draft, self.files)
        self.refuses("there is no complete release", release.publish)
        self.assertEqual(self.world.tags, {})

    def test_a_draft_that_would_tag_another_commit(self):
        """Its files are right, and its crate is out."""
        self.does(release.draft, self.files)
        self.world.crates[VERSION] = (self.files / CRATE).read_bytes()
        self.world.releases[0]["target_commitish"] = OTHER
        self.refuses("was not published from the files", release.draft)
        self.does(release.draft, self.files)
        self.does(release.publish)
        self.assertEqual(self.world.tags, {TAG: COMMIT})

    def test_a_lost_draft(self):
        """Its crate is out and its files are gone with the run's."""
        self.world.crates[VERSION] = (self.files / CRATE).read_bytes()
        self.refuses("Raise the version", release.draft)
        # The run still has them.
        self.does(release.draft, self.files)
        self.does(release.publish)

    def test_a_public_release_that_is_not_of_the_crate(self):
        self.does(release.draft, self.build("other", OTHER), GITHUB_SHA=COMMIT)
        self.world.edit(self.world.releases[0]["id"], {"draft": False})
        self.world.crates[VERSION] = (self.files / CRATE).read_bytes()
        self.refuses("not of the package on crates.io", release.draft, self.files)
        self.refuses("there is no complete release", release.publish)

    def test_which_release_is_the_latest(self):
        major = int(VERSION.split(".")[0])
        for earlier, latest in [("cli-v0.0.9", "true"), (f"cli-v{major}.99.0", "false"),
                                ("ffi-v99.0.0", "true"), ("v99.0.0", "true")]:  # fmt: skip
            with self.subTest(earlier):
                self.reset()
                self.world.crates[VERSION] = (self.files / CRATE).read_bytes()
                self.world.create({"tag_name": earlier, "draft": False, "target_commitish": OTHER})
                self.does(release.draft, self.files)
                self.does(release.publish)
                ours = next(r for r in self.world.releases if r["tag_name"] == TAG)
                self.assertEqual(ours["make_latest"], latest)


class Channels(Case):
    def setUp(self):
        super().setUp()
        self.established()
        self.assertTrue(self.publish_job(self.files), self.said)
        self.before = len(self.world.changes)

    def test_each_is_off_until_its_credential_exists(self):
        for name, command in [
            ("TAP_DEPLOY_KEY", channels.tap),
            ("WINGET_TOKEN", channels.winget),
            ("AUR_SSH_KEY", channels.aur),
        ]:
            self.assertIn(
                f"the secret {name} is not set", self.does(command, VERSION, **{name: ""})
            )
            self.assertIn("::notice::", self.said)
        self.assertEqual(self.history("TAP") + self.history("AUR"), ["earlier", "earlier"])
        self.assertEqual(len(self.world.changes), self.before)

    def test_a_first_submission_is_made_by_hand(self):
        self.world.winget_versions = None
        self.assertIn("by hand", self.does(channels.winget, VERSION))
        empty = str(self.place / "aur.git")
        self.assertIn("by hand", self.does(channels.aur, VERSION, AUR_REMOTE=empty))
        self.assertEqual(len(self.world.changes), self.before)

    def test_a_tap_that_is_empty(self):
        git("init", "--quiet", "--bare", "--initial-branch=main", self.place / "empty.git")
        self.environment["TAP_REMOTE"] = str(self.place / "empty.git")
        self.does(channels.tap, VERSION)
        self.assertEqual(self.history("TAP"), [f"astroframe {VERSION}"])

    def test_a_later_version_stays(self):
        self.commit(
            self.place / "tap.git",
            "Formula/astroframe.rb",
            'url "https://example.org/cli-v99.10.0/a"\n',
        )
        self.commit(self.place / "aur-used.git", "PKGBUILD", "pkgver=99.10.0\n")
        self.world.winget_versions = ["0.0.1", "99.9.0", "99.10.0"]
        for command in (channels.tap, channels.aur, channels.winget):
            self.assertIn("it has 99.10.0, which is later", self.does(command, VERSION))
        self.assertEqual(len(self.world.changes), self.before)

    def test_winget_has_the_version(self):
        self.world.winget_versions = [VERSION, "0.0.1"]
        self.assertIn("already", self.does(channels.winget, VERSION))
        self.assertEqual(len(self.world.changes), self.before)

    def test_a_pull_request_that_was_closed_is_not_opened_again(self):
        self.does(channels.winget, VERSION)
        self.world.pulls[0]["state"] = "closed"
        self.assertIn("a pull request already, closed", self.does(channels.winget, VERSION))
        self.assertEqual(len(self.world.pulls), 1)

    def test_the_pull_request_holds_the_manifests(self):
        self.does(channels.winget, VERSION)
        commit = self.world.objects[self.world.refs[f"{stand_ins.FORK}/heads/astroframe-{VERSION}"]]
        self.assertEqual(commit["parents"], ["base"])
        tree = self.world.objects[commit["tree"]]
        self.assertEqual(tree["base_tree"], "base tree")
        files = {Path(f["path"]).name: f["content"] for f in tree["tree"]}
        self.assertEqual(len(files), 3)
        installer = files["macourteau.astroframe.installer.yaml"]
        for name in release.expected_files(VERSION):
            if name.endswith(".zip"):
                self.assertIn(
                    hashlib.sha256((self.files / name).read_bytes()).hexdigest(), installer
                )

    def test_nothing_is_told_of_a_release_that_is_not_public(self):
        self.world.releases[0]["draft"] = True
        self.refuses("is not published", channels.tap, VERSION)
        self.refuses("is not published", channels.winget, VERSION)

    def test_every_recipe_is_filled_in(self):
        into = self.place / "recipes"
        self.does(channels.render, VERSION, into)
        files = [p for p in into.rglob("*") if p.is_file()]
        self.assertEqual(len(files), 6)
        for file in files:
            self.assertIsNone(re.search(r"@[A-Z]", file.read_text()), file)

    def test_srcinfo_says_what_pkgbuild_says(self):
        """`makepkg --printsrcinfo` writes it, and only Arch Linux has that."""
        into = self.place / "recipes"
        self.does(channels.render, VERSION, into)
        fields = ("pkgdesc pkgver pkgrel url arch license makedepends depends options source "
                  "sha256sums").split()  # fmt: skip
        script = "source ./PKGBUILD; echo pkgbase = $pkgname; for name; do field=$name[@]; "
        script += 'for value in "${!field}"; do echo "\t$name = $value"; done; done; '
        script += "echo; echo pkgname = $pkgname"
        bash = ["bash", "-c", script.replace("\t", "$(printf '\\t')"), "bash", *fields]
        said = subprocess.run(
            bash, cwd=into / "aur", check=True, stdout=subprocess.PIPE, encoding="utf-8"
        ).stdout  # fmt: skip
        self.assertEqual(said, (into / "aur/.SRCINFO").read_text())

    def test_the_order_of_versions(self):
        ordered = ["0.1.0-rc.1", "0.1.0", "0.1.9", "0.1.10", "0.2.0", "1.0.0"]
        self.assertEqual(sorted(reversed(ordered), key=release_common.version_key), ordered)


if __name__ == "__main__":
    unittest.main()
