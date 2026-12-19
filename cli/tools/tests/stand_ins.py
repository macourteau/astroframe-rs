"""GitHub, crates.io and winget's repository, as far as a release talks to them, on this machine.

They keep the rules that a release depends on: a draft is seen only by who may write, a file cannot
be uploaded twice under one name, a version cannot be published twice, publishing a draft makes
the tag. Every change is counted, and one of them can be made to fail.
"""

import hashlib
import io
import itertools
import json
import tarfile
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REPOSITORY = "macourteau/astroframe-rs"
UPSTREAM = "microsoft/winget-pkgs"
FORK = "robot/winget-pkgs"
PACKAGES = "manifests/m/macourteau/astroframe"


def crate(version, commit, content=b"", dirty=False):
    """A package as far as anybody here reads one."""
    into = io.BytesIO()
    git = {"sha1": commit, **({"dirty": True} if dirty else {})}
    files = {"src/main.rs": content}
    if commit:
        files[".cargo_vcs_info.json"] = json.dumps({"git": git}).encode()
    with tarfile.open(fileobj=into, mode="w") as tar:
        for name, data in files.items():
            entry = tarfile.TarInfo(f"astroframe-cli-{version}/{name}")
            entry.size = len(data)
            tar.addfile(entry, io.BytesIO(data))
    return into.getvalue()


class Refused(Exception):
    pass


