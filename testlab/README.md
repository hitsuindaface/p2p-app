# Test lab

The test lab runs p2p-app nodes in Docker containers. Each container is a fresh
install: it starts with no saved data and a new identity. The containers share
one private network. Before the app starts, `offline.sh` removes the
container's default route, so the nodes can reach each other but not the
internet. They can only find each other on the "LAN" (mDNS) and never touch the
public DHT or our relay.

We do not use a Docker network with `internal: true` for this: Docker then also
drops multicast between the containers, and mDNS stops working.

The C2 measurement uses `tc netem` inside the containers to limit the link
speed and add delay on purpose.

## Files

| File | What it is |
| --- | --- |
| `Dockerfile` | Builds the `p2p-app` binary and puts it in a small Debian image with `tc`, `iperf3`, `tcpdump` and `nc` |
| `compose.yaml` | Two nodes, `alice` and `bob`, on one network |
| `offline.sh` | Entry point of the image: cuts the container off from the internet, then starts the command |
| `smoke.sh` | The smoke test: do two nodes find each other and chat? |
| `c1.py` | Measures success criterion C1 over many fresh runs |
| `c2.py` | Measures success criterion C2: file speed against `iperf3`, the hash, and resume after a crash |
| `leak.py` | Leak test for T1 and T11: canaries in the packet capture, the logs and the files on disk |
| `labkit.py` | Shared code for the Python scripts: drives the chat in a container and times its output |
| `c1_laptop.py` | C1 on real laptops: the same measurement as `c1.py`, run on your own machine against a peer on the same Wi-Fi (protocol in `docs/results/c1-laptops.md`) |
| `sus.py` | Scores the user test: SUS per person, the mean, and the 3-minute task rule (protocol in `docs/user-test.md`) |
| `results/` | Logs from the last run. Not in git. |

## Run the smoke test

You need Docker with the Compose plugin. On Windows and WSL, Docker Desktop with
WSL integration turned on for your distribution is enough. From the repo root:

```bash
bash testlab/smoke.sh
```

The first run takes several minutes, because it compiles the app in the
container. Later runs reuse the cached build.

The script:

1. builds the image,
2. starts `bob` and checks that it has no route to the internet,
3. starts `alice`, which waits 5 s, runs `list`, waits 12 s, runs
   `send 0 hello-from-lab` and quits,
4. checks whether `tc qdisc add dev eth0 root netem delay 20ms` works in a container,
5. saves the logs of both nodes in `testlab/results/` and stops everything with
   `docker compose down`.

## What the result means

**PASS** means alice listed a peer marked `(lan)` and bob printed the message
`hello-from-lab`. So two fresh nodes found each other with mDNS and delivered a
message. The script then exits with 0.

**FAIL** means one of those two things did not happen. The script prints which
one and exits with 1. Read `testlab/results/alice.log` and `bob.log`.

The script also prints `netem: available` or `netem: NOT available` (with the
error). This does not change PASS or FAIL. It tells us whether this machine can
run the network tests that slow down the link. GitHub's runners support netem:
the first nightly run printed `netem: available`.

The same script runs every night on GitHub Actions
([`.github/workflows/lab.yml`](../.github/workflows/lab.yml)). The logs are
saved as a run artifact named `testlab-results`.

## Measure criterion C1

Criterion C1: two fresh installs on the same network discover each other within
5 s and deliver a message with a median latency under 200 ms, in at least 19 of
20 runs. `c1.py` measures this in the lab. It needs Docker and Python 3 (only
the standard library). From the repo root:

```bash
python3 testlab/c1.py              # 20 runs, takes about 10 minutes
python3 testlab/c1.py --runs 3     # a quick try
python3 testlab/c1.py --strict     # exit 1 when the criterion fails
```

Without `--strict` the script exits 0 even when the criterion fails, and 2 when
the lab itself breaks (for example Docker or the image build). Ctrl+C stops it
and still removes the containers.

### One run

1. `docker compose down -v`, so nothing is left from the run before.
2. Start a fresh `bob`, then a fresh `alice`. The script types alice's commands
   and stamps every line alice prints with the time it arrives.
3. **Discovery:** the time from alice's first output line until the first line
   marked `(lan)`. Alice runs `list` every 250 ms until bob shows up, so the
   time can be up to 250 ms too high. The script gives up after 15 s.
4. **Latency:** alice sends 50 messages, one after another
   (`send 0 c1-<run>-<i>`). Each message is timed from typing the command until
   alice prints that bob acknowledged it. `not sent: ...`, or no answer within
   5 s, counts as a failed message.
5. The script counts how many of the 50 texts appear in bob's log.

A run **passes** when discovery takes at most 5000 ms, all 50 messages are
acknowledged and their median latency is under 200 ms.

The criterion **passes** when at least 95% of the runs pass: 19 of 20.

### Output in `results/`

| File | What it holds |
| --- | --- |
| `c1-summary.md` | PASS or FAIL, runs passed out of N, the commit, the date, and a table with one row per run |
| `c1-runs.csv` | One row per run: `run, discovery_ms, median_ms, p95_ms, max_ms, acked, received_by_bob, pass` |
| `c1-latencies.csv` | Every single message latency: `run, i, ms` (empty `ms` = failed message) |
| `c1-logs/` | For each run: alice's output and the commands sent to it with times in ms, alice's error output, and bob's log |

