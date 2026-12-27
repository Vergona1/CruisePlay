use librespot_connect::ConnectedDevice;
use librespot_metadata::audio::AudioItem;

use super::*;

const LIST: &str = "spotify:playlist:0000000000000000000009";

fn uri(n: u32) -> String {
    format!("spotify:track:{n:0>22}")
}

struct Silent;

impl Sink for Silent {
    fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        Ok(())
    }
}

struct Bench {
    device: ConnectDevice,
    news: tokio::sync::broadcast::Receiver<CoreEvent>,
    request: u64,
}

impl Bench {
    /// A device whose player has nothing to play with and no session at all.
    fn new() -> Self {
        crate::install_test_crypto();
        let events = EventBus::new(64);
        let news = events.subscribe();
        let mut cfg = Config::default();
        cfg.apps.spotify.bitrate_kbps = 256;
        let http = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
        let (players, _) = mpsc::unbounded_channel();
        let device = ConnectDevice::new(Arc::new(cfg), ChildEnv::default(), events, http, players);
        let session = Session::new(SessionConfig::default(), None);
        let player = Player::new(
            PlayerConfig::default(),
            session,
            Box::new(NoOpVolume),
            || Box::new(Silent) as Box<dyn Sink>,
        );
        *lock(&device.player) = Some(player);
        Self {
            device,
            news,
            request: 0,
        }
    }

    /// The player loads this song and plays it.
    fn plays(&mut self, n: u32) {
        self.request += 1;
        let play_request_id = self.request;
        let track_id = SpotifyUri::from_uri(&uri(n)).unwrap();
        for event in [
            PlayerEvent::PlayRequestIdChanged { play_request_id },
            PlayerEvent::TrackChanged {
                audio_item: Box::new(item(n)),
            },
            PlayerEvent::Playing {
                play_request_id,
                track_id,
                position_ms: 0,
            },
        ] {
            self.device.on_player(event);
        }
    }

    fn ends(&mut self, n: u32) {
        self.device.on_player(PlayerEvent::EndOfTrack {
            play_request_id: self.request,
            track_id: SpotifyUri::from_uri(&uri(n)).unwrap(),
        });
    }

    /// The session says this about what plays.
    fn told(&self, view: SpircView) {
        self.device.on_view(&SpircView {
            play_request_id: Some(self.request),
            ..view
        });
    }

    fn now(&self) -> NowPlaying {
        self.device.now().unwrap()
    }

    fn next(&self) -> Vec<(String, MusicOrigin)> {
        let state = self.device.state.borrow();
        let next = state.next.iter().map(|n| (n.uri.clone(), n.origin));
        next.collect()
    }

    fn published(&mut self) -> Vec<NowPlaying> {
        let mut all = Vec::new();
        while let Ok(event) = self.news.try_recv() {
            if let CoreEvent::NowPlaying(Some(now)) = event {
                all.push((*now).clone());
            }
        }
        all
    }
}

fn item(n: u32) -> AudioItem {
    AudioItem {
        track_id: SpotifyUri::from_uri(&uri(n)).unwrap(),
        uri: uri(n),
        files: Default::default(),
        name: format!("Song {n}"),
        covers: Vec::new(),
        language: Vec::new(),
        duration_ms: 200_000,
        is_explicit: false,
        availability: Ok(()),
        alternatives: None,
        unique_fields: UniqueFields::Local {
            artists: None,
            album: None,
            album_artists: None,
            number: None,
            disc_number: None,
            path: Default::default(),
        },
    }
}

fn view(current: u32, from: TrackOrigin, next: &[(u32, TrackOrigin)]) -> SpircView {
    SpircView {
        active: true,
        context_uri: Some(LIST.into()),
        current: Some(uri(current)),
        from,
        last_of_list: Some(uri(1)),
        next: next
            .iter()
            .map(|(n, from)| NextTrack {
                uri: uri(*n),
                uid: format!("u{n}"),
                from: *from,
            })
            .collect(),
        ..SpircView::default()
    }
}

