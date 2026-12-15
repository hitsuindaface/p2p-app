#!/usr/bin/env python3
"""Leak test for threats T1 (eavesdropping) and T11 (secrets in logs), plus the
on-disk check for T9 and T10 when the node keeps a profile.

1. A fresh bob (auto-accepts files into /received) and a fresh alice. alice's
   container starts tcpdump on eth0 before the app, so the capture holds all
   traffic between the two nodes from the first packet. Both nodes run with
   RUST_LOG=trace.
2. alice sends bob 100 random canary strings as chat messages and one file
   whose content is another canary.
3. Positive control: the same 100 canaries go from alice to bob in plain text
   with netcat (TCP port 9999), inside the same capture.
4. Search:
   - capture: every TCP stream is put back together and searched, and so is
     every UDP payload (mDNS). Streams on port 9999 are the control.
   - logs: both nodes' error output (stderr), where the node writes its log.
     Their standard output is the chat window, which shows messages on
     purpose; it is not searched.
   - disk: every file the nodes created or changed in their containers
     (`docker diff`), except the folders listed under "Not searched".
   - profile (T9, T10): the node's profile folder, for the canaries, the
     username and the identity's secret key. Skipped while the CLI keeps no
     profile.
Pass: 0 of 101 canaries in the node traffic, the logs and on disk, and the
control finds 100 of 100 (otherwise the test is invalid).

Run from anywhere:  python3 testlab/leak.py [--strict]
Results go to testlab/results/. Uses only the Python standard library (and
labkit.py next to this file).
"""

import argparse
import csv
import io
import secrets
import signal
import struct
import sys
import tarfile
import time

from labkit import (
    RESULTS,
    Cli,
    LabError,
    build_image,
    compose,
    container_ip,
    discover,
    docker,
    git_commit,
    publish_summary,
    remove_container,
    settle,
    stop_on_sigterm,
    utc_now,
    wait_running,
)

LOGS = RESULTS / "leak-logs"
ALICE, BOB = "p2p-leak-alice", "p2p-leak-bob"
CANARIES = 100
CONTROL_PORT = 9999
SEND_TIMEOUT = 10.0
FILE_TIMEOUT = 30.0
ENV = {"RUST_LOG": "trace"}
CAPTURE = "/tmp/leak.pcap"
CANARY_FILE = "/tmp/canary-file.txt"
# Not searched on disk, and why. Received files are plain text on purpose.
NOT_SEARCHED = {
    ALICE: {
        CANARY_FILE: "the file alice sends (the test's own input)",
        CAPTURE: "the packet capture",
        "/tmp/tcpdump.log": "tcpdump's own messages",
    },
    BOB: {
        "/received": "files bob received; saved in plain text on purpose",
        "/tmp/control.txt": "what netcat received (the positive control)",
    },
}
# Where the node keeps its profile (database, keys). The CLI has none yet: it makes a
# new identity at every start and opens no database (tempcli.rs, placeholder_identity).
PROFILE_DIR = None


def new_canary() -> str:
    return "CANARY" + secrets.token_hex(10)


# ---------------------------------------------------------------- pcap reading

def read_pcap(data: bytes):
    """Yields (protocol, src, sport, dst, dport, seq, payload) for every IPv4
    TCP or UDP packet of an Ethernet capture."""
    magic = data[:4]
    if magic in (b"\xd4\xc3\xb2\xa1", b"\x4d\x3c\xb2\xa1"):
        end = "<"
    elif magic in (b"\xa1\xb2\xc3\xd4", b"\xa1\xb2\x3c\x4d"):
        end = ">"
    else:
        raise LabError("the capture is not a pcap file")
    linktype = struct.unpack(end + "I", data[20:24])[0]
    if linktype != 1:
        raise LabError(f"the capture has link type {linktype}, expected Ethernet (1)")
    pos = 24
    while pos + 16 <= len(data):
        incl = struct.unpack(end + "I", data[pos + 8:pos + 12])[0]
        frame = data[pos + 16:pos + 16 + incl]
        pos += 16 + incl
        if len(frame) < 34 or frame[12:14] != b"\x08\x00":
            continue  # not IPv4
        ip = frame[14:]
        ihl = (ip[0] & 0x0F) * 4
        total = struct.unpack(">H", ip[2:4])[0]
        proto, src, dst = ip[9], ip[12:16], ip[16:20]
        body = ip[ihl:total]
        if proto == 6 and len(body) >= 20:
            sport, dport, seq = struct.unpack(">HHI", body[:8])
            off = (body[12] >> 4) * 4
            yield "tcp", src, sport, dst, dport, seq, body[off:]
        elif proto == 17 and len(body) >= 8:
            sport, dport = struct.unpack(">HH", body[:4])
            yield "udp", src, sport, dst, dport, 0, body[8:]


