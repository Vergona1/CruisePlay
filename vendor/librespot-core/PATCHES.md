# Changes to librespot-core 0.8.0

The crate as published on crates.io (MIT, `LICENSE` added from the librespot
repository), used through `[patch.crates-io]` in the root `Cargo.toml`. So every
librespot crate uses this one copy, also those that come from crates.io.

- `build.rs`: does not ask git. In this repository it would have told Spotify our commit, and
  built librespot anew with each commit. The values are those of the crate from crates.io.
- `Cargo.toml`, `tests/`: without the test that signs in at Spotify.
