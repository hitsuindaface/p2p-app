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
Results go to testlab/results/. Uses only the Python standard library
(and labkit.py next to this file).
"""

import argparse
import csv
import math
import re
import signal
import statistics
import subprocess
import sys

from labkit import (
    COMPOSE,
    RESULTS,
    Cli,
    LabError,
    build_image,
    compose,
    discover,
    git_commit,
    publish_summary,
    remove_container,
    settle,
    stop_on_sigterm,
    utc_now,
)

LOGS = RESULTS / "c1-logs"

MESSAGES = 50
DISCOVERY_LIMIT_MS = 5000
MEDIAN_LIMIT_MS = 200
PASS_SHARE = 19 / 20

LIST_EVERY = 0.25  # must match labkit.LIST_EVERY; shown in the summary
SEND_TIMEOUT = 5.0
LATE_ANSWER_WAIT = 15.0  # after a timeout, wait for the CLI to finish that send


def send_messages(alice: Cli, run: int, index: int = 0):
    """Sends MESSAGES messages to peer `index` of alice's last list. Returns one
    latency in ms per message, or None for a failed message."""
    latencies = []
    for i in range(1, MESSAGES + 1):
        text = f"c1-{run}-{i}"
        start = alice.count()
        sent = alice.write(f"send {index} {text}")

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
    name = f"p2p-c1-alice-{run}"
    remove_container(name)
    alice = Cli.in_container("alice", name, LOGS / f"run-{run:02d}-alice-stderr.log", rm=True)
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


LAB_NOTES = [
    "- The lab network is a Docker bridge on one machine, not real Wi-Fi.",
    f"- Discovery time includes up to {int(LIST_EVERY * 1000)} ms of polling: alice runs "
    f"`list` every {int(LIST_EVERY * 1000)} ms until bob shows up.",
    "- Latency is measured on alice's clock, from writing `send` to the acknowledgement "
    "line, so it includes Docker's stdin and stdout forwarding.",
]


def summary(rows, runs: int, title="C1 in the test lab", notes=LAB_NOTES, peer="bob") -> tuple[str, bool]:
    passed = sum(1 for r in rows if r["pass"])
    needed = math.ceil(PASS_SHARE * runs - 1e-9)
    ok = len(rows) == runs and passed >= needed
    verdict = "PASS" if ok else "FAIL"
    date = utc_now()
    lines = [
        f"## {title}: {verdict}",
        "",
        f"**{passed} of {runs} runs passed** ({needed} needed). "
        f"Commit `{git_commit()}`, {date}.",
        "",
        f"| Run | Discovery (ms) | Median (ms) | p95 (ms) | Max (ms) | Acked | Received by {peer} | Pass |",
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
        *notes,
        "",
    ]
    return "\n".join(lines), ok


def write_results(rows, runs: int, prefix="c1", **summary_args) -> bool:
    fields = ["run", "discovery_ms", "median_ms", "p95_ms", "max_ms", "acked", "received_by_bob", "pass"]
    with open(RESULTS / f"{prefix}-runs.csv", "w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore", lineterminator="\n")
        out.writeheader()
        out.writerows(rows)
    with open(RESULTS / f"{prefix}-latencies.csv", "w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(["run", "i", "ms"])
        for r in rows:
            for i, ms in enumerate(r["latencies"], start=1):
                out.writerow([r["run"], i, "" if ms is None else round(ms, 1)])
    text, ok = summary(rows, runs, **summary_args)
    publish_summary(text, RESULTS / f"{prefix}-summary.md")
    return ok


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
        build_image()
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
