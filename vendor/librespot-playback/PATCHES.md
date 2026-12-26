# Changes to librespot-playback 0.8.0

The crate as published on crates.io (MIT, `LICENSE` added from the librespot
repository), used through `[patch.crates-io]` in the root `Cargo.toml`.

Why: the player knows one song beside the one that plays, and loads it only in the
last 30 seconds. In a car the network can be gone by then.

- `player.rs`, `Player::preload_ahead`: loads the next songs early, one after the
  other, each once the one before is there to its end. They are opened the same way as
  the one song librespot preloads: the audio lies encrypted in temporary files that go
  away with the song, and the keys stay in the memory of the player. Nothing is written
  anywhere else.
  A request without an answer for 45 s is made again: librespot itself waits for ever, and
  no other song would be loaded after it.
- `player.rs`, `Player::loaded`: which songs are loaded, and whether to their end.
- `player.rs`, `as_asked`: when the release asked for has no files, librespot plays another
  one and told everybody the URI of that one. Now `AudioItem::uri` and `track_id` stay those
  that were asked for, as in all other events: a liked song would look as if it was not
  liked, and a tap would save a second release. The files, names and length are those of the
  release that plays. The key was always requested with the id asked for and the file that
  plays; that is as in librespot.
- `stretch.rs` and `Player::set_episode_speed`: episodes play faster or slower with the pitch
  they have (WSOLA, between the decoder and the loudness). At 100 per cent, and for songs
  always, the samples are not touched. All positions and lengths stay those of the episode; only
  the check whether the sound is late counts by the speed.
- `Player::set_sound`: the bitrate and the normalisation change while the player lives. The
  normalisation moves to its gain in a tenth of a second. The bitrate counts for songs that are
  loaded from then on, and what was loaded ahead stays: it may be all there is without a network.

The tests of `player.rs` run the real loop with a made-up decoder. How to run them is in the
PATCHES.md of librespot-connect; name `librespot-playback` instead.