#[tokio::test]
async fn what_the_session_knows_is_told_with_the_song() {
    use TrackOrigin::{List, Queue};
    let mut bench = Bench::new();
    bench.told(view(1, List, &[(7, Queue), (2, List)]));
    bench.plays(1);
    bench.told(view(1, List, &[(7, Queue), (2, List)]));
    let now = bench.now();
    assert_eq!(now.context_uri.as_deref(), Some(LIST));
    assert_eq!((now.origin, now.after_uri), (Some(MusicOrigin::List), None));
    let next = [(uri(7), MusicOrigin::Queue), (uri(2), MusicOrigin::List)];
    assert_eq!(bench.next(), next);
    let rev = bench.device.state.borrow().next_rev;
    bench.published();
    bench.told(view(1, List, &[(7, Queue), (2, List)]));
    assert_eq!(bench.device.state.borrow().next_rev, rev);
    assert!(bench.published().is_empty(), "nothing is told twice");

    // The next song: the session knows it first.
    bench.told(view(7, Queue, &[(2, List)]));
    assert_eq!(
        bench.now().origin,
        Some(MusicOrigin::List),
        "still the old one"
    );
    bench.plays(7);
    let now = bench.published().pop().unwrap();
    assert_eq!(now.origin, Some(MusicOrigin::Queue));
    assert_eq!(now.after_uri, Some(uri(1)));

    // Another device has the music.
    let phone = ConnectedDevice {
        id: "phone".into(),
        name: "A phone".into(),
        kind: "SMARTPHONE".into(),
        active: true,
    };
    bench.told(SpircView {
        active: false,
        devices: vec![phone],
        ..view(7, Queue, &[(2, List)])
    });
    assert!(bench.next().is_empty());
    let devices = bench.device.state.borrow().devices.clone();
    assert!(devices[0].active && !devices[0].here);
    assert_eq!(devices[0].kind, carlink_core::music::DeviceKind::Phone);
}

#[tokio::test]
async fn a_start_and_a_failure_are_counted() {
    let mut bench = Bench::new();
    assert_eq!(bench.device.starts(), Starts::default());
    bench.plays(1);
    bench.plays(1);
    assert_eq!(bench.device.starts().begun, 2, "the same song again");
    // Going on after a pause is no start.
    bench.device.on_player(PlayerEvent::Playing {
        play_request_id: 2,
        track_id: SpotifyUri::from_uri(&uri(1)).unwrap(),
        position_ms: 5_000,
    });
    assert_eq!(bench.device.starts().begun, 2);
    let failed = |loads_failed| SpircView {
        loads_failed,
        ..view(1, TrackOrigin::List, &[])
    };
    bench.told(failed(1));
    bench.told(failed(1));
    assert_eq!(bench.device.starts().failed, 1);
    let play = bench.device.send(LocalCommand::Play(uri(2)));
    assert!(play.is_err(), "there is no session");
    assert_eq!(bench.device.starts().asked, 1);
}

#[tokio::test]
async fn a_lost_connection_keeps_the_queue_the_order_and_the_repeat() {
    use TrackOrigin::{List, Queue, Similar};
    let mut bench = Bench::new();
    bench.plays(1);
    let next = [(7, Queue), (2, List), (3, List), (8, Similar)];
    let was = SpircView {
        repeat_context: true,
        shuffle: true,
        ..view(1, List, &next)
    };
    bench.told(was.clone());
    let coast = bench.device.left_by(was);
    assert_eq!(coast.next.len(), 4);
    assert!(coast.shuffle && coast.repeat == RepeatMode::All);
    let (song, _) = bench.device.current_song().unwrap();
    let load = coast.load(&song, 40_000);
    assert_eq!((load.track, load.queue), (Some(uri(1)), vec![uri(7)]));
    *lock(&bench.device.coast) = Some(coast);

    // What a session tells that does not have the queue yet counts for nothing.
    bench.told(SpircView {
        play_request_id: None,
        ..SpircView::default()
    });
    assert_eq!(bench.next().len(), 4);
    assert_eq!(bench.now().shuffle, Some(true));
    // Nothing is loaded: the music ends here, and says so.
    bench.ends(1);
    assert!(!bench.now().playing);
    assert!(bench.device.stock().dry);
    assert_eq!(bench.next().len(), 4, "nothing is lost");
}

