#!/usr/bin/env python3
"""Measures success criterion C1 in the test lab.

C1: two fresh installs on the same network discover each other within 5 s and
deliver a message with median latency under 200 ms, in at least 19 of 20 runs.

One run:
  1. `docker compose down -v`, then a fresh bob (stdin kept open, like smoke.sh)
     and a fresh alice, driven through a pipe.
  2. Discovery: from alice's first output line until the first line with
     "(lan)". alice runs `list` every 250 ms until then (give up after 15 s).
  3. Latency: 50 messages, one after another. Each is timed from writing
     `send 0 <text>` to the acknowledgement line `... (you) -> ...: <text>`.
  4. bob's log is checked for how many of the 50 texts arrived.

A run passes when discovery <= 5000 ms, all 50 messages are acknowledged and
the median latency is < 200 ms. The criterion passes when at least 95% of the
runs pass (19 of 20).

Run from anywhere:  python3 testlab/c1.py [--runs N] [--strict]
Results go to testlab/results/. Uses only the Python standard library.
"""

import argparse
import csv
import datetime
import math
import os
import re
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

LAB = Path(__file__).resolve().parent
RESULTS = LAB / "results"
LOGS = RESULTS / "c1-logs"
COMPOSE = ["docker", "compose", "-f", str(LAB / "compose.yaml")]

MESSAGES = 50
DISCOVERY_LIMIT_MS = 5000
MEDIAN_LIMIT_MS = 200
PASS_SHARE = 19 / 20

LIST_EVERY = 0.25  # seconds between `list` commands while waiting for bob
DISCOVERY_GIVE_UP = 15.0
START_TIMEOUT = 60.0  # alice's first line; includes creating the container
SEARCH_END_TIMEOUT = 12.0  # a search ends after at most about 10 s
SEND_TIMEOUT = 5.0
LATE_ANSWER_WAIT = 15.0  # after a timeout, wait for the CLI to finish that send

END_OF_SEARCH = re.compile(r"^(nobody found|search done, (\d+) found)$")


class LabError(Exception):
    """The lab itself broke (Docker, the image, the CLI), not the node under test."""


