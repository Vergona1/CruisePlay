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
        Self::with(Config::default())
    }

    /// The same, with a directory for the sign-in.
    fn at(dir: &std::path::Path) -> Self {
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.into();
        Self::with(cfg)
    }

    fn with(mut cfg: Config) -> Self {
        crate::install_test_crypto();
        let events = EventBus::new(64);
        let news = events.subscribe();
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

    fn toasts(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(event) = self.news.try_recv() {
            if let CoreEvent::Toast { text, .. } = event {
                all.push(text);
            }
        }
        all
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

/// A FLAC file of silence with a title, as small as one can be.
fn silence(title: &str, seconds: u32) -> Vec<u8> {
    const BLOCK: u32 = 4096;
    let crc = |bytes: &[u8], width: u32, poly: u32| {
        let mut crc = 0;
        for byte in bytes {
            crc ^= u32::from(*byte) << (width - 8);
            for _ in 0..8 {
                let carry = crc >> (width - 1) & 1;
                crc = ((crc << 1) ^ (carry * poly)) & ((1 << width) - 1);
            }
        }
        crc
    };
    let blocks = seconds * 44_100 / BLOCK + 1;
    let mut flac = b"fLaC\0\0\0\x22".to_vec();
    flac.extend([0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0]);
    let about = 44_100_u64 << 44 | 1 << 41 | 15 << 36 | u64::from(blocks * BLOCK);
    flac.extend(about.to_be_bytes());
    flac.extend([0; 16]);
    let tag = format!("TITLE={title}");
    flac.extend([0x84, 0, 0, (tag.len() + 12) as u8, 0, 0, 0, 0, 1, 0, 0, 0]);
    flac.extend((tag.len() as u32).to_le_bytes());
    flac.extend(tag.as_bytes());
    for number in 0..blocks {
        let mut frame = vec![0xff, 0xf8, 0xc9, 0x18];
        match number {
            0..0x80 => frame.push(number as u8),
            _ => frame.extend([0xc0 | (number >> 6) as u8, 0x80 | (number & 0x3f) as u8]),
        }
        frame.push(crc(&frame, 8, 0x07) as u8);
        // Two channels that are always zero.
        frame.extend([0; 6]);
        let end = crc(&frame, 16, 0x8005) as u16;
        frame.extend(end.to_be_bytes());
        flac.extend(frame);
    }
    flac
}

/// Takes its time for the sound, 10 times faster than it would be heard.
struct Paced;

impl Sink for Paced {
    fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        std::thread::sleep(Duration::from_millis(9));
        Ok(())
    }
}

const SECONDS: u32 = 15;

fn local(n: u32) -> String {
    format!("spotify:local:::s{n}:{SECONDS}")
}

/// A device with a real player, and a network that takes everything and never answers.
struct Outage {
    device: ConnectDevice,
    events: PlayerEventChannel,
    _songs: tempfile::TempDir,
    ticks: u32,
    /// The titles that played.
    played: Vec<String>,
}

impl Outage {
    /// Song 1 plays, these are loaded after it, and `next` is the queue that was left.
    async fn new(loaded: &[u32], next: &[String]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for n in 1..=5 {
            let file = dir.path().join(format!("{n}.flac"));
            std::fs::write(file, silence(&format!("s{n}"), SECONDS)).unwrap();
        }
        let deaf = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("http://{}", deaf.local_addr().unwrap());
        std::thread::spawn(move || deaf.incoming().collect::<Vec<_>>());
        let session = SessionConfig {
            proxy: Some(proxy.parse().unwrap()),
            ..SessionConfig::default()
        };
        let config = PlayerConfig {
            local_file_directories: vec![dir.path().into()],
            ..PlayerConfig::default()
        };
        let session = Session::new(session, None);
        let player = Player::new(config, session, Box::new(NoOpVolume), || {
            Box::new(Paced) as Box<dyn Sink>
        });
        let bench = Bench::new();
        let events = player.get_player_event_channel();
        let ahead = loaded.iter().map(|n| SpotifyUri::from_uri(&local(*n)));
        player.load(SpotifyUri::from_uri(&local(1)).unwrap(), true, 0);
        player.preload_ahead(ahead.map(Result::unwrap).collect());
        *lock(&bench.device.player) = Some(player);
        let next = next.iter().map(|uri| NextSong {
            uri: uri.clone(),
            uid: None,
            origin: MusicOrigin::List,
        });
        *lock(&bench.device.coast) = Some(Coast::new(Some(LIST.into()), next.collect()));
        let mut outage = Self {
            device: bench.device,
            events,
            _songs: dir,
            ticks: 0,
            played: Vec::new(),
        };
        outage.run(400).await;
        assert_eq!(outage.played, ["s1"]);
        assert_eq!(outage.device.stock().ahead.len(), loaded.len());
        outage
    }

    /// What `follow_player` does.
    async fn run(&mut self, ms: u32) {
        for _ in 0..ms / 50 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            while let Ok(event) = self.events.try_recv() {
                let begins = matches!(event, PlayerEvent::Playing { .. });
                self.device.on_player(event);
                if begins {
                    self.played.push(self.device.now().unwrap().title);
                }
            }
            self.ticks += 1;
            if self.ticks.is_multiple_of(20) {
                self.device.listen();
            }
            if self.ticks.is_multiple_of(100) {
                self.device.look_after();
            }
        }
    }

    fn load(&self, uri: &str) {
        let player = lock(&self.device.player).clone().unwrap();
        player.load(SpotifyUri::from_uri(uri).unwrap(), true, 0);
    }
}