#[tokio::test]
async fn a_connection_that_breaks_again_at_once_still_has_the_queue() {
    use TrackOrigin::{List, Queue};
    let mut bench = Bench::new();
    bench.plays(1);
    let was = SpircView {
        repeat_context: true,
        ..view(1, List, &[(7, Queue), (2, List)])
    };
    bench.told(was.clone());
    *lock(&bench.device.coast) = Some(bench.device.left_by(was));
    bench.device.on_player(PlayerEvent::Paused {
        play_request_id: 1,
        track_id: SpotifyUri::from_uri(&uri(1)).unwrap(),
        position_ms: 40_000,
    });

    // The new session gets everything, and is gone before it plays.
    let (song, at) = bench.device.current_song().unwrap();
    let load = bench.device.hand_back(&song, at);
    assert_eq!((load.position_ms, load.queue), (40_000, vec![uri(7)]));
    assert!(lock(&bench.device.coast).is_none());
    bench.device.session_over(true);

    let coast = lock(&bench.device.coast).clone().expect("the old queue");
    assert_eq!(coast.context.as_deref(), Some(LIST));
    let next: Vec<_> = coast.next.iter().map(|song| song.uri.clone()).collect();
    assert_eq!(next, [uri(7), uri(2)]);
    let (song, at) = bench.device.current_song().unwrap();
    assert_eq!((song.uri, at), (uri(1), 40_000));
}

/// A song plays from the store, and the new session has no queue yet.
fn coasting() -> Bench {
    use TrackOrigin::List;
    let mut bench = Bench::new();
    bench.plays(1);
    let was = view(1, List, &[(2, List), (3, List)]);
    bench.told(was.clone());
    *lock(&bench.device.coast) = Some(bench.device.left_by(was));
    bench
}

/// A session that has nothing, with this many loads that failed.
fn empty(loads_failed: u64) -> SpircView {
    SpircView {
        loads_failed,
        ..SpircView::default()
    }
}

#[tokio::test]
async fn a_list_that_cannot_be_had_gives_the_old_queue_back() {
    for ends_before in [false, true] {
        let mut bench = coasting();
        bench.device.chose_other();
        bench.device.on_view(&empty(0));
        assert_eq!(bench.next().len(), 2, "still what plays");
        if ends_before {
            bench.ends(1);
            assert!(bench.now().playing, "the new list may come at once");
        }
        bench.device.on_view(&empty(1));
        if !ends_before {
            assert!(bench.now().playing);
            bench.ends(1);
        }
        assert!(!bench.now().playing, "nothing is loaded, and that shows");
        assert!(bench.device.stock().dry, "it goes on with the internet");
        assert_eq!(bench.next().len(), 2);
    }

    // The connection is gone before anything came.
    let bench = coasting();
    bench.device.chose_other();
    bench.device.session_over(true);
    let coast = lock(&bench.device.coast).clone().expect("the old queue");
    assert_eq!(coast.next.len(), 2);

    // It came: the old queue is over.
    let mut bench = coasting();
    bench.device.chose_other();
    bench.plays(8);
    bench.told(view(8, TrackOrigin::List, &[(9, TrackOrigin::List)]));
    assert!(lock(&bench.device.coast).is_none() && lock(&bench.device.chosen).is_none());
    assert_eq!(bench.next(), [(uri(9), MusicOrigin::List)]);
}

#[tokio::test]
async fn a_pause_holds_while_another_list_is_waited_for() {
    for ended in [false, true] {
        let mut bench = coasting();
        bench.device.chose_other();
        if ended {
            bench.ends(1);
        }
        // The session is asked as well, to give the list up.
        let done = bench.device.send_coasting(None, &LocalCommand::Pause);
        assert!(done.is_none());
        let coast = lock(&bench.device.coast).clone().expect("the old queue");
        assert_eq!((coast.paused, coast.dry), (true, ended));
        assert!(!bench.device.stock().dry, "this silence was wanted");
        if ended {
            assert!(!bench.now().playing);
        }
        assert!(lock(&bench.device.chosen).is_none());
    }
}

#[tokio::test]
async fn a_pause_after_the_last_loaded_song_holds() {
    let mut bench = coasting();
    bench.ends(1);
    assert!(bench.device.stock().dry);
    bench.device.send(LocalCommand::Pause).unwrap();
    assert!(!bench.device.stock().dry);
    // The driver can still go on with the next song.
    let coast = lock(&bench.device.coast).clone().unwrap();
    assert!(coast.dry);
    assert_eq!(coast.following().unwrap().uri, uri(2));
}