In the nightly run, the summary table also appears on the run's page in the
Actions tab, and all files are in the `testlab-results` artifact.

### Limits

- The lab network is a Docker bridge on one machine, not real Wi-Fi. The real
  numbers for C1 come from the test on three laptops: `python3 testlab/c1_laptop.py
  --label <name>` on each, as described in `docs/results/c1-laptops.md`.
- Latency is measured on alice's clock only. It includes the time Docker takes
  to pass text into and out of the container.
- Discovery is only measured one way: alice finding bob.

## Measure criterion C2

Criterion C2 (see `docs/testing.md`): a 1 GB file arrives with the same hash,
at least half as fast as `iperf3` measured on the same link, in 10 of 10 runs.
Resume: kill the receiver at a random moment; after the restart the first chunk
asked for is the one after the last verified chunk, and the final hash
matches, in 10 of 10 runs.

```bash
python3 testlab/c2.py                          # 1 GB x 10, by hand; about 30 minutes
python3 testlab/c2.py --size 256M --runs 3     # what the nightly run does
python3 testlab/c2.py --rate 20mbit --delay 30ms   # another link
python3 testlab/c2.py --no-resume              # only the transfer part
```

Other options: `--seed N` repeats the same random kill moments, `--strict`
exits 1 when the criterion fails. Exit codes are the same as for `c1.py`.

### One run

Each run has two parts, each with fresh containers:

1. **Transfer.** `bob` starts with `P2P_ACCEPT_DIR=/received`, so it accepts
   every file. Both containers get `tc qdisc replace dev eth0 root netem rate
   <rate> delay <delay>` (default 100mbit and 10ms), so the link is limited the
   same way in both directions. `iperf3` measures the link from alice to bob
   for 10 s. Then alice makes a random file and runs `sendfile <bob's peer id>
   <file>`. The time runs from alice's `offered ...` line until bob's
   `file received ...` line. Both sides compute the file's SHA-256.
   A transfer **passes** when the SHA-256 matches and the file moved at least
   half as fast as `iperf3`.
2. **Resume.** alice offers another random file. After a random 20-70% of the
   time the link needs for it, `docker kill` stops bob. A new bob starts with
   the same `/received` volume, so the partial download is still there, and
   alice offers the file again. A resume **passes** when the file arrives and
   its SHA-256 matches. The CLI does not print which chunk it asks for first,
   so that part of the criterion is shown as "not shown by the CLI".

### Output in `results/`

| File | What it holds |
| --- | --- |
| `c2-summary.md` | PASS or FAIL, a table for the transfers and one for the resumes |
| `c2-runs.csv` | One row per transfer: `run, size_bytes, iperf_mbit_s, file_mbit_s, share_of_iperf, seconds, sha256_match, pass, error` |
| `c2-resume.csv` | One row per resume: `run, size_bytes, killed_after_s, partial_bytes_at_restart, after_restart, first_chunk_after_restart, sha256_match, pass` |
| `c2-logs/` | Both nodes' output with times, and their error output, per run |

### Limits

- netem limits a Docker bridge on one machine. The report must say which speed
  and delay were used.
- The CLI makes a new identity at every start, so the restarted bob has a new
  peer ID. A resume in the app would keep the identity.

## Leak test (T1, T11)

```bash
python3 testlab/leak.py            # about 1 minute
```

1. A fresh bob and a fresh alice, both with `RUST_LOG=trace`. alice's
   container starts `tcpdump -i eth0` before the app, so the capture holds all
   traffic between the nodes from the first packet.
2. alice sends 100 random canary strings (`CANARY` and 20 hex digits) as chat
   messages, and one file whose content is another canary.
3. **Positive control:** the same 100 canaries go from alice to bob in plain
   text with `nc` on TCP port 9999, inside the same capture. The search must
   find all 100 there; otherwise the test is INVALID, because the capture or
   the search does not work. This replaces the "plain-text build" in
   `docs/testing.md`, because we do not change product code.
4. The script puts every TCP stream in the capture back together and searches
   it and every UDP packet (mDNS) for the canaries. Streams on port 9999 are
   the control. It also searches both nodes' error output (the node's log) and
   every file the nodes created or changed in their containers
   (`docker diff`).

**PASS** means 0 of 101 canaries in the node traffic, the logs and on disk,
and 100 of 100 in the control.

Not searched, on purpose: the files bob received (`/received`, saved in plain
text by design), the file alice sent, the capture itself, and the chat window
(the CLI's standard output shows the messages). The summary lists them.

The T9 and T10 check (canaries, username and secret key in the profile folder)
is skipped for now: the CLI keeps no profile. It makes a new identity at every
start and opens no database. The summary says so. Until the CLI keeps a
profile, `tests/profile_on_disk.rs` does the same search on a profile made
with the storage API (`cargo test --test profile_on_disk`).

| File | What it holds |
| --- | --- |
| `leak-summary.md` | PASS, FAIL or INVALID, and how many canaries were found where |
| `leak-canaries.csv` | Each canary and where it was found |
| `leak-logs/` | The capture (`leak.pcap`), both nodes' output and error output |
