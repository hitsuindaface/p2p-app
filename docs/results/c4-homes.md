# C4 between homes

**Criterion C4 (connection part):** two peers in two different homes connect
within 30 s in at least 8 of 10 tries. Direct and relayed connections are
counted separately. The lab cannot prove this: home routers and their NAT are
the point of the test.

## Protocol

**Pairs.** At least two pairs of homes. For each home write down the internet
provider and the kind of connection (fibre, cable, mobile broadband), but not
the address.

**Before each pair.**

1. Both laptops on the latest `main`, built with `cargo build -r`.
2. Both on their home network (not a phone hotspot, unless that is what you
   want to test; then write it down).
3. Agree on a time by phone or chat. One person is A, the other B.

**One try.**

1. A and B both start the chat at the same time: `cargo run -r` (or the desktop
   app). A fresh start each try.
2. A starts a stopwatch at start, runs `list` and repeats it until B shows up
   as `(internet)`. A new user can take up to about a minute to appear in the
   DHT; that time is part of the result.
3. A sends `send <index> try-<n>`. The try is **connected** when A sees the
   acknowledgement line `... (you) -> ...: try-<n>`. Stop the stopwatch there.
4. Write down the time and the route (see below). A try that is not connected
   after 30 s fails; write down the last error (`not sent: ...`).
5. Both quit (`quit`) and wait 10 s before the next try.

Do 10 tries per pair. A pair passes with 8 or more tries connected within 30 s.

## Reading the route

How the data travels is shown by the `Route` event from the networking
library (on `main` since pull request #17). It is sent each time the route to
a peer changes, once data has gone over the connection:

- **CLI:** a line `route to <peer ID>: <route>` each time the route changes.
  Write down the last one before the acknowledgement.
- **Desktop app:** the badge at the top of the chat shows the same thing.

| Shown | Meaning | Counted as |
| --- | --- | --- |
| `Lan` / "LAN" | Same local network | not a home-to-home result; check the setup |
| `Direct` / "Direct" | Straight to a public address, no hole punching | direct |
| `HolePunched` / "Hole punched" | Direct after DCUtR hole punching through the routers | direct |
| `Relay` / "Via relay" | Through our relay server | relayed |

## Results

| Date | Pair (home A / home B) | Connection A / B | Try | Seconds to connected | Route | Connected in 30 s | Error if not |
| --- | --- | --- | ---: | ---: | --- | --- | --- |
| | | | 1 | | | | |
| | | | 2 | | | | |
| | | | 3 | | | | |
| | | | 4 | | | | |
| | | | 5 | | | | |
| | | | 6 | | | | |
| | | | 7 | | | | |
| | | | 8 | | | | |
| | | | 9 | | | | |
| | | | 10 | | | | |

Copy the table for each pair.

## Summary

| Pair | Tries connected in 30 s | Direct | Hole punched | Relayed | Pass (8 of 10) |
| --- | ---: | ---: | ---: | ---: | --- |
| | / 10 | | | | |
| | / 10 | | | | |
