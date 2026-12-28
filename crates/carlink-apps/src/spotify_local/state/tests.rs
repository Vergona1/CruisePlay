use carlink_core::apps::MediaSource;

use super::*;
use crate::spotify_local::Loaded;
use crate::spotify_local::fake::FakeLocal;

const LIST: &str = "spotify:playlist:0000000000000000000009";
const EPISODE: &str = "spotify:episode:0000000000000000000001";

fn song(uri: &str, origin: MusicOrigin) -> NextSong {
    NextSong {
        uri: uri.into(),
        uid: Some(format!("uid of {uri}")),
        origin,
    }
}

fn place(uri: &str, origin: MusicOrigin) -> Place {
    Place {
        uri: uri.into(),
        context: Some(LIST.into()),
        origin,
        last_of_list: Some("last".into()),
        shuffle: false,
        repeat: RepeatMode::Off,
    }
}

fn item(uri: &str) -> NowPlaying {
    NowPlaying {
        source: MediaSource::Spotify,
        uri: Some(uri.into()),
        duration_ms: Some(200_000),
        ..NowPlaying::default()
    }
}

fn plays(uri: &str) -> Playback {
    let mut state = Playback::default();
    state.loaded(item(uri));
    state.moved(0, true);
    state
}

#[test]
fn the_position_runs_on_only_while_it_plays() {
    let fake = FakeLocal::new(false);
    fake.load("spotify:track:a", false);
    let mut state = fake.state.into_inner().unwrap();
    state.moved(5_000, false);
    state.at = Instant::now().checked_sub(Duration::from_secs(3));
    assert_eq!(state.now().unwrap().position_ms, Some(5_000));
    state.moved(5_000, true);
    state.at = Instant::now().checked_sub(Duration::from_secs(3));
    assert!(state.now().unwrap().position_ms.unwrap() >= 8_000);
    // Never past the end.
    state.sought(199_999);
    state.at = Instant::now().checked_sub(Duration::from_secs(3));
    assert_eq!(state.now().unwrap().position_ms, Some(200_000));
    state.volume(u16::MAX / 2);
    assert_eq!(state.now().unwrap().volume_pct, Some(50));
    state.stopped();
    assert!(state.now().is_none());
    assert!(state.moved(1, true).is_none());
}

#[test]
fn what_the_events_lack_is_added_to_the_same_song_only() {
    let fake = FakeLocal::new(false);
    fake.load("spotify:track:a", true);
    let mut state = fake.state.into_inner().unwrap();
    let mut track = TrackRecord {
        uri: "spotify:track:a".into(),
        artists: vec![crate::spotify_pages::fake::artist("Tom")],
        album: Some(crate::spotify_pages::AlbumRecord {
            uri: "spotify:album:w".into(),
            ..Default::default()
        }),
        ..TrackRecord::default()
    };
    let now = state.learned(&track).unwrap();
    assert_eq!(now.album_uri.as_deref(), Some("spotify:album:w"));
    assert_eq!(now.artist.as_deref(), Some("Tom"));
    assert!(now.artist_uri.is_some());
    assert!(state.learned(&track).is_none(), "no news");
    track.uri = "spotify:track:b".into();
    assert!(state.learned(&track).is_none());
}

/// The song that did not come is the first one of the new connection, and only once.
#[test]
fn a_song_that_does_not_come_is_put_off_and_not_lost() {
    let stock = |uris: &[&str]| Stock {
        ahead: uris
            .iter()
            .map(|uri| Loaded {
                uri: (*uri).into(),
                whole: true,
                ..Loaded::default()
            })
            .collect(),
        ..Stock::default()
    };
    let next = ["l3", "l4", "l5"].map(|uri| song(uri, MusicOrigin::List));
    let mut coast = Coast::new(Some(LIST.into()), next.into());
    coast.last_of_list = Some("l2".into());
    coast.put_off(song("l2", MusicOrigin::List), 40_000);
    assert_eq!(coast.advance(&stock(&["l4"])).unwrap().uri, "l4");
    let load = coast.load_next().unwrap();
    assert_eq!(load.queued.as_deref(), Some("l2"));
    assert_eq!(load.track.as_deref(), Some("l4"), "the list goes on here");
    assert_eq!(load.position_ms, 40_000);
    // It did not come again.
    coast.next.pop_front();
    coast.put_off(song("l2", MusicOrigin::List), 0);
    assert_eq!(coast.following().unwrap().uri, "l5");
    assert_eq!(coast.load_next().unwrap().position_ms, 0);
}

