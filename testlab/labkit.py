"""Shared helpers for the lab scripts (c1.py, c2.py, leak.py).

Drives p2p-app's text interface in Docker containers: starts a node, types
commands into it and stamps every line it prints with time.monotonic().
Uses only the Python standard library.
"""

import datetime
import os
import re
import subprocess
import threading
import time
from pathlib import Path

LAB = Path(__file__).resolve().parent
RESULTS = LAB / "results"
COMPOSE = ["docker", "compose", "-f", str(LAB / "compose.yaml")]

LIST_EVERY = 0.25  # seconds between `list` commands while waiting for a peer
DISCOVERY_GIVE_UP = 15.0
START_TIMEOUT = 60.0  # the node's first line; includes creating the container
SEARCH_END_TIMEOUT = 12.0  # a search ends after at most about 10 s

END_OF_SEARCH = re.compile(r"^(nobody found|search done, (\d+) found)$")
# The first line the CLI prints: "<name> (<peer id>)".
FIRST_LINE = re.compile(r"^\S+ \((12D3Koo\w+)\)$")


class LabError(Exception):
    """The lab itself broke (Docker, the image, the CLI), not the node under test."""


class Cli:
    """A running p2p-app command-line chat. Every output line is stamped with
    time.monotonic(). `argv` starts the process; stdout is read, stderr goes to
    `stderr_path`."""

    def __init__(self, argv: list[str], stderr_path: Path):
        self.stderr = open(stderr_path, "w")
        self.proc = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.stderr,
            text=True,
            bufsize=1,
        )
        self.lines: list[tuple[float, str]] = []
        self.commands: list[tuple[float, str]] = []
        self.changed = threading.Condition()
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    @classmethod
    def in_container(cls, service: str, name: str, stderr_path: Path, env=None, rm=False,
                     volumes=(), command=("p2p-app",)):
        """Starts p2p-app (or `command`, which must end by running it) in a new
        container of `service` called `name`. Without rm the container is kept
        after it stops, so its files can be inspected; remove it with
        remove_container(name)."""
        argv = COMPOSE + ["run", "-T", "--name", name]
        if rm:
            argv.append("--rm")
        for key, value in (env or {}).items():
            argv += ["-e", f"{key}={value}"]
        for volume in volumes:
            argv += ["-v", volume]
        return cls(argv + [service, *command], stderr_path)

    def _read(self):
        for line in self.proc.stdout:
            stamp = time.monotonic()
            with self.changed:
                self.lines.append((stamp, line.rstrip("\r\n")))
                self.changed.notify_all()
        with self.changed:
            self.changed.notify_all()

    def write(self, command: str) -> float:
        stamp = time.monotonic()
        self.commands.append((stamp, command))
        try:
            self.proc.stdin.write(command + "\n")
            self.proc.stdin.flush()
        except (BrokenPipeError, OSError) as e:
            raise LabError(f"the node stopped reading commands: {e}") from e
        return stamp

    def wait_for(self, match, start: int, timeout: float):
        """First line from index `start` on for which match(text) is true.
        Returns (index, stamp, text), or None after `timeout` seconds."""
        deadline = time.monotonic() + timeout
        with self.changed:
            while True:
                for i in range(start, len(self.lines)):
                    stamp, text = self.lines[i]
                    if match(text):
                        return i, stamp, text
                start = len(self.lines)
                left = deadline - time.monotonic()
                if left <= 0 or (self.proc.poll() is not None and not self.reader.is_alive()):
                    return None
                self.changed.wait(left)

    def wait_quiet(self, quiet: float, timeout: float):
        """Waits until the node has printed nothing for `quiet` seconds."""
        deadline = time.monotonic() + timeout
        with self.changed:
            while time.monotonic() < deadline:
                last = self.lines[-1][0] if self.lines else 0.0
                left = last + quiet - time.monotonic()
                if left <= 0:
                    return
                self.changed.wait(min(left, deadline - time.monotonic()))

    def count(self) -> int:
        with self.changed:
            return len(self.lines)

    def peer_id(self, timeout: float = START_TIMEOUT) -> tuple[str, float]:
        """The node's own PeerId from its first line, and when that line came."""
        first = self.wait_for(lambda _: True, 0, timeout)
        if first is None:
            raise LabError("the node printed nothing; see its stderr log")
        m = FIRST_LINE.match(first[2])
        if not m:
            raise LabError(f"unexpected first line from the node: {first[2]!r}")
        return m.group(1), first[1]

    def stop(self):
        if self.proc.poll() is None:
            try:
                self.write("quit")
            except LabError:
                pass
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        self.reader.join(timeout=5)
        self.stderr.close()

    def save_transcript(self, path: Path, t0: float):
        """stdout and the commands sent, in time order, in ms from t0."""
        events = [(s, "<", c) for s, c in self.commands] + [(s, ">", t) for s, t in self.lines]
        with open(path, "w") as f:
            for stamp, way, text in sorted(events, key=lambda e: e[0]):
                f.write(f"{(stamp - t0) * 1000:9.1f} ms {way} {text}\n")


