# Changes to librespot-connect 0.8.0

The crate as published on crates.io (MIT, `LICENSE` added from the librespot
repository), used through `[patch.crates-io]` in the root `Cargo.toml`. Drop it
when a librespot release plays the picked song.

Why: a song picked in a playlist on the phone started the first song of the
playlist. A list is loaded page by page, but the song was looked up only in what
was loaded at that moment, and "not found" became index 0.

- `model.rs`: `WantedTrack` holds all a play command says about the song (uri, uid,
  index) and takes the uri from the page in the command when only the uid or the
  index is given. `position_in` finds it; an index never beats a known song. Tests.
- `spirc.rs`, `locate_track`: loads further pages until the song is there (at most
  30 pages and 6 s), then reloads a list that was kept from before, and at last
  adds the song to the list (`state/context.rs`, `insert_track`). With neither a
  uri nor a usable index the command fails instead of playing the first song.
- `spirc.rs`, `handle_skip_to`: a skip to a song that is not among the next ones
  jumps to it (`state/tracks.rs`, `jump_to_track`). It looped forever or stopped.
- `spirc.rs`, `handle_load`: forgets an unfinished transfer. Shuffle waits only for
  pages of the list, not for autoplay.
- `spirc.rs`, `handle_next_context`: when the last page is given up, the queue is still
  built from the others.
- `context_resolver.rs`, `state/transfer.rs`: when the playing song is not in the
  loaded list it stays the current one; it was replaced by the first song.
- `context_resolver.rs`: a list whose request failed once can be loaded again. It
  stayed blocked, because the time since the failure was always 0.
- `spirc.rs`, `Spirc::view`: what another device of the account plays, and the next
  songs here.
- `spirc.rs`, end of `run`: when the connection is lost the player goes on with what is
  loaded. It was stopped as if somebody had asked for it.
- `spirc.rs`, `notify`: waits 3 s for an answer and not for ever. Without a network the
  loop hung there, and the next song did not start.
- `spirc.rs`, `handle_connection_id_update`: a device that plays tells so when only the
  dealer was away. It loaded its own older state and jumped back.
- `spirc.rs`, `handle_player_event`: only follows tracks that were loaded from here. The
  player outlives a session, and the end of a track it was told by others stopped it or
  skipped the next one.
- `ConnectConfig::wait_for_command`: does not take over the last state by itself.

What plays, and what comes next:

- `spirc.rs`, `handle_prev`: on the first song it starts that song anew. The music stopped.
- `spirc.rs`, `handle_play`: after the end of a list it starts the list again, also for
  `play_pause` and for a transfer to the device that is active already. Nothing brought
  the music back.
- `spirc.rs`, `handle_load`: when the new list does not come within 6 s, everything stays
  as it was: list, options, next songs and queue. The old list was thrown away first.
  `SpircView::loads_failed` counts it. A device that is not the active one becomes it with
  the load, and only when the list is there: the music of the phone does not stop for nothing.
- `spirc.rs`, `load_unless_replaced`: a pause, another list or the end of the session does not
  wait for a slow list, and nothing of that one is left. Other commands wait for it in their order.
- `spirc.rs`, `show_state`: tells the player shuffle and repeat after the work and only
  when they changed. They were told before it, or not at all for a new list, a transfer
  and a skip while one song repeats.
- `spirc.rs`, `replace_context`: a shuffled list whose pages still come is shuffled as far
  as it is there, and again after the last page. Nothing was next until then.
- `shuffle_vec.rs`, `unshuffle`: also right when the list grew after it was shuffled.
- `state/tracks.rs`, `fill_up_next_tracks`: a repeated list counts its rounds, plays the first
  song in each of them and is shuffled anew. It is not repeated before its last page is there.
- `state/tracks.rs`, `overflow`: songs that have no place among the 80 next ones wait there.
  Each `prev` and each song added to the queue lost one.
- `state/context.rs`, `go_on_in_list`, and `last_of_list`: the list goes on after its last song
  when a song plays that is not in it. It began again at its first song.
- `state/handle.rs`: repeat changes only what follows this round of the list. Shuffle and
  repeat are refused before they are set while similar songs play.
- `LoadRequestOptions::queued_track`, `queue` and `similar`: go on with a song of the queue,
  with a queue, or with similar songs, and still know the list.
- `state/tracks.rs`, `put_in_front`: the queue always stands in front of the list. The song that
  `prev` left stood in front of the queue, and shuffle or a tap on a song then lost the queue.
- `state/tracks.rs`, `drop_similar` and `end_with_list`: when similar songs are turned off, the
  list is what goes on, also while a song of the queue plays. The next song failed, and the
  rest of the queue was lost. `next_track` and `prev_track` play their song also when what
  follows it is not known.
- `context_resolver.rs`, `try_page_again`: a page of the list that does not come is asked for
  again after 5 s, then ever later, at most every minute, and at once when the list is nearly
  over (`hurry`). It was left out, and the list ended there. A page that is refused is still
  left out. When the last song plays and similar songs are to follow, nobody waits any longer
  for it. A repeated list goes round without it (`spirc.rs`, `handle_next`), and music that
  was moved here goes on with the part that is there (`finish_transfer`). The list of such
  music is asked for again in the same way when its first request fails: the music stopped
  after one song, and the queue of the phone was lost. When that song is over before the list
  comes, it stays the current one, and the list still finds its place.
- `state/options.rs`, `shuffle_rest`: a page that comes late is mixed only with the songs that
  were not heard yet.
- `state/context.rs`, `add_similar`: more similar songs follow the similar ones. They were added
  to the list, so nothing followed, and the list had songs that are not in it.
- `context_resolver.rs`, `get_next_context`: waits 30 s for an answer at most. The request for a
  transfer waits 6 s.
- `spirc.rs`, `transfer_asked`: music that is paused while it is on its way here arrives paused.
- `Spirc::skip_to`, `add_to_queue`, `remove_queued`, `move_queued`, `clear_queue`,
  `stop_after_track`, `set_autoplay` (instead of what the account says) and
  `set_episode_speed` (the position of a faster episode).
- `spirc.rs`, `handle_disconnect` and `handle_stop`: end `stop_after_track`. It stayed set when
  another device took the music, and stopped what played here next after one song.
- `spirc.rs`, `handle_disconnect` and `handle_cluster_update`: when another device takes the
  music, the player here stops also when the message about it to Spotify fails. It played on.
- `SpircView`: 50 next songs with their uid and origin, the options, the devices of the account.
  `Spirc::changes` tells every change of it.

`spirc/tests.rs` runs the real event loop without a network. The crate is not a member of the
workspace, so its tests need `carlink-apps` beside it:

    cargo test -p carlink-apps -p librespot-connect --features carlink-apps/librespot --lib