/// Before, the music stood still until the driver did something about it.
#[tokio::test]
async fn a_loaded_song_plays_when_the_next_one_does_not_come() {
    let mut outage = Outage::new(&[2, 3], &[uri(9), local(2), local(3)]).await;
    // The song is over before anybody knows that the connection is.
    outage.device.ended.store(true, Ordering::SeqCst);
    outage.load(&uri(9));
    outage.run(2_000).await;
    assert!(!outage.device.gives_up(true), "it may still come");
    assert_eq!(outage.played, ["s1"]);
    outage.run(4_000).await;
    assert_eq!(outage.played[..2], ["s1", "s2"]);
    let coast = lock(&outage.device.coast).clone().unwrap();
    assert_eq!(coast.following().unwrap().uri, uri(9), "it is not lost");
    outage.run(2_500).await;
    assert_eq!(outage.played, ["s1", "s2", "s3"]);
    // Nothing more is loaded: the phone may take over, and nothing begins by itself.
    outage.run(2_500).await;
    assert!(outage.device.stock().dry && !outage.device.now().unwrap().playing);
    assert!(outage.device.awaited().is_none());
    // The end of it does not wait for what is still asked for.
    let begin = Instant::now();
    drop(lock(&outage.device.player).take());
    assert!(begin.elapsed() < Duration::from_secs(3));
}

/// The connection still says that it is there.
#[tokio::test]
async fn a_connection_that_brings_no_song_is_given_up_only_for_a_loaded_one() {
    for loaded in [&[2][..], &[]] {
        let outage = &mut Outage::new(loaded, &[local(2)]).await;
        *lock(&outage.device.coast) = None;
        outage.load(&uri(9));
        outage.run(5_500).await;
        assert!(
            outage.device.now().unwrap().playing,
            "it was chosen, so it gets longer"
        );
        assert!(!outage.device.gives_up(true));
        outage.run(6_000).await;
        assert_eq!(outage.device.gives_up(true), !loaded.is_empty());
        assert!(!outage.device.now().unwrap().playing, "nothing sounds");
        assert!(!*outage.device.playing().borrow());
        let silent = outage.device.stock().silent.unwrap();
        assert!(silent >= Duration::from_secs(10));
    }
}

#[tokio::test]
async fn back_and_forward_work_with_what_is_loaded() {
    let mut outage = Outage::new(&[2, 3], &[local(2), local(3), uri(9)]).await;
    let send = |outage: &Outage, command| outage.device.send(command);
    send(&outage, LocalCommand::Next).unwrap();
    outage.run(200).await;
    assert_eq!(outage.played, ["s1", "s2"]);
    send(&outage, LocalCommand::Previous).unwrap();
    outage.run(200).await;
    assert_eq!(outage.played, ["s1", "s2", "s1"]);
    let next = |outage: &Outage| {
        let state = outage.device.state.borrow();
        state.next.iter().map(|n| n.uri.clone()).collect::<Vec<_>>()
    };
    assert_eq!(next(&outage), [local(2), local(3), uri(9)]);
    // Further on in a song it goes back to its start.
    outage.run(400).await;
    let mut now = outage.device.now().unwrap();
    now.position_ms = Some(5_000);
    lock(&outage.device.playback).moved(5_000, true);
    send(&outage, LocalCommand::Previous).unwrap();
    outage.run(100).await;
    assert_eq!(outage.device.now().unwrap().title, "s1");
    for _ in 0..2 {
        send(&outage, LocalCommand::Next).unwrap();
        outage.run(200).await;
    }
    assert_eq!(outage.played, ["s1", "s2", "s1", "s2", "s3"]);
    assert!(
        send(&outage, LocalCommand::Next).is_err(),
        "nothing is left"
    );
    assert!(outage.device.now().unwrap().playing);
}

