# Fuzzing (threat T7)

`cargo-fuzz` feeds random bytes into every parser of network input and reports
any crash (a panic, an overflow, or a memory error). This proves the T7 rule:
malformed input from a peer is rejected without a crash.

This folder is its own crate and its own Cargo workspace. It needs the nightly
toolchain, so `cargo xtask check` (stable) never builds it.

## Targets

| Target | What it parses |
| --- | --- |
| `envelope_open` | Raw envelope bytes through `crypto::envelope::open` (the seven receive checks) |
| `chat_message` | A received chat blob through `networking::protocol::open_message` |
| `chat_codec` | A chat stream through libp2p's CBOR codec (as the node decodes it), then the request handling; also the acknowledgement |
| `file_codec` | A file stream through the CBOR codec: offers, chunk lists and chunks, then `open_offer`, `check_chunk_list` and `check_chunk` |
| `file_offer` | A signed file offer through `networking::protocol::open_offer` |
| `chunk_list` | `crypto::file`'s chunk list and chunk checks, with size, index and id chosen by the input |
| `peer_identity` | The key file layout, stored key pairs, PeerIds and public keys, up to a safety number |

Each target starts from valid examples in `seeds/<target>/`, made by
`examples/make_seeds.rs`. The keys in `fuzz_targets/common.rs` are fixed, so the
seeds pass every check and the fuzzer starts deep inside the code.

## Run it

Once per machine:

```bash
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz --locked
```

Then, from this folder:

```bash
cargo +nightly fuzz run envelope_open corpus/envelope_open seeds/envelope_open -- -max_total_time=120
bash run.sh 120                              # every target for 120 s each
cargo +nightly run --example make_seeds      # write the seeds again
```

`corpus/`, `artifacts/` and `logs/` are not in git.

## Nightly

[`.github/workflows/fuzz.yml`](../.github/workflows/fuzz.yml) runs `run.sh` every
night at 03:47 UTC: one hour in total, 510 s per target. A crash fails the job,
and the crash inputs (`artifacts/`) and logs are saved as the run artifact
`fuzz-crashes`.

## When it finds a crash

```bash
cargo +nightly fuzz run <target> artifacts/<target>/crash-<hash>   # reproduce
cargo +nightly fuzz tmin <target> artifacts/<target>/crash-<hash>  # make the input minimal
```

Then write a unit test with the minimal input that fails before the fix, and
give it to the owner of the parser.
