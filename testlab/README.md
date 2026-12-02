# Test lab

The test lab runs p2p-app nodes in Docker containers. Each container is a fresh
install: it starts with no saved data and a new identity. The containers share
one private network. Before the app starts, `offline.sh` removes the
container's default route, so the nodes can reach each other but not the
internet. They can only find each other on the "LAN" (mDNS) and never touch the
public DHT or our relay.

We do not use a Docker network with `internal: true` for this: Docker then also
drops multicast between the containers, and mDNS stops working.

Later tests will use `tc netem` inside the containers to make the network slow
or lossy on purpose, and run the criterion 1 and 2 measurements many times in a row.

## Files

| File | What it is |
| --- | --- |
| `Dockerfile` | Builds the `p2p-app` binary and puts it in a small Debian image with `tc` |
| `compose.yaml` | Two nodes, `alice` and `bob`, on one network |
| `offline.sh` | Entry point of the image: cuts the container off from the internet, then starts the command |
| `smoke.sh` | The smoke test: do two nodes find each other and chat? |
| `c1.py` | Measures success criterion C1 over many fresh runs |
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
  numbers for C1 come from the test on three laptops.
- Latency is measured on alice's clock only. It includes the time Docker takes
  to pass text into and out of the container.
- Discovery is only measured one way: alice finding bob.