/// Before, the songs that were loaded were thrown away for the one that was prepared.
#[tokio::test]
async fn a_song_that_is_prepared_costs_nothing_that_is_loaded() {
    let mut outage = Outage::new(&[2, 3], &[]).await;
    lock(&outage.device.playback).moved(9_000, true);
    outage.device.load_ahead(vec![local(2), local(3), local(4)]);
    outage.run(1_000).await;
    assert_eq!(outage.device.stock().ahead.len(), 3);
    // The phone goes to its next song before the first one was moved.
    for (song, ahead) in [(5, &[5, 2, 3, 4][..]), (3, &[3, 2, 4])] {
        outage.device.prepare(&local(song));
        outage.run(1_000).await;
        let there = outage.device.stock().ahead;
        let there: Vec<_> = there.into_iter().map(|song| song.uri).collect();
        assert_eq!(there, ahead.iter().map(|n| local(*n)).collect::<Vec<_>>());
    }
}

/// Before, the second step back went forward again.
#[tokio::test]
async fn the_way_back_leads_through_all_songs_that_are_loaded() {
    let next = [2, 3, 4].map(local);
    let mut outage = Outage::new(&[2, 3, 4], &next).await;
    let steps = [
        (LocalCommand::Next, 3),
        (LocalCommand::Previous, 3),
        (LocalCommand::Next, 2),
        (LocalCommand::Previous, 1),
    ];
    for (command, times) in steps {
        for _ in 0..times {
            outage.device.send(command.clone()).unwrap();
            outage.run(150).await;
        }
    }
    let there = ["s1", "s2", "s3", "s4", "s3", "s2", "s1", "s2", "s3", "s2"];
    assert_eq!(outage.played, there);
    let next: Vec<_> = outage.device.state.borrow().next.clone();
    let next: Vec<_> = next.into_iter().map(|song| song.uri).collect();
    assert_eq!(next, [3, 4].map(local), "each of them once");
    // Two taps, faster than the player.
    outage.device.send(LocalCommand::Next).unwrap();
    outage.run(150).await;
    outage.device.send(LocalCommand::Previous).unwrap();
    outage.device.send(LocalCommand::Previous).unwrap();
    outage.run(150).await;
    assert_eq!(outage.device.now().unwrap().title, "s1");
    let coast = lock(&outage.device.coast).clone().unwrap();
    let next: Vec<_> = coast.next.into_iter().map(|song| song.uri).collect();
    assert_eq!(next, [2, 3, 4].map(local));
}

/// A list that repeats comes round to a song that was just played.
#[tokio::test]
async fn a_song_that_comes_again_is_no_step_back() {
    let mut outage = Outage::new(&[2], &[2, 1].map(local)).await;
    for command in [
        LocalCommand::Next,
        LocalCommand::Next,
        LocalCommand::Previous,
    ] {
        outage.device.send(command).unwrap();
        outage.run(150).await;
    }
    assert_eq!(outage.played, ["s1", "s2", "s1", "s2"]);
}

/// A pause of the driver, or for a call, while the next song does not come.
#[tokio::test]
async fn a_pause_before_a_late_song_outlives_the_connection() {
    let mut outage = Outage::new(&[2, 3], &[2, 3].map(local)).await;
    let coast = lock(&outage.device.coast).take();
    outage.device.ended.store(true, Ordering::SeqCst);
    outage.load(&uri(9));
    outage.run(500).await;
    outage.device.pause_player();
    outage.run(200).await;
    *lock(&outage.device.coast) = coast;
    outage.device.session_over(true);
    outage.run(6_000).await;
    assert_eq!(outage.played, ["s1"]);
    assert!(!*outage.device.playing().borrow() && !outage.device.now().unwrap().playing);
    assert!(!outage.device.stock().dry, "this silence was wanted");
    let coast = lock(&outage.device.coast).clone().unwrap();
    assert_eq!(coast.following().unwrap().uri, uri(9));
    outage.device.send(LocalCommand::Resume).unwrap();
    outage.run(200).await;
    assert_eq!(outage.played, ["s1", "s2"]);
}

