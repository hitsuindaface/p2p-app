## Leak test (T1, T11) in the test lab: PASS

Commit `01b11a8`, 2026-12-14 16:07 UTC. 100 of 100 canary messages acknowledged; canary file: file received: /received/9ef0ce60-canary-file.txt (27 bytes) in 0.0s, 3 KB/s.

| Where | Canaries found | Pass rule |
| --- | ---: | --- |
| Capture, node traffic (TCP streams and UDP) | 0 of 101 | 0 |
| Capture, plain-text control (netcat, port 9999) | 100 of 100 | 100 |
| Node logs (stderr of both nodes) | 0 of 101 | 0 |
| Files on disk (`docker diff`, both containers) | 0 of 101 | 0 |
| Chat window (stdout), for information | 100 of 101 | shown on purpose |

Files searched on disk: 2 (p2p-leak-alice:/usr/sbin/docker-init, p2p-leak-bob:/usr/sbin/docker-init).

Not searched:

- `p2p-leak-alice:/tmp/canary-file.txt`: the file alice sends (the test's own input)
- `p2p-leak-alice:/tmp/leak.pcap`: the packet capture
- `p2p-leak-alice:/tmp/tcpdump.log`: tcpdump's own messages
- `p2p-leak-bob:/received`: files bob received; saved in plain text on purpose
- `p2p-leak-bob:/tmp/control.txt`: what netcat received (the positive control)
- the chat window (stdout): it shows the messages on purpose

Profile check (T9, T10): SKIPPED. The CLI keeps no profile: it makes a new identity at every start and opens no database, so there is no profile folder to search for the canaries, the username and the secret key. The same check runs on a profile made with the storage API in tests/profile_on_disk.rs.

Notes:

- RUST_LOG=trace is set on both nodes, but the CLI does not set up a tracing subscriber, so it adds no log output. The log is what the node writes to stderr.
- The positive control replaces the plain-text build in docs/testing.md: it proves the capture and the search find plain text, without changing product code.
