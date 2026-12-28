# Changes to librespot-audio 0.8.0

The crate as published on crates.io (MIT, `LICENSE` added from the librespot
repository), used through `[patch.crates-io]` in the root `Cargo.toml`.

Why: each file has one request at a time, and a request had no time limit. When the
network goes away in a car, the answer never comes: the file stood still for good, also
when the network was back, and with it everything that waits for the file.

- `fetch/receive.rs`, `in_time`: a request that brings nothing for 10 s is given up
  (`AudioFetchParams::request_timeout`). After a second (`retry_pause`) its bytes may be asked
  for again, and a file in stream mode does that by itself (`ReceivedData::Failed`).
- `fetch/receive.rs`, `hand_on`: what came is there at once, in blocks of 64 KB, and stays when
  the request breaks off. It counted only once the whole request was over.
- `fetch/receive.rs`, `not_now`: too many requests at one moment do not end the file.
- `fetch/mod.rs`, `Read`: a reader that waits asks again for what failed.
- `fetch/mod.rs`, `StreamLoaderController::ask`, `available_from` and `available`: ask for a part
  without waiting, and tell how much is there. `Range` cannot be named from outside.
- `fetch/mod.rs`, `open_url`, `AudioFileShared::new` and `without_data`: for the tests.

`fetch/tests.rs` uses a small server on this computer. How to run the tests is in the
PATCHES.md of librespot-connect; name `librespot-audio` instead.
