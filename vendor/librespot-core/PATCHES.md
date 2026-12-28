# Changes to librespot-core 0.8.0

The crate as published on crates.io (MIT, `LICENSE` added from the librespot
repository), used through `[patch.crates-io]` in the root `Cargo.toml`. So every
librespot crate uses this one copy, also those that come from crates.io.

Why: librespot calls `exit(1)` when the account is not Premium, at the sign-in and also when
Spotify says so later. Here that ended the whole daemon, and CarPlay with it, and the next start
came to the same place.

- `session.rs`, `check_catalogue`: such an account still does not play. The session is shut down
  for good, sends nothing more, not even a request for the key of a song, and closes its connection.
  `Session::has_no_premium` and `no_premium` say why, `SessionError::NoPremium` is the error. The
  attributes of the account are not taken over.
- `session.rs`, `connect`: a login that is refused with "Premium account required" ends the same
  way. It looked like wrong credentials.
- `connection/handshake.rs`, `recv_packet`: an answer longer than 64 KB, or shorter than its own
  length, is an error. The number comes from whoever answers, before it is known to be Spotify: the
  text of a web server, such as the sign-in page of a Wi-Fi, reads as 1.2 GB of memory.
- `build.rs`: does not ask git. In this repository it would have told Spotify our commit, and
  built librespot anew with each commit. The values are those of the crate from crates.io.
- `Cargo.toml`, `tests/`: without the test that signs in at Spotify, and without two warnings of
  newer libraries that crates.io hides.

How to run the tests is in the PATCHES.md of librespot-connect; name `librespot-core` instead.
