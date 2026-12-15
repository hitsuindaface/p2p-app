## C1 in the test lab: PASS

**3 of 3 runs passed** (3 needed). Commit `01b11a8`, 2026-12-14 16:00 UTC.

| Run | Discovery (ms) | Median (ms) | p95 (ms) | Max (ms) | Acked | Received by bob | Pass |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 1 | 23 | 2.3 | 3.0 | 13.4 | 50/50 | 50/50 | yes |
| 2 | 21 | 2.1 | 2.4 | 12.9 | 50/50 | 50/50 | yes |
| 3 | 22 | 2.0 | 2.3 | 23.8 | 50/50 | 50/50 | yes |

A run passes when discovery is at most 5000 ms, all 50 messages are acknowledged and the median latency is under 200 ms.

Notes:

- The lab network is a Docker bridge on one machine, not real Wi-Fi.
- Discovery time includes up to 250 ms of polling: alice runs `list` every 250 ms until bob shows up.
- Latency is measured on alice's clock, from writing `send` to the acknowledgement line, so it includes Docker's stdin and stdout forwarding.
