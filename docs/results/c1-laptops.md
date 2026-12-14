# C1 on real laptops

**Criterion C1:** two fresh installs on the same network discover each other
within 5 s and deliver a message with a median latency under 200 ms, in at
least 19 of 20 runs. The lab measures this in Docker (`testlab/c1.py`); this
test does the same between real laptops on a real network.

## Protocol

**Laptops.** Three laptops: one Windows, one macOS, one Linux. Test every pair
in one direction (Windows to macOS, macOS to Linux, Linux to Windows), so each
system both measures and answers once.

**Network.** One Wi-Fi network for all laptops. Write down:

- the network name and whether it is a home, school or phone hotspot network,
- whether multicast (mDNS) works on it: on if `list` shows the other laptop
  with `(lan)`, off if it only shows up as `(internet)` or not at all. Many
  school and guest networks turn it off ("client isolation"),
- the Wi-Fi band (2.4 or 5 GHz) if you can see it.

**Before each pair.**

1. Both laptops on the latest `main`, built with `cargo build -r`.
2. On the answering laptop: `cargo run -r`. Leave it running. Write down the
   peer ID on its first line.
3. Close other heavy programs (video calls, downloads) on both.

**Measure.** On the measuring laptop, from the repo root:

```bash
python3 testlab/c1_laptop.py --label <pair> --peer-id <peer ID from step 2>
```

`<pair>` names the pair in the result files, for example `win-to-mac`. The
script does 20 runs (`--runs` changes this). Each run starts a fresh copy of the
chat on this laptop (a new identity), runs `list` every 250 ms until the other
laptop shows up as `(lan)`, then sends 50 messages and times each one until it
is acknowledged. The pass rule is the same as in the lab: discovery at most
5000 ms, all 50 acknowledged, median under 200 ms. 19 of 20 runs must pass.

**After each pair.** Count the `c1-...` messages in the answering laptop's
window for the last run (should be 50). Copy
`testlab/results/c1-laptop-<pair>-summary.md` and `-runs.csv` into
`docs/results/laptops/` and fill in a row below.

## Results

| Date | Pair | Measuring laptop (OS) | Answering laptop (OS) | Network | Multicast | Runs passed | Discovery median (ms) | Latency median (ms) | Evidence |
| --- | --- | --- | --- | --- | --- | ---: | ---: | ---: | --- |
| | win-to-mac | | | | | / 20 | | | |
| | mac-to-linux | | | | | / 20 | | | |
| | linux-to-win | | | | | / 20 | | | |

C1 on laptops passes when every pair passes.

## What we did on <date>

Before the script existed, we tested several laptops on one network by hand:
they found each other and sent messages and files to each other. These notes
record that test; it was not timed, so it is not evidence for C1's numbers.

- Date and place: <date>, <place>
- Laptops and systems: <for example Windows 11, macOS 15, Ubuntu 24.04>
- Network: <name, kind of network, multicast on or off>
- What we did: <who sent what to whom: messages, files and their sizes>
- What worked: <...>
- What did not work, and what we did about it: <...>
