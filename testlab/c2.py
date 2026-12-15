#!/usr/bin/env python3
"""Measures success criterion C2 in the test lab: file transfer speed, integrity
and resume.

C2 (docs/testing.md): a run passes when a 1 GB file arrives with the same hash,
at least half as fast as iperf3 measured on the same link; 10 of 10 runs.
Resume: kill the receiver at a random moment; the first chunk asked for after
the restart is the one after the last verified chunk, and the final hash
matches; 10 of 10 runs.

Each run has two parts, both with fresh containers:

Transfer
  1. A fresh bob (auto-accepts files into /received, P2P_ACCEPT_DIR) and a
     fresh alice. Both get `tc netem rate R delay D` on eth0, so the link is
     limited the same way in both directions.
  2. iperf3 from alice to bob for 10 s: the baseline for this link.
  3. alice makes a random file, then `sendfile <bob's peer id> <file>`.
     Time: from alice's "offered ..." line to bob's "file received ..." line.
  4. SHA-256 of the file on both sides.
  Pass: same SHA-256 and file speed >= 0.5 x iperf3 speed.

Resume
  1. alice offers another random file of the same size. After a random part
     of the time the link needs for it (20-70 %), bob's container is killed.
  2. A new bob container starts with the same /received volume (the partial
     download is still there). alice offers the same file again.
  3. Pass: the file arrives and its SHA-256 matches. The CLI does not print
     which chunk is asked for first, so that part of the criterion is
     recorded as "not shown" and must be checked once the CLI prints it.

Run from anywhere:
  python3 testlab/c2.py [--size 1G] [--runs 10] [--rate 100mbit] [--delay 10ms]
                        [--no-resume] [--seed N] [--strict]
Results go to testlab/results/. Uses only the Python standard library (and
labkit.py next to this file).
"""

import argparse
import csv
import json
import random
import re
import signal
import sys
import time

from labkit import (
    RESULTS,
    Cli,
    LabError,
    build_image,
    compose,
    container_ip,
    docker,
    git_commit,
    netem,
    publish_summary,
    remove_container,
    stop_on_sigterm,
    utc_now,
    wait_running,
)

LOGS = RESULTS / "c2-logs"
SPEED_SHARE = 0.5  # file speed must be at least this share of iperf3's
IPERF_SECONDS = 10
VOLUME = "p2p-c2-received"
ALICE, BOB = "p2p-c2-alice", "p2p-c2-bob"
OFFER_TIMEOUT = 20.0  # mDNS discovery plus hashing the file
SEND_RETRY = 0.5

OFFERED = re.compile(r"^offered (\S+) as ([0-9a-f]{8})$")
NOT_SENT = re.compile(r"^file not sent: (.*)$")
RECEIVED = re.compile(r"^file received: (\S+) \((\d+) bytes\) in ([\d.]+)s")
NOT_RECEIVED = re.compile(r"^file not received: (.*)$")


def parse_size(text: str) -> int:
    m = re.fullmatch(r"(\d+)([KMG]?)", text.strip().upper())
    if not m:
        raise argparse.ArgumentTypeError(f"bad size {text!r}; use for example 1G, 256M")
    return int(m.group(1)) * {"": 1, "K": 1 << 10, "M": 1 << 20, "G": 1 << 30}[m.group(2)]