def streams(data: bytes):
    """Returns {(src, sport, dst, dport): bytes} with each TCP stream in order,
    and a list of UDP payloads."""
    segments, udp = {}, []
    for proto, src, sport, dst, dport, seq, payload in read_pcap(data):
        if proto == "udp":
            udp.append(((src, sport, dst, dport), payload))
        elif payload:
            segments.setdefault((src, sport, dst, dport), {})[seq] = payload
    out = {}
    for key, by_seq in segments.items():
        first = min(by_seq)  # streams here are far shorter than 4 GB: no wrap-around
        buf, end = bytearray(), 0
        for seq in sorted(by_seq, key=lambda s: (s - first) % (1 << 32)):
            rel, payload = (seq - first) % (1 << 32), by_seq[seq]
            if rel + len(payload) <= end:
                continue  # retransmission
            buf += payload[max(0, end - rel):]
            end = rel + len(payload)
        out[key] = bytes(buf)
    return out, udp


# ---------------------------------------------------------------- disk search

def changed_files(container: str) -> set[str]:
    """Paths `docker diff` reports as added or changed."""
    paths = set()
    for line in docker("diff", container).splitlines():
        kind, _, path = line.partition(" ")
        if kind in ("A", "C"):
            paths.add(path)
    return paths


def excluded(container: str, path: str) -> bool:
    return any(path == p or path.startswith(p + "/") for p in NOT_SEARCHED[container])


def disk_files(container: str) -> dict[str, bytes]:
    """Content of every regular file the container added or changed, except the
    excluded ones. /received is a volume, so docker diff does not list it."""
    wanted = {p for p in changed_files(container) if not excluded(container, p)}
    files = {}
    tar_bytes = docker("export", container, binary=True, timeout=600)
    with tarfile.open(fileobj=io.BytesIO(tar_bytes)) as tar:
        for member in tar:
            path = "/" + member.name.lstrip("./")
            if member.isfile() and path in wanted:
                files[path] = tar.extractfile(member).read()
    return files


# ---------------------------------------------------------------- the session

def start(name: str, service: str, log: str, env: dict, command=("p2p-app",)) -> Cli:
    remove_container(name)
    cli = Cli.in_container(service, name, LOGS / f"{log}-stderr.log", env=env, command=command)
    wait_running(name)
    return cli


def send_canaries(alice: Cli, canaries) -> int:
    acked = 0
    for canary in canaries:
        start_at = alice.count()
        alice.write(f"send 0 {canary}")
        got = alice.wait_for(
            lambda t, c=canary: (t.endswith(f": {c}") and "(you) -> " in t)
            or t.startswith(("not sent:", "usage:")),
            start_at,
            SEND_TIMEOUT,
        )
        if got and "(you) -> " in got[2]:
            acked += 1
    return acked


def session(canaries, file_canary):
    for name in (ALICE, BOB):
        remove_container(name)
    compose("down", "--volumes", "--timeout", "5", check=False)
    # The CLI does not create the folder for received files itself.
    bob = start(BOB, "bob", "bob", {**ENV, "P2P_ACCEPT_DIR": "/received"},
                command=("sh", "-c", "mkdir -p /received && exec p2p-app"))
    capture = (
        f"tcpdump -i eth0 -U -Z root -w {CAPTURE} 2>/tmp/tcpdump.log & sleep 1; exec p2p-app"
    )
    alice = start(ALICE, "alice", "alice", ENV, command=("sh", "-c", capture))
    t0 = time.monotonic()
    info = {}
    try:
        bob.peer_id()
        discovery, _ = discover(alice)
        if discovery is None or not settle(alice):
            raise LabError("alice did not find bob")
        info["acked"] = send_canaries(alice, canaries)

        docker("exec", ALICE, "sh", "-c", f"printf '%s\\n' {file_canary} > {CANARY_FILE}")
        alice.write(f"sendfile 0 {CANARY_FILE}")
        got = bob.wait_for(lambda t: t.startswith(("file received:", "file not received:")),
                           0, FILE_TIMEOUT)
        info["file"] = got[2] if got else "timed out"

        # Positive control: the same canaries in plain text, inside the same capture.
        docker("exec", "-d", BOB, "sh", "-c", f"nc -l {CONTROL_PORT} > /tmp/control.txt")
        time.sleep(0.5)
        plain = ("\n".join(canaries) + "\n").encode()
        docker("exec", "-i", ALICE, "nc", "-N", container_ip(BOB), str(CONTROL_PORT),
               input=plain, binary=True, timeout=30)
        time.sleep(1)  # let tcpdump write the last packets
    finally:
        alice.stop()
        bob.stop()
        alice.save_transcript(LOGS / "alice.log", t0)
        bob.save_transcript(LOGS / "bob.log", t0)
    return info


def copy_capture() -> bytes:
    """Copies the capture out of alice's stopped container."""
    tar_bytes = docker("cp", f"{ALICE}:{CAPTURE}", "-", binary=True)
    with tarfile.open(fileobj=io.BytesIO(tar_bytes)) as tar:
        member = tar.next()
        data = tar.extractfile(member).read()
    (LOGS / "leak.pcap").write_bytes(data)
    return data


def found_in(blobs, needles) -> set[str]:
    return {n for n in needles if any(n.encode() in b for b in blobs)}