/// A connection got the queue and broke before it played the first song of it.
#[test]
fn a_song_that_was_handed_over_is_put_off_as_what_it_was() {
    for origin in [MusicOrigin::List, MusicOrigin::Queue] {
        let next = vec![song("n", origin), song("l3", MusicOrigin::List)];
        let mut coast = Coast::new(Some(LIST.into()), next);
        coast.last_of_list = Some("l2".into());
        coast.repeat = RepeatMode::One;
        coast.put_off(song("n", MusicOrigin::List), 5_000);
        assert_eq!(coast.next.len(), 2, "it is there once");
        assert_eq!(coast.repeat, RepeatMode::All);
        let load = coast.load_next().unwrap();
        let (track, queued) = match origin {
            MusicOrigin::Queue => ("l2", Some("n")),
            // The list goes on after it.
            _ => ("n", None),
        };
        assert_eq!(load.track.as_deref(), Some(track));
        assert_eq!(load.queued.as_deref(), queued);
        assert_eq!((load.position_ms, load.repeat), (5_000, RepeatMode::One));
        // Who goes on by hand does not want it again and again.
        coast.skip();
        assert_eq!(coast.load_next().unwrap().repeat, RepeatMode::All);
    }
}

#[test]
fn the_way_back_is_the_way_that_was_gone() {
    let there = |_: &str| true;
    let mut trail = Trail::default();
    assert_eq!(trail.back(there), None);
    for uri in ["a", "b", "b", "c", "d"] {
        trail.plays(uri);
    }
    assert_eq!(trail.back(there).as_deref(), Some("c"));
    // The player says the same a moment later.
    trail.plays("c");
    // A step back that was made on the phone.
    trail.plays("b");
    assert_eq!((trail.now(), trail.before.len()), (Some("b"), 1));
    // Forward to a song that was played before is no step back.
    trail.forward("a");
    assert_eq!(trail.before, ["a", "b"]);
    // One that is not loaded any more is passed over.
    assert_eq!(trail.back(|uri| uri == "a").as_deref(), Some("a"));
    assert_eq!(trail.back(there), None);
    for n in 0..20 {
        trail.plays(&n.to_string());
    }
    assert_eq!(trail.before.len(), WAY_BACK);
}

#[test]
fn without_a_connection_the_loaded_songs_play_in_their_order() {
    let loaded = |uri: &str, whole| Loaded {
        uri: uri.into(),
        whole,
        ..Loaded::default()
    };
    let stock = Stock {
        playing: Some(loaded("a", true)),
        ahead: vec![loaded("b", true), loaded("c", true), loaded("d", false)],
        ..Stock::default()
    };
    assert!(stock.has("a") && !stock.has("d") && stock.goes_on());
    let list = |uris: &[&str]| {
        let songs = uris.iter().map(|uri| song(uri, MusicOrigin::List));
        Coast::new(Some(LIST.into()), songs.collect())
    };
    let next = |coast: &mut Coast| coast.advance(&stock).map(|song| song.uri);
    let following = |coast: &Coast| coast.following().map(|song| song.uri.clone());
    let mut coast = list(&["b", "c", "d", "e"]);
    assert_eq!(next(&mut coast).as_deref(), Some("b"));
    assert_eq!(next(&mut coast).as_deref(), Some("c"));
    // Half a song is no song. It is the first one when the connection is back.
    assert_eq!(next(&mut coast), None);
    assert!(coast.dry);
    assert_eq!(following(&coast).as_deref(), Some("d"));
    assert_eq!(coast.last_of_list.as_deref(), Some("c"));
    // A pause is no music that is missed, until the driver goes on.
    assert!(coast.is_missed());
    coast.pause(true);
    assert!(coast.dry && !coast.is_missed());
    assert_eq!(next(&mut coast), None);
    assert!(coast.is_missed());
    // A song that cannot be had at all is left out.
    let mut coast = list(&["x", "c", "d"]);
    assert_eq!(next(&mut coast).as_deref(), Some("c"));
    assert_eq!(following(&coast).as_deref(), Some("d"));

    // A tap on one of the next songs.
    let mut coast = list(&["b", "c", "d"]);
    assert!(!coast.go_to("nowhere", None) && !coast.go_to("c", Some("another")));
    assert!(coast.go_to("c", Some("uid of c")));
    assert_eq!(next(&mut coast).as_deref(), Some("c"));
}

