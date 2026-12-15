#!/usr/bin/env python3
"""Measures success criterion C1 between real laptops, with the same timing,
pass rule and output format as c1.py in the Docker lab.

On the other laptop, start the chat and leave it running:

    cargo run -r

On this laptop, from the repo root:

    python3 testlab/c1_laptop.py --label win-to-mac --peer-id 12D3KooW...

The script builds p2p-app (release), then for each run starts a fresh copy on
this laptop (a new identity, as after a fresh install), times how long it takes
to list the other laptop as a LAN peer, sends 50 messages to it and times each
one until it is acknowledged. The other laptop's copy stays running between
runs. See docs/results/c1-laptops.md for the full protocol.

Without --peer-id the only LAN peer found is used; with several, give the ID
the other laptop printed on its first line.

Results go to testlab/results/c1-laptop-<label>-*. Uses only the Python
standard library (and labkit.py and c1.py next to this file).
"""

import argparse
import re
import signal
import statistics
import subprocess
import sys
import time
from pathlib import Path

from c1 import DISCOVERY_LIMIT_MS, MEDIAN_LIMIT_MS, MESSAGES, p95, send_messages, write_results
from labkit import (
    DISCOVERY_GIVE_UP,
    END_OF_SEARCH,
    LAB,
    LIST_EVERY,
    RESULTS,
    SEARCH_END_TIMEOUT,
    Cli,
    LabError,
    stop_on_sigterm,
)

REPO = LAB.parent
PEER_LINE = re.compile(r"^\s+\[(\d+)\] .* \(lan\) (\S+)$")


def build() -> Path:
    print("Building p2p-app (release)...", flush=True)
    if subprocess.run(["cargo", "build", "-r", "--bin", "p2p-app"], cwd=REPO).returncode != 0:
        raise LabError("cargo build failed")
    exe = REPO / "target" / "release" / ("p2p-app.exe" if sys.platform == "win32" else "p2p-app")
    if not exe.exists():
        raise LabError(f"{exe} not found after the build")
    return exe


def is_target(line: str, peer_id) -> bool:
    m = PEER_LINE.match(line)
    return bool(m) and (peer_id is None or m.group(2) == peer_id)


def discover(node: Cli, peer_id):
    """Like labkit.discover, but only counts the given peer."""
    _, t0 = node.peer_id()
    deadline = t0 + DISCOVERY_GIVE_UP
    while time.monotonic() < deadline:
        node.write("list")
        found = node.wait_for(lambda t: is_target(t, peer_id), 0, LIST_EVERY)
        if found is not None:
            return round((found[1] - t0) * 1000), t0
    return None, t0


def settle(node: Cli, peer_id):
    """Runs one last `list` once the node is quiet, and returns the other
    laptop's index in it (None if it is not there or not unique)."""
    for _ in range(3):
        node.wait_quiet(0.5, SEARCH_END_TIMEOUT)
        start = node.count()
        node.write("list")
        end = node.wait_for(lambda t: END_OF_SEARCH.match(t) is not None, start, SEARCH_END_TIMEOUT)
        if end is None:
            continue
        with node.changed:
            lines = [t for _, t in node.lines[start:end[0]]]
        matches = [PEER_LINE.match(t) for t in lines if is_target(t, peer_id)]
        if len(matches) == 1:
            return int(matches[0].group(1))
        if len(matches) > 1:
            raise LabError("several LAN peers found; give the other laptop's --peer-id")
    return None


def one_run(run: int, exe: Path, logs: Path, peer_id) -> dict:
    node = Cli([str(exe)], logs / f"run-{run:02d}-stderr.log")
    t0 = None
    latencies = []
    try:
        discovery_ms, t0 = discover(node, peer_id)
        index = settle(node, peer_id) if discovery_ms is not None else None
        if index is not None:
            latencies = send_messages(node, run, index)
    finally:
        node.stop()
        if t0 is not None:
            node.save_transcript(logs / f"run-{run:02d}.log", t0)
    acked = [ms for ms in latencies if ms is not None]
    row = {
        "run": run,
        "discovery_ms": discovery_ms if discovery_ms is not None else "",
        "median_ms": round(statistics.median(acked), 1) if acked else "",
        "p95_ms": round(p95(acked), 1) if acked else "",
        "max_ms": round(max(acked), 1) if acked else "",
        "acked": len(acked),
        # The other laptop's output is not read; check its window by hand.
        "received_by_bob": "?",
        "latencies": latencies,
    }
    row["pass"] = (
        discovery_ms is not None
        and discovery_ms <= DISCOVERY_LIMIT_MS
        and len(acked) == MESSAGES
        and statistics.median(acked) < MEDIAN_LIMIT_MS
    )
    return row


def main() -> int:
    parser = argparse.ArgumentParser(description="Measure success criterion C1 between laptops.")
    parser.add_argument("--label", required=True,
                        help="names this pair in the result files, for example win-to-mac")
    parser.add_argument("--peer-id", help="the other laptop's peer ID (its first line)")
    parser.add_argument("--runs", type=int, default=20, help="number of runs (default 20)")
    parser.add_argument("--strict", action="store_true", help="exit 1 when the criterion fails")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    if not re.fullmatch(r"[\w-]+", args.label):
        parser.error("--label may only hold letters, digits, - and _")

    signal.signal(signal.SIGTERM, stop_on_sigterm)
    prefix = f"c1-laptop-{args.label}"
    logs = RESULTS / f"{prefix}-logs"
    logs.mkdir(parents=True, exist_ok=True)
    rows = []
    try:
        exe = build()
        for run in range(1, args.runs + 1):
            row = one_run(run, exe, logs, args.peer_id)
            rows.append(row)
            print(
                f"run {run:2d}/{args.runs}: discovery {row['discovery_ms'] or '-'} ms, "
                f"median {row['median_ms'] or '-'} ms, acked {row['acked']}/{MESSAGES}: "
                f"{'pass' if row['pass'] else 'FAIL'}",
                flush=True,
            )
    except LabError as e:
        print(f"c1_laptop.py: {e}", file=sys.stderr)
        broke = 2
    except KeyboardInterrupt:
        print("c1_laptop.py: stopped", file=sys.stderr)
        broke = 130
    else:
        broke = 0

    notes = [
        f"- Pair: {args.label}. Fill in the operating systems, the network and whether "
        "multicast is on in docs/results/c1-laptops.md.",
        f"- Discovery time includes up to {int(LIST_EVERY * 1000)} ms of polling: this laptop "
        f"runs `list` every {int(LIST_EVERY * 1000)} ms until the other one shows up.",
        "- Latency is measured on this laptop's clock, from writing `send` to the "
        "acknowledgement line.",
        "- \"Received\" is not read from the other laptop (shown as ?); count the messages in "
        "its window.",
    ]
    ok = write_results(rows, args.runs, prefix=prefix, title=f"C1 on laptops ({args.label})",
                       notes=notes, peer="the other laptop") if rows else False
    if broke:
        return broke
    return 1 if args.strict and not ok else 0


if __name__ == "__main__":
    sys.exit(main())