def main() -> int:
    parser = argparse.ArgumentParser(description="Leak test for T1 and T11 in the test lab.")
    parser.add_argument("--strict", action="store_true", help="exit 1 when the test fails")
    args = parser.parse_args()

    signal.signal(signal.SIGTERM, stop_on_sigterm)
    LOGS.mkdir(parents=True, exist_ok=True)
    canaries = [new_canary() for _ in range(CANARIES)]
    file_canary = new_canary()
    everything = canaries + [file_canary]
    try:
        build_image()
        info = session(canaries, file_canary)

        pcap = copy_capture()
        tcp, udp = streams(pcap)
        node_traffic = [b for (k, b) in tcp.items() if CONTROL_PORT not in (k[1], k[3])]
        node_traffic += [p for (_, p) in udp]
        control = [b for (k, b) in tcp.items() if CONTROL_PORT in (k[1], k[3])]
        in_capture = found_in(node_traffic, everything)
        in_control = found_in(control, canaries)

        logs = [(LOGS / f"{n}-stderr.log").read_bytes() for n in ("alice", "bob")]
        in_logs = found_in(logs, everything)
        chat_ui = [(LOGS / f"{n}.log").read_bytes() for n in ("alice", "bob")]
        shown = found_in(chat_ui, everything)

        disk = {}
        for name in (ALICE, BOB):
            for path, content in disk_files(name).items():
                disk[f"{name}:{path}"] = content
        on_disk = found_in(disk.values(), everything)
        disk_hits = {
            c: [p for p, content in disk.items() if c.encode() in content] for c in on_disk
        }
    except LabError as e:
        print(f"leak.py: the lab broke: {e}", file=sys.stderr)
        return 2
    except KeyboardInterrupt:
        print("leak.py: stopped", file=sys.stderr)
        return 130
    finally:
        for name in (ALICE, BOB):
            remove_container(name)
        compose("down", "--volumes", "--timeout", "5", check=False)

    with open(RESULTS / "leak-canaries.csv", "w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(["canary", "kind", "in_capture", "in_control", "in_logs", "on_disk",
                      "shown_in_chat_window"])
        for c in everything:
            out.writerow([c, "file" if c == file_canary else "message", c in in_capture,
                          c in in_control if c != file_canary else "", c in in_logs,
                          c in on_disk, c in shown])

    control_ok = len(in_control) == CANARIES
    leaks = len(in_capture) + len(in_logs) + len(on_disk)
    ok = control_ok and leaks == 0 and info.get("acked") == CANARIES
    verdict = "PASS" if ok else ("INVALID" if not control_ok else "FAIL")
    n = len(everything)
    lines = [
        f"## Leak test (T1, T11) in the test lab: {verdict}",
        "",
        f"Commit `{git_commit()}`, {utc_now()}. {info.get('acked', 0)} of {CANARIES} canary "
        f"messages acknowledged; canary file: {info.get('file', '-')}.",
        "",
        "| Where | Canaries found | Pass rule |",
        "| --- | ---: | --- |",
        f"| Capture, node traffic (TCP streams and UDP) | {len(in_capture)} of {n} | 0 |",
        f"| Capture, plain-text control (netcat, port {CONTROL_PORT}) | {len(in_control)} of "
        f"{CANARIES} | {CANARIES} |",
        f"| Node logs (stderr of both nodes) | {len(in_logs)} of {n} | 0 |",
        f"| Files on disk (`docker diff`, both containers) | {len(on_disk)} of {n} | 0 |",
        f"| Chat window (stdout), for information | {len(shown)} of {n} | shown on purpose |",
        "",
        f"Files searched on disk: {len(disk)}"
        + (f" ({', '.join(sorted(disk))})" if disk else "") + ".",
        "",
        "Not searched:",
        "",
    ]
    for name, paths in NOT_SEARCHED.items():
        for path, why in paths.items():
            lines.append(f"- `{name}:{path}`: {why}")
    lines += [
        "- the chat window (stdout): it shows the messages on purpose",
        "",
        "Profile check (T9, T10): " + (
            "SKIPPED. The CLI keeps no profile: it makes a new identity at every start and "
            "opens no database, so there is no profile folder to search for the canaries, "
            "the username and the secret key. The same check runs on a profile made with the "
            "storage API in tests/profile_on_disk.rs."
            if PROFILE_DIR is None else f"searched {PROFILE_DIR}."
        ),
        "",
        "Notes:",
        "",
        "- RUST_LOG=trace is set on both nodes, but the CLI does not set up a tracing "
        "subscriber, so it adds no log output. The log is what the node writes to stderr.",
        "- The positive control replaces the plain-text build in docs/testing.md: it proves "
        "the capture and the search find plain text, without changing product code.",
    ]
    if disk_hits:
        lines += ["", "Canaries found on disk:", ""]
        lines += [f"- {c}: {', '.join(p)}" for c, p in disk_hits.items()]
    lines.append("")
    publish_summary("\n".join(lines), RESULTS / "leak-summary.md")
    return 1 if args.strict and not ok else 0


if __name__ == "__main__":
    sys.exit(main())
