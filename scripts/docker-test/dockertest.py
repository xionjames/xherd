"""Drive a real xherd container from the host (R-1314). Needs Docker and git.

A test runs inside `with Env() as env:`. It gets a workspace and two volumes of
its own, removes them on the way out, and prints the container's logs when it
fails. The job's runtime is `fake-agent.sh`, installed as an external plugin
that replaces `claude-code`, so the pack's commands still apply.
"""

import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
from contextlib import closing
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DATA = "/var/lib/xherd-daemon/data"
RUNTIME = "claude-code"
TIMEOUT = 120

# So that progress stays in order with the logs on stderr when piped.
sys.stdout.reconfigure(line_buffering=True)


class Failed(Exception):
    pass


def run(*argv, check=True):
    p = subprocess.run(argv, capture_output=True, text=True, timeout=600)
    if check and p.returncode != 0:
        raise Failed(f"{' '.join(argv)}: {p.stderr.strip()}")
    return p.stdout.strip()


def wait(what, probe, timeout=TIMEOUT):
    """The first truthy value of `probe()`."""
    end = time.monotonic() + timeout
    while True:
        value = probe()
        if value:
            return value
        if time.monotonic() > end:
            raise Failed(f"timed out after {timeout} s waiting for {what}")
        time.sleep(0.5)