def compose(*args, check=True, capture=False):
    result = subprocess.run(
        COMPOSE + list(args),
        stdout=subprocess.PIPE if capture else subprocess.DEVNULL,
        stderr=subprocess.PIPE if capture else subprocess.DEVNULL,
        text=True,
    )
    if check and result.returncode != 0:
        raise LabError(f"docker compose {' '.join(args)} failed ({result.returncode})")
    return result.stdout if capture else ""


def docker(*args, check=True, input=None, binary=False, timeout=None):
    """Runs `docker <args>` and returns its stdout (bytes if binary)."""
    result = subprocess.run(
        ["docker"] + list(args),
        input=input,
        capture_output=True,
        text=not binary,
        timeout=timeout,
    )
    if check and result.returncode != 0:
        err = result.stderr if not binary else result.stderr.decode(errors="replace")
        raise LabError(f"docker {' '.join(args[:3])} ... failed: {err.strip()}")
    return result.stdout


def build_image():
    print("Building the node image...", flush=True)
    if subprocess.run(COMPOSE + ["build", "--quiet"]).returncode != 0:
        raise LabError("building the node image failed")


def remove_container(name: str):
    subprocess.run(
        ["docker", "rm", "-f", name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )


def wait_running(name: str, timeout: float = START_TIMEOUT):
    """Waits until the container exists and runs (docker exec needs that)."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        state = subprocess.run(
            ["docker", "inspect", "-f", "{{.State.Running}}", name],
            capture_output=True,
            text=True,
        )
        if state.stdout.strip() == "true":
            return
        time.sleep(0.2)
    raise LabError(f"container {name} did not start")


def container_ip(name: str) -> str:
    ip = docker(
        "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name
    ).strip()
    if not ip:
        raise LabError(f"container {name} has no IP address")
    return ip


def netem(name: str, rate: str, delay: str):
    """Limits the container's outgoing traffic on eth0. Both sides need it for a
    symmetric link."""
    docker("exec", name, "tc", "qdisc", "replace", "dev", "eth0", "root", "netem",
           "rate", rate, "delay", delay)


def discover(node: Cli, give_up: float = DISCOVERY_GIVE_UP):
    """Runs `list` every LIST_EVERY s until a peer marked (lan) shows up.
    Returns (discovery_ms, t0) with t0 the node's first line; discovery_ms is
    None when nobody is found in time."""
    _, t0 = node.peer_id()
    deadline = t0 + give_up
    while time.monotonic() < deadline:
        node.write("list")
        # Search from the start: the answer may belong to an earlier `list`.
        found = node.wait_for(lambda t: "(lan)" in t, 0, LIST_EVERY)
        if found is not None:
            return round((found[1] - t0) * 1000), t0
    return None, t0


def settle(node: Cli) -> bool:
    """Makes sure `send 0` goes to the peer. Each `list` empties the CLI's peer
    list, and polling may have left a search running. So wait until the node is
    quiet, run one last `list` (it replaces any running search, which then
    prints nothing more) and wait for it to end with a peer in the list."""
    for _ in range(3):
        node.wait_quiet(0.5, SEARCH_END_TIMEOUT)
        start = node.count()
        node.write("list")
        end = node.wait_for(lambda t: END_OF_SEARCH.match(t) is not None, start, SEARCH_END_TIMEOUT)
        if end is not None and END_OF_SEARCH.match(end[2]).group(2) not in (None, "0"):
            return True
    return False


def git_commit() -> str:
    try:
        return subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=LAB,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")


def publish_summary(text: str, path: Path):
    """Writes the summary file, adds it to the GitHub Actions run page, prints it."""
    path.write_text(text)
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a") as f:
            f.write(text + "\n")
    print("\n" + text)


def stop_on_sigterm(*_):
    # CI cancels a job with SIGTERM; turn it into an exception so cleanup runs.
    raise KeyboardInterrupt