#[test]
fn a_new_connection_gets_the_queue_and_the_similar_songs_back() {
    use MusicOrigin::{List, Queue, Similar};
    let next = vec![
        song("q1", Queue),
        song("q2", Queue),
        song("l2", List),
        song("s1", Similar),
        song("s2", Similar),
    ];
    let mut coast = Coast {
        last_of_list: Some("l1".into()),
        repeat: RepeatMode::All,
        ..Coast::new(Some(LIST.into()), next)
    };
    // In the middle of a song of the list.
    let load = coast.load(&song("l1", List), 7_000);
    assert_eq!(load.track.as_deref(), Some("l1"));
    assert_eq!((load.queue.len(), load.position_ms), (2, 7_000));
    assert_eq!((&*load.context, load.repeat), (LIST, RepeatMode::All));
    assert!(load.similar.is_empty());

    let all = |uris: &[&str]| {
        let ahead = uris.iter().map(|uri| Loaded {
            uri: (*uri).into(),
            whole: true,
            ..Loaded::default()
        });
        Stock {
            ahead: ahead.collect(),
            ..Stock::default()
        }
    };
    // In the queue: the list goes on where it was.
    let queued = coast.advance(&all(&["q1"])).unwrap();
    let load = coast.load(&queued, 0);
    assert_eq!(load.queued.as_deref(), Some("q1"));
    assert_eq!(load.track.as_deref(), Some("l1"));
    assert_eq!(load.queue, ["q2"]);
    let stands = coast.place(&queued);
    assert_eq!(
        (stands.origin, stands.last_of_list.as_deref()),
        (Queue, Some("l1"))
    );

    // The other song of the queue is not there. It is not lost.
    let of_list = coast.advance(&all(&["l2"])).unwrap();
    let load = coast.load(&of_list, 0);
    assert_eq!(
        (load.track.as_deref(), load.queue),
        (Some("l2"), vec!["q2".into()])
    );

    let similar = coast.advance(&all(&["s1"])).unwrap();
    let load = coast.load(&similar, 0);
    assert_eq!(load.similar, ["s1", "s2"]);
    assert_eq!((load.track, load.queue.len()), (None, 1));

    // Without a list only the song can be asked for.
    let alone = Coast::default().load(&song("a", List), 5);
    assert_eq!((&*alone.context, alone.track), ("a", None));
}

#[test]
fn a_search_or_a_podcast_does_not_change_how_lists_play() {
    let list = |state: &Playback| state.load(LocalCommand::Play(LIST.into())).unwrap();
    let mut state = plays("a");
    assert!(!list(&state).shuffle);
    assert!(
        state.choose_shuffle(true).is_none(),
        "the player has to be told"
    );
    state.choose_repeat(RepeatMode::All);
    state.placed(Place {
        shuffle: true,
        repeat: RepeatMode::All,
        ..place("a", MusicOrigin::List)
    });

    let words = "spotify:search:words";
    let search = state.load(LocalCommand::Play(words.into())).unwrap();
    assert!(!search.shuffle && search.repeat == RepeatMode::Off);
    // The player tells what plays, and that is not what the driver chose for lists.
    let of = |uri: &str, context: Option<&str>| Place {
        context: context.map(String::from),
        ..place(uri, MusicOrigin::List)
    };
    state.loaded(item("b"));
    state.placed(of("b", None));
    let now = state.now().unwrap();
    assert_eq!(
        (now.shuffle, now.repeat),
        (Some(false), Some(RepeatMode::Off))
    );
    state.loaded(item(EPISODE));
    state.placed(of(EPISODE, Some("spotify:show:0000000000000000000001")));
    state.stopped();
    assert!(list(&state).shuffle);
    assert_eq!(list(&state).repeat, RepeatMode::All);

    // The phone turns it off while a list plays: that counts.
    state.loaded(item("a"));
    state.placed(place("a", MusicOrigin::List));
    assert!(!list(&state).shuffle);
}

#[test]
fn beside_similar_songs_a_tap_counts_for_the_next_list() {
    let mut state = plays("s");
    state.placed(place("s", MusicOrigin::Similar)).unwrap();
    let now = state.choose_shuffle(true).unwrap();
    assert_eq!(now.shuffle, Some(true));
    assert_eq!(now.origin, Some(MusicOrigin::Similar));
    let now = state.choose_repeat(RepeatMode::One).unwrap();
    assert_eq!(now.repeat, Some(RepeatMode::One));
    let load = state.load(LocalCommand::Play(LIST.into())).unwrap();
    // One song of another list cannot be meant.
    assert!(load.shuffle && load.repeat == RepeatMode::All);
}

#[test]
fn one_list_can_start_in_another_way() {
    let mut state = Playback::default();
    state.choose_shuffle(true);
    let with = |context: &str, shuffle| LocalCommand::PlayWith {
        context: context.into(),
        uri: None,
        shuffle,
        order: vec!["b".into(), "a".into()],
    };
    let load = state.load(with(LIST, Some(false))).unwrap();
    assert!(!load.shuffle);
    assert_eq!(load.order, ["b", "a"]);
    assert!(state.load(with(LIST, None)).unwrap().shuffle);
    let show = "spotify:show:0000000000000000000001";
    assert!(!state.load(with(show, Some(true))).unwrap().shuffle);
    assert!(state.load(LocalCommand::Next).is_none());
}