class Env:
    def __enter__(self):
        # So that the daemon's user, another one, can read the workspace.
        os.umask(0o022)
        for s in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(s, lambda *_: sys.exit(1))
        self.id = f"xherd-test-{uuid.uuid4().hex[:8]}"
        # Under the repository: Docker Desktop and Colima share the home folder.
        self.ws = ROOT / "target" / "docker-test" / self.id
        self.ws.mkdir(parents=True)
        self.log = self.ws / "fake-agent.log"
        shutil.copy(HERE / "fake-agent.sh", self.ws)
        self.image = None
        self.url = None
        self.token = None
        return self

    def __exit__(self, kind, error, _trace):
        try:
            if kind:
                self.print_logs()
        finally:
            self.cleanup()
        if kind is Failed:
            print(f"FAILED: {error}", file=sys.stderr)
            sys.exit(1)

    def start(self, image):
        """Create the container on this run's workspace and volumes, start it
        and wait until it is healthy."""
        # The first image, for the cleanup: a later one may not even run.
        self.image = self.image or image
        run(
            "docker", "create", "--name", self.id,
            "-e", f"XHERD_WORKSPACE={self.ws}",
            "-e", f"XHERD_UID={os.getuid()}",
            "-e", f"XHERD_GID={os.getgid()}",
            "-p", "127.0.0.1::4740",
            "-v", f"{self.ws}:{self.ws}",
            "-v", f"{self.id}-home:/home/xherd",
            "-v", f"{self.id}-data:/var/lib/xherd-daemon",
            "--health-interval=2s",
            image,
        )
        self.install_runtime()
        run("docker", "start", self.id)
        wait(f"{image} to be healthy", self.healthy)
        port = run("docker", "port", self.id, "4740/tcp").splitlines()[0].rsplit(":", 1)[1]
        self.url = f"http://127.0.0.1:{port}"
        config = run("docker", "exec", self.id, "cat", f"{DATA}/config.json")
        self.token = json.loads(config)["userToken"]

    def install_runtime(self):
        """Copy the fake runtime's manifest into the stopped container; `xherd
        init` then gives it to the daemon's user."""
        stage = self.ws / "stage"
        plugin = stage / "data" / "plugins" / RUNTIME
        plugin.mkdir(parents=True, exist_ok=True)
        manifest = {
            "name": RUNTIME,
            "kind": "runtime",
            "version": "0.0.0",
            "label": "Fake agent",
            "description": "The Docker tests' runtime.",
            "data": {
                "terminal": {
                    "launch": ["sh", str(self.ws / "fake-agent.sh"), str(self.log)],
                    # A mode needs flags; the script ignores them.
                    "permissionModes": {
                        m: ["--mode", m] for m in ("ask", "edits", "auto", "all")
                    },
                }
            },
        }
        (plugin / "xherd-plugin.json").write_text(json.dumps(manifest))
        # `/.`: the folder's content, whatever the destination looks like.
        run("docker", "cp", f"{stage}/.", f"{self.id}:/var/lib/xherd-daemon")

    def healthy(self):
        state = json.loads(run("docker", "inspect", "-f", "{{json .State}}", self.id))
        if not state["Running"]:
            raise Failed(f"the container stopped with exit code {state['ExitCode']}")
        return state["Health"]["Status"] == "healthy"

    def api(self, method, path, body=None):
        request = urllib.request.Request(
            f"{self.url}/api/v1{path}",
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={
                "Authorization": f"Bearer {self.token}",
                "Content-Type": "application/json",
            },
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as answer:
                return json.load(answer)
        except urllib.error.HTTPError as e:
            raise Failed(f"{method} {path}: {e.code} {e.read().decode(errors='replace')}")
        except OSError as e:
            raise Failed(f"{method} {path}: {e}")

    def enable_runtime(self):
        # A first run in the container has every plugin switched off.
        off = self.api("GET", "/config")["config"]["disabledPlugins"]
        self.api("PUT", "/config", {"disabledPlugins": [p for p in off if p != RUNTIME]})

    def make_repo(self):
        repo = self.ws / "demo"
        run("git", "init", "-q", "-b", "main", str(repo))
        git = ("git", "-C", str(repo))
        run(*git, "config", "user.name", "Docker Test")
        run(*git, "config", "user.email", "test@example.invalid")
        (repo / "README.md").write_text("demo\n")
        run(*git, "add", "README.md")
        # The developer's signing setting and global hooks must not decide the test.
        quiet = ("-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null")
        run(*git, *quiet, "commit", "-q", "-m", "Initial commit")
        return repo

    def job(self, name):
        return self.api("GET", f"/jobs/{name}")["job"]

    def job_at_commit_gate(self, name):
        """A job that has stopped with the fake agent's proposal."""
        repo = self.make_repo()
        new = {
            "name": name,
            "repo": str(repo),
            "flow": "quick",
            "prompt": "Add hello",
            "autonomy": "ask",
            "runtime": RUNTIME,
        }
        try:
            self.api("POST", "/jobs", new)
        except Failed as e:
            if "unknown_flow" not in str(e):
                raise
            # An older image without `quick`.
            self.api("POST", "/jobs", new | {"flow": "feature"})

        def at_gate():
            job = self.job(name)
            if job["status"] in ("error", "cancelled", "done"):
                raise Failed(f"job {name} is {job['status']}")
            gate = job.get("gate") or {}
            return gate.get("kind") == "commit" and job["status"] == "waiting-input" and job

        return repo, wait("the commit gate", at_gate)

    def approve_commit(self, repo, name):
        """Approve the open proposal and check the commit is on the job's branch."""
        self.api("POST", f"/jobs/{name}/approve", {})

        def committed():
            job = self.job(name)
            return job["commits"][0]["status"] == "done" and job

        job = wait("the approved commit", committed)
        git = ("git", "-C", str(repo))
        subject = run(*git, "log", "-1", "--format=%s", job["branch"])
        content = run(*git, "show", f"{job['branch']}:hello.txt")
        if (subject, content) != ("Add hello", "hello"):
            raise Failed(f"branch {job['branch']} ends in {subject!r} with hello.txt {content!r}")

    def print_logs(self):
        def show(title, *argv):
            print(f"--- {title} ---", file=sys.stderr, flush=True)
            subprocess.run(argv, stdout=sys.stderr, stderr=sys.stderr)

        show("docker logs", "docker", "logs", self.id)
        show("health", "docker", "inspect", "-f", "{{json .State.Health}}", self.id)
        if self.log.is_file():
            print("--- fake agent ---", file=sys.stderr)
            print(self.log.read_text(errors="replace"), file=sys.stderr)

    def remove_container(self):
        run("docker", "rm", "-f", self.id, check=False)

    def read_data(self, label):
        """Stop the daemon and copy its data folder out: the schema version of
        the database and the names of the pre-migration copies."""
        run("docker", "stop", self.id)
        dest = self.ws / f"data-{label}"
        dest.mkdir()
        # Not `docker cp`: some engines show a stopped container no volumes.
        with open(f"{dest}.tar", "wb") as out:
            subprocess.run(
                ["docker", "run", "--rm", "-v", f"{self.id}-data:/v:ro", "--entrypoint", "tar",
                 self.image, "-C", f"/v/{Path(DATA).name}", "-cf", "-", "."],
                stdout=out, check=True, timeout=600,
            )
        run("tar", "-C", str(dest), "-xf", f"{dest}.tar")
        # On the copy, so SQLite may apply the WAL.
        with closing(sqlite3.connect(dest / "xherd.db")) as db:
            schema = db.execute("PRAGMA user_version").fetchone()[0]
        return schema, sorted(p.name for p in dest.glob("backups/pre-migrate-*.db"))

    def cleanup(self):
        # A second signal must not leave half of it behind.
        for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(s, signal.SIG_IGN)
        self.remove_container()
        run("docker", "volume", "rm", "-f", f"{self.id}-home", f"{self.id}-data", check=False)
        # The daemon's user owns some folders in the workspace: remove it as root.
        if self.image:
            run(
                "docker", "run", "--rm", "-v", f"{self.ws.parent}:/runs",
                "--entrypoint", "rm", self.image, "-rf", f"/runs/{self.id}",
                check=False,
            )
        shutil.rmtree(self.ws, ignore_errors=True)
        if self.ws.exists():
            print(f"left behind: {self.ws}", file=sys.stderr)