class Alice:
    """A fresh alice container. Every output line is stamped with time.monotonic()."""

    def __init__(self, run: int):
        self.stderr = open(LOGS / f"run-{run:02d}-alice-stderr.log", "w")
        self.proc = subprocess.Popen(
            COMPOSE + ["run", "--rm", "-T", "alice", "p2p-app"],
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
            raise LabError(f"alice stopped reading commands: {e}") from e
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
        """Waits until alice has printed nothing for `quiet` seconds."""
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
        """alice's stdout and the commands sent to it, in time order, in ms from t0."""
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


def discover(alice: Alice):
    """Returns (discovery_ms, t0). discovery_ms is None when bob is not found in time."""
    first = alice.wait_for(lambda _: True, 0, START_TIMEOUT)
    if first is None:
        raise LabError("alice printed nothing; see the run's alice-stderr.log")
    _, t0, _ = first
    deadline = t0 + DISCOVERY_GIVE_UP
    while time.monotonic() < deadline:
        alice.write("list")
        # Search from the start: the answer may belong to an earlier `list`.
        found = alice.wait_for(lambda t: "(lan)" in t, 0, LIST_EVERY)
        if found is not None:
            return round((found[1] - t0) * 1000), t0
    return None, t0


def settle(alice: Alice) -> bool:
    """Makes sure `send 0` goes to bob. Each `list` empties the CLI's peer list,
    and polling may have left a search running. So wait until alice is quiet,
    run one last `list` (it replaces any running search, which then prints
    nothing more) and wait for it to end with bob in the list."""
    for _ in range(3):
        alice.wait_quiet(0.5, SEARCH_END_TIMEOUT)
        start = alice.count()
        alice.write("list")
        end = alice.wait_for(lambda t: END_OF_SEARCH.match(t) is not None, start, SEARCH_END_TIMEOUT)
        if end is not None and END_OF_SEARCH.match(end[2]).group(2) not in (None, "0"):
            return True
    return False


def send_messages(alice: Alice, run: int):
    """Returns one latency in ms per message, or None for a failed message."""
    latencies = []
    for i in range(1, MESSAGES + 1):
        text = f"c1-{run}-{i}"
        start = alice.count()
        sent = alice.write(f"send 0 {text}")

        def answer(line, text=text):
            return ("(you) -> " in line and line.endswith(f": {text}")) or line.startswith(
                ("not sent:", "usage:")
            )

        got = alice.wait_for(answer, start, SEND_TIMEOUT)
        if got is None:
            latencies.append(None)
            # The CLI handles one command at a time: let it finish this send,
            # so the next answer is not taken for this one.
            alice.wait_for(answer, start, LATE_ANSWER_WAIT)
        elif "(you) -> " in got[2]:
            latencies.append((got[1] - sent) * 1000)
        else:
            latencies.append(None)
    return latencies


def received_by_bob(run: int) -> int:
    log = compose("logs", "--no-color", "--no-log-prefix", "bob", capture=True)
    (LOGS / f"run-{run:02d}-bob.log").write_text(log)
    pattern = re.compile(rf": (c1-{run}-\d+)$")
    return len({m.group(1) for line in log.splitlines() if (m := pattern.search(line))})


def p95(values):
    ordered = sorted(values)
    return ordered[math.ceil(0.95 * len(ordered)) - 1]


def one_run(run: int) -> dict:
    compose("down", "--volumes", "--timeout", "5")
    compose("up", "-d", "bob")
    alice = Alice(run)
    t0 = None
    try:
        discovery_ms, t0 = discover(alice)
        latencies = []
        if discovery_ms is not None and settle(alice):
            latencies = send_messages(alice, run)
    finally:
        alice.stop()
        if t0 is not None:
            alice.save_transcript(LOGS / f"run-{run:02d}-alice.log", t0)
    received = received_by_bob(run)

    acked = [ms for ms in latencies if ms is not None]
    row = {
        "run": run,
        "discovery_ms": discovery_ms if discovery_ms is not None else "",
        "median_ms": round(statistics.median(acked), 1) if acked else "",
        "p95_ms": round(p95(acked), 1) if acked else "",
        "max_ms": round(max(acked), 1) if acked else "",
        "acked": len(acked),
        "received_by_bob": received,
    }
    row["pass"] = (
        discovery_ms is not None
        and discovery_ms <= DISCOVERY_LIMIT_MS
        and len(acked) == MESSAGES
        and statistics.median(acked) < MEDIAN_LIMIT_MS
    )
    row["latencies"] = latencies
    return row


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


def summary(rows, runs: int) -> tuple[str, bool]:
    passed = sum(1 for r in rows if r["pass"])
    needed = math.ceil(PASS_SHARE * runs - 1e-9)
    ok = len(rows) == runs and passed >= needed
    verdict = "PASS" if ok else "FAIL"
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    lines = [
        f"## C1 in the test lab: {verdict}",
        "",
        f"**{passed} of {runs} runs passed** ({needed} needed). "
        f"Commit `{git_commit()}`, {date}.",
        "",
        "| Run | Discovery (ms) | Median (ms) | p95 (ms) | Max (ms) | Acked | Received by bob | Pass |",
        "| ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    ]
    for r in rows:
        lines.append(
            f"| {r['run']} | {r['discovery_ms']} | {r['median_ms']} | {r['p95_ms']} | "
            f"{r['max_ms']} | {r['acked']}/{MESSAGES} | {r['received_by_bob']}/{MESSAGES} | "
            f"{'yes' if r['pass'] else 'no'} |"
        )
    lines += [
        "",
        f"A run passes when discovery is at most {DISCOVERY_LIMIT_MS} ms, all {MESSAGES} "
        f"messages are acknowledged and the median latency is under {MEDIAN_LIMIT_MS} ms.",
        "",
        "Notes:",
        "",
        "- The lab network is a Docker bridge on one machine, not real Wi-Fi.",
        f"- Discovery time includes up to {int(LIST_EVERY * 1000)} ms of polling: alice runs "
        f"`list` every {int(LIST_EVERY * 1000)} ms until bob shows up.",
        "- Latency is measured on alice's clock, from writing `send` to the acknowledgement "
        "line, so it includes Docker's stdin and stdout forwarding.",
        "",
    ]
    return "\n".join(lines), ok


def write_results(rows, runs: int) -> bool:
    fields = ["run", "discovery_ms", "median_ms", "p95_ms", "max_ms", "acked", "received_by_bob", "pass"]
    with open(RESULTS / "c1-runs.csv", "w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
        out.writeheader()
        out.writerows(rows)
    with open(RESULTS / "c1-latencies.csv", "w", newline="") as f:
        out = csv.writer(f)
        out.writerow(["run", "i", "ms"])
        for r in rows:
            for i, ms in enumerate(r["latencies"], start=1):
                out.writerow([r["run"], i, "" if ms is None else round(ms, 1)])
    text, ok = summary(rows, runs)
    (RESULTS / "c1-summary.md").write_text(text)
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a") as f:
            f.write(text + "\n")
    print("\n" + text)
    return ok


def stop_on_sigterm(*_):
    # CI cancels a job with SIGTERM; turn it into an exception so cleanup runs.
    raise KeyboardInterrupt


def main() -> int:
    parser = argparse.ArgumentParser(description="Measure success criterion C1 in the test lab.")
    parser.add_argument("--runs", type=int, default=20, help="number of runs (default 20)")
    parser.add_argument("--strict", action="store_true", help="exit 1 when the criterion fails")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")

    signal.signal(signal.SIGTERM, stop_on_sigterm)
    LOGS.mkdir(parents=True, exist_ok=True)
    rows = []
    try:
        print("Building the node image...", flush=True)
        if subprocess.run(COMPOSE + ["build", "--quiet"]).returncode != 0:
            raise LabError("building the node image failed")
        for run in range(1, args.runs + 1):
            row = one_run(run)
            rows.append(row)
            print(
                f"run {run:2d}/{args.runs}: discovery {row['discovery_ms'] or '-'} ms, "
                f"median {row['median_ms'] or '-'} ms, acked {row['acked']}/{MESSAGES}, "
                f"bob got {row['received_by_bob']}/{MESSAGES}: "
                f"{'pass' if row['pass'] else 'FAIL'}",
                flush=True,
            )
    except LabError as e:
        print(f"c1.py: the lab broke: {e}", file=sys.stderr)
        broke = 2
    except KeyboardInterrupt:
        print("c1.py: stopped", file=sys.stderr)
        broke = 130
    else:
        broke = 0
    finally:
        subprocess.run(
            COMPOSE + ["down", "--volumes", "--timeout", "5"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if rows and len(rows) < args.runs:
            print(f"c1.py: only {len(rows)} of {args.runs} runs finished", file=sys.stderr)

    # Partial results are written too, but they never pass.
    ok = write_results(rows, args.runs) if rows else False
    if broke:
        return broke
    return 1 if args.strict and not ok else 0


if __name__ == "__main__":
    sys.exit(main())