/// The phone may have taken over when it comes.
#[tokio::test]
async fn a_late_song_does_not_begin_by_itself_when_nothing_is_loaded() {
    let mut outage = Outage::new(&[], &[uri(10)]).await;
    outage.device.ended.store(true, Ordering::SeqCst);
    outage.load(&uri(9));
    outage.run(5_500).await;
    assert!(outage.device.stock().dry);
    let player = lock(&outage.device.player).clone().unwrap();
    assert!(!player.loaded().awaited.unwrap().play);
}

/// Before, the next session played the song twice.
#[tokio::test]
async fn a_session_that_is_lost_before_its_first_song_leaves_that_song_once() {
    let mut outage = Outage::new(&[], &[uri(9), uri(10)]).await;
    let mut coast = lock(&outage.device.coast).take().unwrap();
    coast.last_of_list = Some(uri(8));
    *lock(&outage.device.adopting) = Some((Instant::now(), coast));
    outage.device.ended.store(true, Ordering::SeqCst);
    outage.load(&uri(9));
    outage.run(200).await;
    outage.device.session_over(true);
    let coast = lock(&outage.device.coast).clone().unwrap();
    let next: Vec<_> = coast.next.iter().map(|song| song.uri.clone()).collect();
    assert_eq!(next, [9, 10].map(uri));
    let load = coast.load_next().unwrap();
    assert_eq!((load.track, load.queued), (Some(uri(9)), None));
}

/// Before, the song that played in its place was repeated for ever.
#[tokio::test]
async fn only_the_late_song_repeats() {
    let next = [uri(9), local(2), local(3)];
    let mut outage = Outage::new(&[2, 3], &next).await;
    lock(&outage.device.coast).as_mut().unwrap().repeat = RepeatMode::One;
    outage.device.ended.store(true, Ordering::SeqCst);
    outage.load(&uri(9));
    outage.run(11_000).await;
    assert_eq!(outage.played, ["s1", "s2", "s3"]);
    let coast = lock(&outage.device.coast).clone().unwrap();
    let load = coast.load_next().unwrap();
    assert_eq!((load.track, load.queued), (Some(local(3)), Some(uri(9))));
    assert_eq!(load.repeat, RepeatMode::One);
}

/// The daemon prepares a song while the thread of the device names the next ones. Before,
/// each could wait for the other for good.
#[test]
fn preparing_and_loading_ahead_do_not_block_each_other() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _here = runtime.enter();
    let mut bench = Bench::new();
    bench.plays(1);
    let _ = lock(&bench.device.playback).moved(9_000, true);
    let device = Arc::new(bench.device);
    let (done, is_done) = std::sync::mpsc::channel();
    for prepares in [true, false] {
        let (device, done) = (Arc::clone(&device), done.clone());
        std::thread::spawn(move || {
            for n in 0..20_000 {
                if prepares {
                    device.prepare(&uri(n % 7));
                } else {
                    device.load_ahead(vec![uri(n % 5)]);
                }
            }
            let _ = done.send(());
        });
    }
    for _ in 0..2 {
        let done = is_done.recv_timeout(Duration::from_secs(60));
        done.expect("both come to their end");
    }
}

// ---- An account without Premium ----

fn made_up(name: &str) -> Credentials {
    Credentials {
        username: Some(name.into()),
        auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
        auth_data: b"made up".to_vec(),
    }
}

