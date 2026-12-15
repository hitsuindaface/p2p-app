## C2 in the test lab: FAIL

**Transfer: 3 of 3 runs passed** (3 needed): PASS. 256 MiB per run over a link limited to 100mbit with 10ms delay each way (netem on both containers). Commit `01b11a8`, 2026-12-14 16:03 UTC.

| Run | iperf3 (Mbit/s) | File (Mbit/s) | Share of iperf3 | Seconds | SHA-256 | Pass | Error |
| ---: | ---: | ---: | ---: | ---: | --- | --- | --- |
| 1 | 94.8 | 64.7 | 0.68 | 33.2 | match | yes |  |
| 2 | 94.8 | 64.4 | 0.68 | 33.3 | match | yes |  |
| 3 | 94.8 | 62.9 | 0.66 | 34.1 | match | yes |  |

A transfer passes when the SHA-256 matches and the file moves at least 0.5 x as fast as iperf3 on the same link.

**Resume: 0 of 3 runs passed** (3 needed): FAIL.

| Run | Killed after (s) | Partial file at restart (bytes) | After restart | First chunk asked | SHA-256 | Pass |
| ---: | ---: | ---: | --- | --- | --- | --- |
| 1 | 8.1 | 62062592 | file not received: /received/4994d9d7-c2-resume.bin: File exists (os error 17) | not shown by the CLI | NO | no |
| 2 | 6.6 | 46071808 | file not received: /received/09c85249-c2-resume.bin: File exists (os error 17) | not shown by the CLI | NO | no |
| 3 | 12.1 | 91684864 | file not received: /received/50089fbc-c2-resume.bin: File exists (os error 17) | not shown by the CLI | NO | no |

A resume passes when the file arrives after the receiver was killed and restarted, and its SHA-256 matches. The CLI does not print which chunk is asked for first, so that part of C2 cannot be checked yet.

Notes:

- The lab network is a Docker bridge on one machine; netem sets the speed.
- File time runs from alice's `offered` line to bob's `file received` line.
- The CLI makes a new identity at every start, so the restarted bob has a new PeerId and alice has to offer the file again.

(Corrected by hand: this run printed PASS in the heading, which only counted the transfers, and the commit `68856d5`, read after someone else switched the working copy to another branch during the run. The image was built from `01b11a8` before the switch. c2.py now judges both parts in the heading.)