class World:
    """What is public, and what is only a draft."""

    def __init__(self):
        self.releases = []
        self.tags = {}
        self.crates = {}
        self.library = []  # the versions of the library on crates.io
        self.winget_versions = None  # `None` until a first submission was accepted
        self.refs = {f"{UPSTREAM}/heads/master": "base"}
        self.objects = {"base": {"sha": "base", "tree": {"sha": "base tree"}}}
        self.pulls = []
        self.numbers = itertools.count(1)
        # Every change that was asked for, and those that took effect.
        self.changes, self.effects = [], []
        # The number of the change that fails, and whether it takes effect all the same.
        self.failing, self.silently = None, False

    def change(self, what, effect):
        self.changes.append(what)
        fails = len(self.changes) - 1 == self.failing
        if fails and not self.silently:
            raise ConnectionError(what)
        result = effect()
        self.effects.append(what)
        if fails:
            raise ConnectionError(what)
        return result

    def publish_crate(self, version, package):
        def effect():
            if version in self.crates:
                raise Refused("already uploaded")
            self.crates[version] = package

        self.change(f"crate {version}", effect)

    def start(self):
        world = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def answer(self, status, content, **headers):
                self.send_response(status)
                for name, value in headers.items():
                    self.send_header(name, value)
                self.send_header("Content-Length", str(len(content)))
                self.end_headers()
                self.wfile.write(content)

            def handle_request(self):
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length)
                url = urllib.parse.urlparse(self.path)
                query = dict(urllib.parse.parse_qsl(url.query))
                try:
                    found = world.serve(self.command, url.path, query, body, self.headers)
                except ConnectionError:
                    return self.answer(500, b"made to fail")
                except Refused as refusal:
                    return self.answer(422, str(refusal).encode())
                if found is None:
                    return self.answer(404, b"Not Found")
                if isinstance(found, str):
                    return self.answer(302, b"", Location=found)
                if not isinstance(found, bytes):
                    found = json.dumps(found).encode()
                return self.answer(200, found)

            do_GET = do_POST = do_PATCH = do_PUT = do_DELETE = handle_request

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True).start()
        return self

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    # ------------------------------------------------------------ what the addresses lead to

    def serve(self, method, path, query, body, headers):
        writer = "Authorization" in headers
        parts = path.strip("/").split("/")
        match [method, *parts]:
            case ["GET", "index", "config.json"]:
                return {"dl": f"{self.url}/crates"}
            case ["GET", "index", "as", "tr", "astroframe"]:
                lines = (json.dumps({"vers": v, "cksum": "of the library"}) for v in self.library)
                return "\n".join(lines).encode()
            case ["GET", "index", _, _, _]:
                if not self.crates:
                    return None
                lines = (
                    {"vers": v, "cksum": hashlib.sha256(c).hexdigest()} for v, c in self.crates.items()
                )  # fmt: skip
                return "\n".join(json.dumps(line) for line in lines).encode()
            case ["GET", "crates", _, version, "download"]:
                return self.crates.get(version)
            case ["GET", "storage", number]:
                # Where a download is redirected to belongs to somebody else.
                if writer:
                    raise Refused("a token was sent to another host")
                return self.asset(int(number))[1]["content"]
            case ["GET", *_, "releases", "download", tag, name] if len(parts) == 6:
                return self.public_file(tag, name)
            case ["GET", "api", "user"]:
                return {"login": "robot"} if writer else None
            case [_, "api", "repos", owner, name, *rest]:
                repository = f"{owner}/{name}"
                if repository == REPOSITORY:
                    return self.own(method, rest, query, body, writer)
                return self.git(method, repository, rest, query, body)
        return None

    def public_file(self, tag, name):
        for release in self.releases:
            if release["tag_name"] == tag and not release["draft"]:
                for asset in release["assets"]:
                    if asset["name"] == name:
                        return asset["content"]
        return None

    def asset(self, number):
        return next(
            (r, a) for r in self.releases for a in r["assets"] if a["id"] == number
        )  # fmt: skip

    def shown(self, release):
        hide = {"content"}
        assets = [{k: v for k, v in a.items() if k not in hide} for a in release["assets"]]
        return {**release, "assets": assets}

    def own(self, method, rest, query, body, writer):
        """The repository of the release."""
        match [method, *rest]:
            case ["GET", "releases"]:
                seen = [self.shown(r) for r in self.releases if writer or not r["draft"]]
                size, page = int(query["per_page"]), int(query["page"])
                return seen[size * (page - 1) : size * page]
            case ["GET", "git", "ref", "tags", tag]:
                return {"object": {"sha": self.tags[tag]}} if tag in self.tags else None
            case ["GET", "releases", "assets", number]:
                return f"{self.url}/storage/{number}"
            case ["POST", "releases"]:
                return self.change("release", lambda: self.create(json.loads(body)))
            case ["PATCH", "releases", number]:
                fields = json.loads(body)
                what = "public" if fields.get("draft") is False else "retarget"
                return self.change(what, lambda: self.edit(int(number), fields))
            case ["POST", "releases", number, "assets"]:
                name = query["name"]
                return self.change(f"file {name}", lambda: self.upload(int(number), name, body))
            case ["DELETE", "releases", "assets", number]:
                release, asset = self.asset(int(number))
                return self.change("delete", lambda: release["assets"].remove(asset) or {})
        return None

    def create(self, fields):
        number = next(self.numbers)
        release = {
            **fields, "id": number, "assets": [],
            "upload_url": f"{self.url}/api/repos/{REPOSITORY}/releases/{number}/assets{{?name,label}}",
        }  # fmt: skip
        self.releases.insert(0, release)
        return self.shown(release)

    def edit(self, number, fields):
        release = next(r for r in self.releases if r["id"] == number)
        release.update(fields)
        if fields.get("draft") is False:
            self.tags.setdefault(release["tag_name"], release["target_commitish"])
        return self.shown(release)

    def upload(self, number, name, content, state="uploaded"):
        release = next(r for r in self.releases if r["id"] == number)
        if any(asset["name"] == name for asset in release["assets"]):
            raise Refused("already_exists")
        asset = next(self.numbers)
        release["assets"].append({
            "id": asset, "name": name, "state": state, "content": content,
            "url": f"{self.url}/api/repos/{REPOSITORY}/releases/assets/{asset}",
            "digest": f"sha256:{hashlib.sha256(content).hexdigest()}",
        })  # fmt: skip
        return {}

    def git(self, method, repository, rest, query, body):
        """winget's repository, and the fork of it."""
        fields = json.loads(body) if body else {}
        match [method, *rest]:
            case ["GET", "contents", *path] if "/".join(path) == PACKAGES:
                if self.winget_versions is None:
                    return None
                return [{"name": v, "type": "dir"} for v in self.winget_versions]
            case ["GET", "pulls"]:
                return [p for p in self.pulls if p["head"] == query["head"]]
            case ["POST", "pulls"]:
                return self.change("pull request", lambda: self.pull(fields))
            case ["GET", "git", "ref", "heads", branch]:
                sha = self.refs.get(f"{repository}/heads/{branch}")
                return {"object": {"sha": sha}} if sha else None
            case ["POST", "git", "refs"]:
                name = f"{repository}/{fields['ref'].removeprefix('refs/')}"
                if name in self.refs:
                    raise Refused("Reference already exists")
                return self.change("branch", lambda: self.refs.update({name: fields["sha"]}) or {})
            case ["PATCH", "git", "refs", "heads", branch]:
                return self.change("branch", lambda: self.refs.update({f"{repository}/heads/{branch}": fields["sha"]}) or {})  # fmt: skip
            case ["GET", "git", "commits", sha]:
                return self.objects[sha]
            case ["POST", "git", ("trees" | "commits") as kind]:
                return self.change(kind, lambda: self.keep(fields))
        return None

    def keep(self, fields):
        sha = f"object {next(self.numbers)}"
        self.objects[sha] = {**fields, "sha": sha}
        return self.objects[sha]

    def pull(self, fields):
        if fields["head"].replace(":", "/winget-pkgs/heads/") not in self.refs:
            raise Refused("no such branch")
        pull = {**fields, "state": "open", "html_url": f"https://example.org/{next(self.numbers)}"}
        self.pulls.append(pull)
        return pull