#[tokio::test]
async fn a_list_in_the_order_of_the_screen_keeps_its_page() {
    let mut bench = Bench::new();
    *lock(&bench.device.ordered) = Some(PlayedList {
        uri: LIST.into(),
        title: String::new(),
        songs: vec![uri(3), uri(1), uri(2)],
    });
    bench.plays(1);
    let by_song = SpircView {
        context_uri: Some(SONG_BY_SONG.into()),
        ..view(1, TrackOrigin::List, &[(2, TrackOrigin::List)])
    };
    bench.told(by_song.clone());
    assert_eq!(bench.now().context_uri.as_deref(), Some(LIST));
    let coast = bench.device.left_by(by_song.clone());
    assert_eq!(coast.load_next().unwrap().order.len(), 3);
    // Songs that a phone sent one by one are another matter.
    let strange = SpircView {
        last_of_list: Some(uri(50)),
        ..by_song
    };
    bench.told(strange.clone());
    assert_eq!(bench.now().context_uri, None);
    assert_eq!(bench.device.left_by(strange).context, None);
}

#[tokio::test]
async fn the_music_stops_after_the_song_with_and_without_a_session() {
    let stops = |stops_after_track| SpircView {
        stops_after_track,
        ..view(1, TrackOrigin::List, &[(2, TrackOrigin::List)])
    };
    let mut bench = Bench::new();
    bench.plays(1);
    let after = LocalCommand::StopAfterSong(true);
    bench.device.send(after.clone()).unwrap();
    // The session did not hear of it yet.
    bench.told(stops(false));
    assert!(bench.device.state.borrow().stops_after_song);
    bench.told(stops(true));
    assert!(bench.device.state.borrow().stops_after_song);
    bench.told(stops(false));
    assert!(!bench.device.state.borrow().stops_after_song, "it is over");

    bench.device.send(after.clone()).unwrap();
    *lock(&bench.device.coast) = Some(bench.device.left_by(stops(false)));
    bench.ends(1);
    assert!(!bench.now().playing && !bench.device.state.borrow().stops_after_song);
    let coast = lock(&bench.device.coast).clone().unwrap();
    assert!(!coast.is_missed(), "this silence was wanted");
    assert_eq!(coast.following().unwrap().uri, uri(2));

    // A new start of the player forgets it.
    bench.device.send(after).unwrap();
    bench.device.restart();
    assert!(!bench.device.state.borrow().stops_after_song);
    assert!(lock(&bench.device.stop_after).is_none());
}

#[tokio::test]
async fn the_silence_after_a_song_outlives_the_connection() {
    let mut bench = Bench::new();
    bench.plays(1);
    bench.ends(1);
    // The session loads the next song, but does not play it.
    bench.request += 1;
    let play_request_id = bench.request;
    let track_id = SpotifyUri::from_uri(&uri(2)).unwrap();
    for event in [
        PlayerEvent::PlayRequestIdChanged { play_request_id },
        PlayerEvent::TrackChanged {
            audio_item: Box::new(item(2)),
        },
        PlayerEvent::Paused {
            play_request_id,
            track_id,
            position_ms: 0,
        },
    ] {
        bench.device.on_player(event);
    }
    assert!(!bench.device.ended.load(Ordering::SeqCst));

    // Much later the connection breaks.
    let next = view(2, TrackOrigin::List, &[(3, TrackOrigin::List)]);
    *lock(&bench.device.coast) = Some(bench.device.left_by(next));
    bench.device.session_over(true);
    assert!(!bench.device.stock().dry);
    assert!(!bench.now().playing);
    assert_eq!(bench.now().title, "Song 2");
}

#[tokio::test]
async fn the_sound_that_is_told_is_one_that_spotify_has() {
    let bench = Bench::new();
    let sound = || bench.device.state.borrow().sound.unwrap();
    assert_eq!(sound().quality_kbps, 160);
    bench.device.set_sound(SoundSettings {
        quality_kbps: 320,
        same_loudness: true,
        similar_songs: Some(false),
    });
    assert!(sound().same_loudness && sound().quality_kbps == 320);
    assert_eq!(bitrate(sound()), Bitrate::Bitrate320);
    assert!(bench.device.hand_to("phone").await.is_err());
    // A new session does not know the account at first.
    let similar = || bench.device.state.borrow().account_similar;
    for (says, known) in [
        (None, None),
        (Some(false), Some(false)),
        (None, Some(false)),
        (Some(true), Some(true)),
    ] {
        bench.device.see_account(says);
        assert_eq!(similar(), known);
    }
}
