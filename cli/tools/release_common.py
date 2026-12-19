"""What `release.py` and `channels.py` share: the GitHub API, the registry, checksums and messages.

Every address comes from the environment, under the name that GitHub Actions or cargo gives it where
one exists, so that the tests run the same code against stand-ins.
"""

import hashlib
import io
import json
import os
import sys
import tarfile
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

CLI = Path(__file__).resolve().parents[1]
CRATE = "astroframe-cli"


def say(message):
    print(message, flush=True)


def notice(message):
    """Shown on the page of the run, not only in the log of the step."""
    print(f"::notice::{message}", flush=True)


def fail(message):
    # GitHub reads an annotation to the end of the line.
    print(f"::error::{message}".replace("\n", "%0A"), flush=True)
    sys.exit(1)


def output(**values):
    """What later steps and jobs read."""
    with open(os.environ["GITHUB_OUTPUT"], "a") as file:
        for name, value in values.items():
            value = str(value).lower() if isinstance(value, bool) else value
            print(f"{name.replace('_', '-')}={value}", file=file)
            say(f"{name.replace('_', '-')}: {value}")


def manifest_version():
    with open(CLI / "Cargo.toml", "rb") as file:
        return tomllib.load(file)["package"]["version"]


def version_key(version):
    """Orders released versions. A pre-release comes before its release."""
    numbers, _, pre = version.partition("-")
    return [int(n) for n in numbers.split(".")], not pre, pre


def sha256(content):
    return hashlib.sha256(content).hexdigest()


def parse_sums(text):
    """`SHA256SUMS` as a dictionary from file name to checksum."""
    lines = [line.split() for line in text.splitlines() if line.strip()]
    return {name.lstrip("*"): checksum for checksum, name in lines}


# ---------------------------------------------------------------- HTTP


def request(method, url, token=None, body=None, kind="application/json", accept=None):
    """The content of the answer, or `None` when there is nothing at `url`."""
    sent = urllib.request.Request(url, method=method, data=body)
    # crates.io refuses a request that does not say what makes it.
    sent.add_header("User-Agent", "astroframe-release")
    if accept:
        sent.add_header("Accept", accept)
    if body is not None:
        sent.add_header("Content-Type", kind)
    if token:
        # Not sent on to where a download is redirected, which is another host.
        sent.add_unredirected_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(sent, timeout=120) as answer:
            return answer.read()
    except urllib.error.HTTPError as error:
        with error:
            if error.code == 404 and method == "GET":
                return None
            fail(f"{method} {url}: {error.code} {error.read().decode(errors='replace')[:500]}")
    except urllib.error.URLError as error:
        fail(f"{method} {url}: {error.reason}")


class GitHub:
    """The API of GitHub, as one token sees it."""

    def __init__(self, token):
        self.api = os.environ.get("GITHUB_API_URL", "https://api.github.com")
        self.token = token

    def call(self, method, path, **fields):
        url = path if path.startswith("http") else f"{self.api}{path}"
        body = json.dumps(fields).encode() if fields else None
        answer = request(method, url, self.token, body, accept="application/vnd.github+json")
        return json.loads(answer) if answer else None

    def get(self, path):
        return self.call("GET", path)

    def pages(self, path):
        page = 1
        while entries := self.get(f"{path}?per_page=100&page={page}"):
            yield from entries
            page += 1


# ---------------------------------------------------------------- the registry


class Registry:
    """What crates.io holds under one name, read from its sparse index."""

    def __init__(self, crate=CRATE):
        self.crate = crate
        self.index = os.environ.get("CRATES_INDEX", "https://index.crates.io")
        listing = request("GET", f"{self.index}/{crate[:2]}/{crate[2:4]}/{crate}")
        self.exists = listing is not None
        entries = [json.loads(line) for line in (listing or b"").splitlines()]
        self.checksums = {entry["vers"]: entry["cksum"] for entry in entries}

    def checksum(self, version):
        return self.checksums.get(version)

    def commit(self, version):
        """The commit that `version` was packaged from, or "" when the package does not say."""
        downloads = json.loads(request("GET", f"{self.index}/config.json"))["dl"]
        package = request("GET", f"{downloads}/{self.crate}/{version}/download")
        if package is None or sha256(package) != self.checksum(version):
            fail(f"the registry's {self.crate} {version} is not what its index says")
        with tarfile.open(fileobj=io.BytesIO(package)) as files:
            try:
                info = files.extractfile(f"{self.crate}-{version}/.cargo_vcs_info.json")
            except KeyError:
                return ""
            source = json.load(info)["git"]
        return "" if source.get("dirty") else source["sha1"]