#[test]
fn music_goes_on_where_it_was_with_the_choices_of_the_driver() {
    let state = Playback::default();
    let music = PickUp {
        uri: Some("a".into()),
        context_uri: Some(LIST.into()),
        position_ms: 9_000,
        after: None,
        shuffle: Some(true),
        repeat: Some(RepeatMode::One),
    };
    let load = |music: PickUp| state.load(LocalCommand::PickUp(music));
    let all = load(music.clone()).unwrap();
    assert_eq!((all.track.as_deref(), all.queued), (Some("a"), None));
    assert!(all.shuffle && all.repeat == RepeatMode::One && all.position_ms == 9_000);
    // A song of the queue: the list goes on after its own last song.
    let queued = load(PickUp {
        after: Some("l4".into()),
        ..music.clone()
    });
    let queued = queued.unwrap();
    assert_eq!(queued.queued.as_deref(), Some("a"));
    assert_eq!(queued.track.as_deref(), Some("l4"));
    let alone = load(PickUp {
        context_uri: None,
        ..music.clone()
    });
    let alone = alone.unwrap();
    assert_eq!((&*alone.context, alone.shuffle), ("a", false));
    assert!(load(PickUp { uri: None, ..music }).is_none());
}

#[test]
fn the_screen_is_told_where_the_song_comes_from() {
    let mut state = plays("a");
    // Known before the song itself is there: the one that plays does not change for it.
    assert!(state.placed(place("q", MusicOrigin::Queue)).is_none());
    assert_eq!(state.now().unwrap().origin, None);
    state.loaded(item("q"));
    let now = state.now().unwrap();
    assert_eq!(now.origin, Some(MusicOrigin::Queue));
    assert_eq!(now.after_uri.as_deref(), Some("last"));
    assert_eq!(
        (now.context_uri.as_deref(), now.context_title),
        (Some(LIST), None)
    );
    let list = |title: &str| {
        Some(PlayedList {
            uri: LIST.into(),
            title: title.into(),
            songs: Vec::new(),
        })
    };
    let now = state.playing_list(list("Road")).unwrap();
    assert_eq!(now.context_title.as_deref(), Some("Road"));
    assert!(state.playing_list(list("Road")).is_none(), "no news");
    // Another list that is about to start does not rename it.
    let other = PlayedList {
        uri: "spotify:collection".into(),
        title: "Liked Songs".into(),
        songs: Vec::new(),
    };
    assert!(state.playing_list(Some(other)).is_none());
    assert_eq!(state.now().unwrap().context_title.as_deref(), Some("Road"));
    let music = to_pick_up(state.now().unwrap());
    assert_eq!(
        (music.uri.as_deref(), music.after.as_deref()),
        (Some("q"), Some("last"))
    );

    state.loaded(item("last"));
    state.placed(place("last", MusicOrigin::List)).unwrap();
    assert_eq!(state.now().unwrap().after_uri, None);
}

#[test]
fn steps_add_up_and_stay_in_the_song() {
    let mut state = plays("a");
    state.sought(60_000);
    assert_eq!(state.step(15_000), Some(75_000));
    // The player did not answer yet.
    assert_eq!(state.step(15_000), Some(90_000));
    state.sought(75_000);
    assert_eq!(state.step(-15_000), Some(75_000));
    state.aim = None;
    state.moved(8_000, false);
    assert_eq!(state.step(-15_000), Some(0));
    state.aim = None;
    state.moved(195_000, false);
    assert_eq!(state.step(15_000), Some(199_500));
    assert_eq!(state.within(1_000_000), Some(199_500));
    assert_eq!(Playback::default().step(15_000), None);
}

#[test]
fn only_an_episode_has_a_speed() {
    let mut state = plays("a");
    assert!(state.set_speed(150).is_none());
    assert_eq!(state.now().unwrap().speed_pct, None);
    state.loaded(item(EPISODE));
    state.moved(10_000, true);
    let ago = Instant::now().checked_sub(Duration::from_secs(10));
    state.at = ago;
    let now = state.now().unwrap();
    assert_eq!(now.speed_pct, Some(150));
    assert!((25_000..25_500).contains(&now.position_ms.unwrap()));
    // What was heard before the change stays heard.
    let now = state.set_speed(100).unwrap();
    assert!((25_000..25_500).contains(&now.position_ms.unwrap()));
}

#[test]
fn the_page_of_a_list_is_found_by_the_name_of_the_connection() {
    let liked = "spotify:user:somebody:collection";
    assert_eq!(page_of(liked).as_deref(), Some(MusicPage::LIKED));
    let old = "spotify:user:somebody:playlist:0000000000000000000009";
    assert_eq!(page_of(old).as_deref(), Some(LIST));
    assert_eq!(page_of(LIST).as_deref(), Some(LIST));
    for none in [
        "spotify:search:words",
        "spotify:web-api",
        "",
        "spotify:track:x",
    ] {
        assert_eq!(page_of(none), None, "{none}");
    }
}