def human(size: int) -> str:
    for unit, factor in (("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)):
        if size >= factor:
            return f"{size / factor:g} {unit}"
    return f"{size} B"


def clean():
    for name in (ALICE, BOB, BOB + "-2"):
        remove_container(name)
    compose("down", "--volumes", "--timeout", "5", check=False)
    docker("volume", "rm", "-f", VOLUME, check=False)


def start_bob(name: str, log: str) -> tuple[Cli, str]:
    remove_container(name)
    bob = Cli.in_container(
        "bob",
        name,
        LOGS / f"{log}-stderr.log",
        env={"P2P_ACCEPT_DIR": "/received"},
        volumes=[f"{VOLUME}:/received"],
    )
    wait_running(name)
    peer, _ = bob.peer_id()
    return bob, peer


def start_alice(log: str) -> Cli:
    remove_container(ALICE)
    alice = Cli.in_container("alice", ALICE, LOGS / f"{log}-stderr.log")
    wait_running(ALICE)
    alice.peer_id()
    return alice


def iperf(server: str) -> float:
    """iperf3 from alice to `server` over TCP; returns bits per second."""
    docker("exec", "-d", server, "iperf3", "-s", "-1")
    ip = container_ip(server)
    for _ in range(20):
        result = docker("exec", ALICE, "iperf3", "-c", ip, "-t", str(IPERF_SECONDS), "-J",
                        check=False)
        try:
            return float(json.loads(result)["end"]["sum_received"]["bits_per_second"])
        except (ValueError, KeyError, TypeError):
            time.sleep(0.5)  # the server was not listening yet
    raise LabError("iperf3 gave no result")


def make_file(path: str, size: int) -> str:
    docker("exec", ALICE, "sh", "-c", f"head -c {size} /dev/urandom > {path}", timeout=600)
    return sha256(ALICE, path)


def sha256(container: str, path: str) -> str:
    out = docker("exec", container, "sha256sum", path, check=False, timeout=600)
    return out.split()[0] if out else ""


def offer(alice: Cli, peer: str, path: str):
    """Sends `sendfile` until alice reports the offer. Returns (stamp, hex8)."""
    deadline = time.monotonic() + OFFER_TIMEOUT
    while True:
        start = alice.count()
        alice.write(f"sendfile {peer} {path}")
        got = alice.wait_for(
            lambda t: OFFERED.match(t) or NOT_SENT.match(t), start, OFFER_TIMEOUT
        )
        if got and OFFERED.match(got[2]):
            return got[1], OFFERED.match(got[2]).group(2)
        if time.monotonic() > deadline:
            raise LabError(f"alice could not offer the file: {got[2] if got else 'no answer'}")
        time.sleep(SEND_RETRY)  # bob not discovered yet


def wait_received(bob: Cli, timeout: float):
    """Returns (stamp, line) for bob's "file received" or "file not received"
    line, or None on timeout."""
    got = bob.wait_for(lambda t: RECEIVED.match(t) or NOT_RECEIVED.match(t), 0, timeout)
    return (got[1], got[2]) if got else None


def transfer_run(run: int, size: int, rate: str, delay: str) -> dict:
    clean()
    tag = f"run-{run:02d}"
    bob, bob_id = start_bob(BOB, f"{tag}-bob")
    alice = start_alice(f"{tag}-alice")
    t0 = time.monotonic()
    row = {"run": run, "size_bytes": size}
    try:
        netem(ALICE, rate, delay)
        netem(BOB, rate, delay)
        bps = iperf(BOB)
        row["iperf_mbit_s"] = round(bps / 1e6, 1)
        sent_hash = make_file("/tmp/c2.bin", size)
        expected = size * 8 / bps
        offered_at, hex8 = offer(alice, bob_id, "/tmp/c2.bin")
        got = wait_received(bob, max(120.0, 10 * expected))
        if got and RECEIVED.match(got[1]):
            secs = got[0] - offered_at
            row["seconds"] = round(secs, 1)
            row["file_mbit_s"] = round(size * 8 / secs / 1e6, 1)
            row["share_of_iperf"] = round(size * 8 / secs / bps, 2)
            row["sha256_match"] = sha256(BOB, f"/received/{hex8}-c2.bin") == sent_hash
            row["error"] = ""
        else:
            row.update(seconds="", file_mbit_s="", share_of_iperf="", sha256_match=False)
            row["error"] = got[1] if got else "timed out"
    finally:
        alice.stop()
        bob.stop()
        alice.save_transcript(LOGS / f"{tag}-alice.log", t0)
        bob.save_transcript(LOGS / f"{tag}-bob.log", t0)
    row["pass"] = bool(row.get("sha256_match")) and (row.get("share_of_iperf") or 0) >= SPEED_SHARE
    return row


def resume_run(run: int, size: int, rate: str, delay: str, rng: random.Random) -> dict:
    clean()
    tag = f"run-{run:02d}-resume"
    bob, bob_id = start_bob(BOB, f"{tag}-bob1")
    alice = start_alice(f"{tag}-alice")
    bob2 = None
    t0 = time.monotonic()
    row = {"run": run, "size_bytes": size, "first_chunk_after_restart": "not shown by the CLI"}
    try:
        netem(ALICE, rate, delay)
        netem(BOB, rate, delay)
        # The link speed without iperf3, from netem's rate, to pick the kill moment.
        bps = parse_rate(rate)
        sent_hash = make_file("/tmp/c2-resume.bin", size)
        share = rng.uniform(0.2, 0.7)
        offered_at, hex8 = offer(alice, bob_id, "/tmp/c2-resume.bin")
        kill_after = share * size * 8 / bps
        early = bob.wait_for(lambda t: RECEIVED.match(t) or NOT_RECEIVED.match(t), 0, kill_after)
        if early:
            raise LabError(f"bob finished before the kill: {early[2]}")
        docker("kill", BOB)
        row["killed_after_s"] = round(time.monotonic() - offered_at, 1)
        bob.stop()

        bob2, bob2_id = start_bob(BOB + "-2", f"{tag}-bob2")
        part = docker("exec", BOB + "-2", "stat", "-c", "%s",
                      f"/received/{hex8}-c2-resume.bin.part", check=False).strip()
        row["partial_bytes_at_restart"] = int(part) if part.isdigit() else 0
        netem(BOB + "-2", rate, delay)
        offer(alice, bob2_id, "/tmp/c2-resume.bin")
        got = wait_received(bob2, max(120.0, 10 * size * 8 / bps))
        if got and RECEIVED.match(got[1]):
            row["after_restart"] = "received"
            row["sha256_match"] = sha256(BOB + "-2", f"/received/{hex8}-c2-resume.bin") == sent_hash
        else:
            row["after_restart"] = got[1] if got else "timed out"
            row["sha256_match"] = False
    finally:
        alice.stop()
        bob.stop()
        alice.save_transcript(LOGS / f"{tag}-alice.log", t0)
        bob.save_transcript(LOGS / f"{tag}-bob1.log", t0)
        if bob2:
            bob2.stop()
            bob2.save_transcript(LOGS / f"{tag}-bob2.log", t0)
    row["pass"] = row.get("after_restart") == "received" and row["sha256_match"]
    return row


def parse_rate(rate: str) -> float:
    m = re.fullmatch(r"(\d+(?:\.\d+)?)([kmg]?)bit", rate.lower())
    if not m:
        raise argparse.ArgumentTypeError(f"bad rate {rate!r}; use for example 100mbit")
    return float(m.group(1)) * {"": 1, "k": 1e3, "m": 1e6, "g": 1e9}[m.group(2)]


def summary(rows, resumes, args) -> tuple[str, bool]:
    passed = sum(1 for r in rows if r["pass"])
    t_ok = len(rows) == args.runs and passed == args.runs
    r_ok = resumes is None or (
        len(resumes) == args.runs and all(r["pass"] for r in resumes)
    )
    lines = [
        f"## C2 in the test lab: {'PASS' if t_ok and r_ok else 'FAIL'}",
        "",
        f"**Transfer: {passed} of {args.runs} runs passed** ({args.runs} needed): "
        f"{'PASS' if t_ok else 'FAIL'}. "
        f"{human(args.size)} per run over a link limited to {args.rate} with {args.delay} "
        f"delay each way (netem on both containers). Commit `{git_commit()}`, {utc_now()}.",
        "",
        "| Run | iperf3 (Mbit/s) | File (Mbit/s) | Share of iperf3 | Seconds | SHA-256 | Pass | Error |",
        "| ---: | ---: | ---: | ---: | ---: | --- | --- | --- |",
    ]
    for r in rows:
        lines.append(
            f"| {r['run']} | {r.get('iperf_mbit_s', '')} | {r.get('file_mbit_s', '')} | "
            f"{r.get('share_of_iperf', '')} | {r.get('seconds', '')} | "
            f"{'match' if r.get('sha256_match') else 'NO'} | {'yes' if r['pass'] else 'no'} | "
            f"{r.get('error', '')} |"
        )
    lines += [
        "",
        f"A transfer passes when the SHA-256 matches and the file moves at least "
        f"{SPEED_SHARE:g} x as fast as iperf3 on the same link.",
        "",
    ]
    if resumes is not None:
        r_passed = sum(1 for r in resumes if r["pass"])
        lines += [
            f"**Resume: {r_passed} of {args.runs} runs passed** ({args.runs} needed): "
            f"{'PASS' if r_ok else 'FAIL'}.",
            "",
            "| Run | Killed after (s) | Partial file at restart (bytes) | After restart | "
            "First chunk asked | SHA-256 | Pass |",
            "| ---: | ---: | ---: | --- | --- | --- | --- |",
        ]
        for r in resumes:
            lines.append(
                f"| {r['run']} | {r.get('killed_after_s', '')} | "
                f"{r.get('partial_bytes_at_restart', '')} | {r.get('after_restart', '')} | "
                f"{r['first_chunk_after_restart']} | "
                f"{'match' if r.get('sha256_match') else 'NO'} | {'yes' if r['pass'] else 'no'} |"
            )
        lines += [
            "",
            "A resume passes when the file arrives after the receiver was killed and "
            "restarted, and its SHA-256 matches. The CLI does not print which chunk is "
            "asked for first, so that part of C2 cannot be checked yet.",
            "",
        ]
    lines += [
        "Notes:",
        "",
        "- The lab network is a Docker bridge on one machine; netem sets the speed.",
        "- File time runs from alice's `offered` line to bob's `file received` line.",
        "- The CLI makes a new identity at every start, so the restarted bob has a new "
        "PeerId and alice has to offer the file again.",
        "",
    ]
    return "\n".join(lines), t_ok and r_ok


def write_results(rows, resumes, args) -> bool:
    fields = ["run", "size_bytes", "iperf_mbit_s", "file_mbit_s", "share_of_iperf",
              "seconds", "sha256_match", "pass", "error"]
    with open(RESULTS / "c2-runs.csv", "w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore", restval="",
                             lineterminator="\n")
        out.writeheader()
        out.writerows(rows)
    if resumes is not None:
        fields = ["run", "size_bytes", "killed_after_s", "partial_bytes_at_restart",
                  "after_restart", "first_chunk_after_restart", "sha256_match", "pass"]
        with open(RESULTS / "c2-resume.csv", "w", newline="") as f:
            out = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore", restval="",
                             lineterminator="\n")
            out.writeheader()
            out.writerows(resumes)
    text, ok = summary(rows, resumes, args)
    publish_summary(text, RESULTS / "c2-summary.md")
    return ok


def main() -> int:
    parser = argparse.ArgumentParser(description="Measure success criterion C2 in the test lab.")
    parser.add_argument("--size", type=parse_size, default=parse_size("1G"),
                        help="file size, for example 1G or 256M (default 1G)")
    parser.add_argument("--runs", type=int, default=10, help="number of runs (default 10)")
    parser.add_argument("--rate", default="100mbit", help="netem rate (default 100mbit)")
    parser.add_argument("--delay", default="10ms", help="netem delay each way (default 10ms)")
    parser.add_argument("--no-resume", action="store_true", help="skip the resume part")
    parser.add_argument("--seed", type=int, help="random seed for the kill moments")
    parser.add_argument("--strict", action="store_true", help="exit 1 when the criterion fails")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    parse_rate(args.rate)

    signal.signal(signal.SIGTERM, stop_on_sigterm)
    LOGS.mkdir(parents=True, exist_ok=True)
    rng = random.Random(args.seed)
    rows, resumes = [], None if args.no_resume else []
    try:
        build_image()
        for run in range(1, args.runs + 1):
            row = transfer_run(run, args.size, args.rate, args.delay)
            rows.append(row)
            print(
                f"run {run:2d}/{args.runs}: iperf3 {row.get('iperf_mbit_s', '-')} Mbit/s, "
                f"file {row.get('file_mbit_s') or '-'} Mbit/s, "
                f"SHA-256 {'match' if row.get('sha256_match') else 'NO'}: "
                f"{'pass' if row['pass'] else 'FAIL'} {row.get('error', '')}",
                flush=True,
            )
            if resumes is not None:
                r = resume_run(run, args.size, args.rate, args.delay, rng)
                resumes.append(r)
                print(
                    f"         resume: killed after {r.get('killed_after_s', '-')} s, "
                    f"{r.get('partial_bytes_at_restart', '-')} bytes kept, after restart: "
                    f"{r.get('after_restart', '-')}: {'pass' if r['pass'] else 'FAIL'}",
                    flush=True,
                )
    except LabError as e:
        print(f"c2.py: the lab broke: {e}", file=sys.stderr)
        broke = 2
    except KeyboardInterrupt:
        print("c2.py: stopped", file=sys.stderr)
        broke = 130
    else:
        broke = 0
    finally:
        clean()

    ok = write_results(rows, resumes, args) if rows else False
    if broke:
        return broke
    return 1 if args.strict and not ok else 0


if __name__ == "__main__":
    sys.exit(main())