/// Follows a session that Spotify tells this account type: at the sign-in, or `after` that
/// long as Premium.
async fn told_later(account: &str, after: Duration) -> (SessionEnd, Unproven, Duration) {
    let dir = tempfile::tempdir().unwrap();
    let bench = Bench::at(dir.path());
    let session = Session::new(SessionConfig::default(), None);
    session.set_username("made-up");
    if !after.is_zero() {
        session.set_user_attribute("type", "premium");
    }
    let changes = watch::Sender::new(SpircView::default());
    let mut sign_in = Unproven::default();
    let mut shutdown = Shutdown::never();
    let began = tokio::time::Instant::now();
    let tells = async {
        tokio::time::sleep(after).await;
        session.set_user_attribute("type", account);
        std::future::pending::<()>().await;
    };
    let follow = bench.device.follow(
        &session,
        tells,
        changes.subscribe(),
        &mut sign_in,
        &mut shutdown,
    );
    let end = while_premium(&session, follow).await;
    let kept = plan::credentials_file(&bench.device.dir());
    assert_eq!(kept.is_file(), sign_in.proven, "the sign-in stays");
    (end, sign_in, began.elapsed())
}

#[tokio::test(start_paused = true)]
async fn a_session_ends_when_the_account_has_no_premium() {
    let (end, sign_in, _) = told_later("free", Duration::ZERO).await;
    assert!(matches!(end, SessionEnd::NoPremium));
    assert!(!sign_in.proven, "nothing was stored");

    let hour = Duration::from_secs(3_600);
    let (end, sign_in, took) = told_later("free", hour).await;
    assert!(matches!(end, SessionEnd::NoPremium));
    assert!(sign_in.proven, "it was Premium for an hour");
    assert!(took >= hour && took < hour + Duration::from_secs(1));
}

#[tokio::test]
async fn a_refusal_counts_also_when_the_work_only_sees_the_end() {
    crate::install_test_crypto();
    let session = Session::new(SessionConfig::default(), None);
    let work = async {
        session.set_user_attribute("type", "free");
        SessionEnd::Lost
    };
    let end = while_premium(&session, work).await;
    assert!(matches!(end, SessionEnd::NoPremium));
    let session = Session::new(SessionConfig::default(), None);
    let end = while_premium(&session, async { SessionEnd::Lost }).await;
    assert!(matches!(end, SessionEnd::Lost));
}

/// A device whose sessions end as the test says. Counts them.
struct Loop {
    device: Arc<ConnectDevice>,
    bench: Bench,
    tries: Arc<Mutex<Vec<String>>>,
    stop: carlink_core::shutdown::ShutdownHandle,
    task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

/// Whether an account at this try has no Premium. Otherwise its session goes on.
type Refuses = fn(&str, usize) -> bool;

impl Loop {
    fn new(stored: Option<&str>, refuses: Refuses) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("spotify");
        std::fs::create_dir_all(&home).unwrap();
        if let Some(name) = stored {
            let bytes = serde_json::to_vec(&made_up(name)).unwrap();
            std::fs::write(plan::credentials_file(&home), bytes).unwrap();
        }
        let mut bench = Bench::at(dir.path());
        let spare = Bench::new().device;
        let device = Arc::new(std::mem::replace(&mut bench.device, spare));
        let tries = Arc::new(Mutex::new(Vec::new()));
        let (stop, shutdown) = carlink_core::shutdown::ShutdownHandle::new();
        let (runner, seen) = (Arc::clone(&device), Arc::clone(&tries));
        let task = tokio::task::spawn_local(async move {
            let session = async |who: Credentials, _: &mut Unproven, stop: &mut Shutdown| {
                let who = who.username.unwrap_or_default();
                lock(&seen).push(who.clone());
                let number = lock(&seen).len();
                // A moment on the network.
                tokio::time::sleep(Duration::from_millis(500)).await;
                if refuses(&who, number) {
                    return SessionEnd::NoPremium;
                }
                runner.premium(Premium::Fine);
                runner.tell_online(true);
                stop.wait().await;
                SessionEnd::Shutdown
            };
            runner.run_with(session, shutdown).await;
        });
        Self {
            device,
            bench,
            tries,
            stop,
            task,
            _dir: dir,
        }
    }

    fn tries(&self) -> Vec<String> {
        lock(&self.tries).clone()
    }

    async fn an_hour_later(&self) {
        tokio::time::sleep(Duration::from_secs(3_600)).await;
        assert!(!self.task.is_finished(), "the player goes on");
    }

    fn stored(&self) -> bool {
        plan::credentials_file(&self.device.dir()).is_file()
    }

    async fn ends(self) {
        self.stop.trigger();
        let end = tokio::time::timeout(Duration::from_secs(5), self.task).await;
        end.expect("it stops at once").unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_stored_sign_in_without_premium_is_tried_once_and_kept() {
    let work = async {
        let mut l = Loop::new(Some("made-up"), |_, _| true);
        l.an_hour_later().await;
        assert_eq!(l.tries().len(), 1, "no row of tries");
        assert!(l.stored(), "the subscription may come back");
        assert!(l.device.no_premium().is_some());
        assert!(!l.device.online() && l.device.now().is_none());
        assert_eq!(l.bench.toasts(), [plan::NO_PREMIUM]);

        // The internet comes back: that is no reason.
        l.device.events.publish(CoreEvent::InternetBack);
        l.an_hour_later().await;
        assert_eq!(l.tries().len(), 1);

        // Somebody taps play, and once more at once.
        for _ in 0..3 {
            let answer = l.device.look_again().await.unwrap_err();
            assert_eq!(answer.message(), plan::NO_PREMIUM);
        }
        l.an_hour_later().await;
        assert_eq!(l.tries().len(), 2, "one for all taps");
        assert!(l.stored() && l.device.no_premium().is_some());
        assert!(l.bench.toasts().is_empty(), "the tap had its answer");
        l.ends().await;
    };
    tokio::task::LocalSet::new().run_until(work).await;
}

#[tokio::test(start_paused = true)]
async fn music_plays_again_when_premium_is_back() {
    let work = async {
        let l = Loop::new(Some("made-up"), |_, number| number == 1);
        l.an_hour_later().await;
        assert!(l.device.no_premium().is_some());
        l.device.look_again().await.unwrap();
        assert_eq!(l.device.no_premium(), None);
        l.an_hour_later().await;
        assert_eq!(l.tries().len(), 2);
        l.ends().await;
    };
    tokio::task::LocalSet::new().run_until(work).await;
}

#[tokio::test(start_paused = true)]
async fn it_tells_when_it_has_a_connection_and_when_not() {
    let work = async {
        let l = Loop::new(Some("made-up"), |_, number| number == 1);
        let mut state = l.device.state();
        assert!(!state.borrow_and_update().online);
        l.an_hour_later().await;
        assert!(!state.has_changed().unwrap(), "no Premium, no connection");
        l.device.look_again().await.unwrap();
        l.an_hour_later().await;
        assert!(state.has_changed().unwrap() && state.borrow_and_update().online);
        l.ends().await;
        assert!(!state.borrow().online, "the session is over");
    };
    tokio::task::LocalSet::new().run_until(work).await;
}

#[tokio::test(start_paused = true)]
async fn a_new_sign_in_without_premium_takes_nothing_away() {
    let work = async {
        // The one that is stored works.
        let mut l = Loop::new(Some("stored"), |who, _| who == "guest");
        l.device.picked(made_up("guest"));
        l.an_hour_later().await;
        assert_eq!(l.tries(), ["guest", "stored"]);
        assert!(l.stored());
        assert_eq!(l.device.no_premium(), None);
        assert_eq!(l.bench.toasts(), [plan::NOT_PREMIUM_TOAST]);
        l.ends().await;

        // Nothing is stored: it waits for the next sign-in.
        let mut l = Loop::new(None, |who, _| who == "guest");
        l.device.picked(made_up("guest"));
        l.an_hour_later().await;
        assert!(!l.stored());
        assert!(l.device.no_premium().is_some());
        assert_eq!(l.bench.toasts(), [plan::NOT_PREMIUM_TOAST]);
        let answer = l.device.look_again().await.unwrap_err();
        assert_eq!(answer.message(), plan::NO_PREMIUM);
        assert_eq!(l.tries(), ["guest"]);
        l.device.picked(made_up("other"));
        l.an_hour_later().await;
        assert_eq!(l.tries(), ["guest", "other"]);
        assert_eq!(l.device.no_premium(), None);
        l.ends().await;
    };
    tokio::task::LocalSet::new().run_until(work).await;
}

#[tokio::test]
async fn the_music_of_an_account_that_lost_premium_stops() {
    let mut bench = Bench::new();
    bench.plays(1);
    bench.told(view(1, TrackOrigin::List, &[(2, TrackOrigin::List)]));
    // As after any end that is not just the connection.
    bench.device.session_over(false);
    assert!(bench.device.now().is_none());
    assert!(bench.next().is_empty());
    assert!(lock(&bench.device.coast).is_none(), "nothing goes on");
    assert!(!*bench.device.playing.borrow());
}
