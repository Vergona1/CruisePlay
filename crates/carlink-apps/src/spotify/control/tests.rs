use std::sync::atomic::Ordering;

use carlink_core::music::{DeviceKind, MusicSort};
use carlink_core::shutdown::ShutdownHandle;

use super::*;
use crate::spotify_local::fake::FakeLocal;
use crate::spotify_local::{Loaded, Place, Stock};
use crate::spotify_pages::fake::{FakeCatalog, uri};

struct Car {
    player: Arc<SpotifyPlayer>,
    local: Arc<FakeLocal>,
    catalog: Arc<FakeCatalog>,
    news: tokio::sync::broadcast::Receiver<CoreEvent>,
    _stop: ShutdownHandle,
    _dir: tempfile::TempDir,
}

fn song(name: &str) -> String {
    uri("track", name)
}

fn next(name: &str, origin: MusicOrigin) -> NextSong {
    NextSong {
        uri: song(name),
        uid: Some(name.into()),
        origin,
    }
}

impl Car {
    async fn new(change: impl FnOnce(&mut FakeLocal)) -> Self {
        crate::install_test_crypto();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().to_path_buf();
        cfg.general.secrets_dir = dir.path().to_path_buf();
        let events = EventBus::new(64);
        let news = events.subscribe();
        let client = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
        let player = Arc::new(SpotifyPlayer::new(Arc::new(cfg), client, events));
        let catalog = Arc::new(FakeCatalog {
            songs: ["s2", "s1"].map(song).to_vec(),
            ..FakeCatalog::default()
        });
        let mut local = FakeLocal::new(false);
        local.catalog = Some(catalog.clone());
        change(&mut local);
        let local = Arc::new(local);
        player.attach_local(local.clone());
        let (stop, stopped) = ShutdownHandle::new();
        tokio::spawn(follow(player.clone(), stopped));
        let car = Self {
            player,
            local,
            catalog,
            news,
            _stop: stop,
            _dir: dir,
        };
        car.after(0).await;
        car
    }

    /// A song of the list "p1" plays, and these come next.
    fn plays(&self, name: &str, next: Vec<NextSong>) {
        self.local.load(&song(name), true);
        let place = Place {
            uri: song(name),
            context: Some(uri("playlist", "p1")),
            origin: MusicOrigin::List,
            last_of_list: Some(song(name)),
            shuffle: false,
            repeat: RepeatMode::Off,
        };
        self.local.place(place, next);
    }

    async fn after(&self, seconds: u64) {
        tokio::time::sleep(Duration::from_millis(seconds * 1000 + 1)).await;
    }

    fn told(&mut self) -> Vec<MusicStatus> {
        let mut all = Vec::new();
        while let Ok(event) = self.news.try_recv() {
            if let CoreEvent::MusicStatus(status) = event {
                all.push(status);
            }
        }
        all
    }

    fn sent(&self) -> Vec<LocalCommand> {
        std::mem::take(&mut *self.local.sent.lock().unwrap())
    }

    fn sleep(&self) -> Option<SleepLeft> {
        self.player.music_status().sleep
    }
}

fn device(id: &str, active: bool) -> MusicDevice {
    MusicDevice {
        id: id.into(),
        name: format!("Made-up {id}"),
        kind: DeviceKind::Speaker,
        active,
        here: id == "here",
    }
}

#[tokio::test(start_paused = true)]
async fn the_page_of_what_comes_next_is_what_the_player_has() {
    let mut car = Car::new(|_| ()).await;
    let empty = car.player.browse(MusicPage::QUEUE).await.unwrap();
    assert!(empty.sections.is_empty() && !empty.incomplete);
    let episode = NextSong {
        uri: uri("episode", "e1"),
        uid: None,
        origin: MusicOrigin::Queue,
    };
    car.plays(
        "s1",
        vec![
            next("q1", MusicOrigin::Queue),
            episode,
            next("s2", MusicOrigin::List),
            next("x1", MusicOrigin::Similar),
        ],
    );
    car.after(1).await;
    let told = car.told();
    let rev = told.last().unwrap().next_rev;
    assert!(rev > told[0].next_rev);

    let page = car.player.browse(MusicPage::QUEUE).await.unwrap();
    // The name of the list was asked for: nobody opened its page here.
    assert_eq!(page.subtitle.as_deref(), Some("Road"));
    let sections = page.sections.iter();
    let sections: Vec<_> = sections
        .map(|s| (s.origin, &*s.title, s.items.len()))
        .collect();
    assert_eq!(
        sections,
        [
            (Some(MusicOrigin::Queue), "Your queue", 2),
            (Some(MusicOrigin::List), "Next from Road", 1),
            (Some(MusicOrigin::Similar), "Similar songs", 1),
        ]
    );
    let first = &page.sections[0].items[0];
    assert_eq!(
        (first.title.as_str(), first.uid.as_deref()),
        ("Song q1", Some("q1"))
    );
    assert!(first.image_url.is_some() && first.artist_uri.is_some());
    assert_eq!(page.sections[0].items[1].title, "Episode");
    assert!(!page.incomplete);

    // Without a connection it is still the truth. What is not known has a plain name.
    car.catalog.down.store(true, Ordering::SeqCst);
    let new = |name| next(name, MusicOrigin::List);
    car.plays("s1", vec![new("s2"), new("n1"), new("n2")]);
    *car.local.stock.lock().unwrap() = Stock {
        ahead: vec![Loaded {
            uri: song("n1"),
            title: "Loaded".into(),
            whole: true,
        }],
        ..Stock::default()
    };
    let page = car.player.browse(MusicPage::QUEUE).await.unwrap();
    let titles: Vec<_> = page.sections[0].items.iter().map(|i| &*i.title).collect();
    assert_eq!(titles, ["Song s2", "Loaded", "Song"]);
    assert!(page.incomplete);
    assert!(car.player.music_status().next_rev > rev);
}

#[tokio::test(start_paused = true)]
async fn the_queue_is_changed_only_where_it_still_is_what_one_sees() {
    let car = Car::new(|_| ()).await;
    let queue = |name| next(name, MusicOrigin::Queue);
    let all = vec![queue("q1"), queue("q2"), next("s2", MusicOrigin::List)];
    car.plays("s1", all);
    let player = &car.player;
    player.remove_queued("q1").await.unwrap();
    player.move_queued("q2", Some("q1")).await.unwrap();
    player.move_queued("q1", None).await.unwrap();
    player.move_queued("q1", Some("q1")).await.unwrap();
    player.skip_to(&song("s2"), Some("s2")).await.unwrap();
    player.clear_queue().await.unwrap();
    let target = MusicTarget::Uri { uri: song("s9") };
    player.queue(target).await.unwrap();
    let (one, two) = ("q1".to_string(), "q2".to_string());
    assert_eq!(
        car.sent(),
        [
            LocalCommand::RemoveQueued(one.clone()),
            LocalCommand::MoveQueued {
                uid: two,
                before: Some(one.clone())
            },
            LocalCommand::MoveQueued {
                uid: one,
                before: None
            },
            LocalCommand::SkipTo {
                uri: song("s2"),
                uid: Some("s2".into())
            },
            LocalCommand::ClearQueue,
            LocalCommand::Queue(song("s9")),
        ]
    );
    for late in [
        player.remove_queued("s2").await,
        player.remove_queued("gone").await,
        player.move_queued("q1", Some("s2")).await,
        player.skip_to(&song("gone"), None).await,
        player.skip_to(&song("s2"), Some("q1")).await,
    ] {
        assert_eq!(late.unwrap_err().kind(), "not_found");
    }
    assert!(car.sent().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_list_starts_mixed_with_one_command() {
    let car = Car::new(|_| ()).await;
    let list = uri("playlist", "p1");
    let mixed = PlayOptions {
        shuffle: Some(true),
        ..PlayOptions::default()
    };
    let target = MusicTarget::Uri { uri: list.clone() };
    car.player.play_with(target.clone(), mixed).await.unwrap();
    let with = |uri: Option<String>| LocalCommand::PlayWith {
        context: list.clone(),
        uri,
        shuffle: Some(true),
        order: Vec::new(),
    };
    let in_list = MusicTarget::InContext {
        context: list.clone(),
        uri: song("s2"),
    };
    car.player.play_with(in_list, mixed).await.unwrap();
    assert_eq!(car.sent(), [with(None), with(Some(song("s2")))]);
    // One song has no order.
    let one = MusicTarget::Uri { uri: song("s1") };
    let item = car.player.play_with(one, mixed).await.unwrap();
    assert_eq!((item.uri, item.kind), (song("s1"), MusicKind::Track));
    assert_eq!(car.sent(), [LocalCommand::Play(song("s1"))]);
    // In the order of the screen, also when its page is not kept any more.
    let sorted = PlayOptions {
        sort: MusicSort::Title,
        ..PlayOptions::default()
    };
    let in_order = LocalCommand::PlayWith {
        context: list.clone(),
        uri: None,
        shuffle: None,
        order: vec![song("s1"), song("s2")],
    };
    for _ in 0..2 {
        car.player.play_with(target.clone(), sorted).await.unwrap();
        assert_eq!(car.sent(), std::slice::from_ref(&in_order));
    }
    // A podcast is never mixed.
    let show = MusicTarget::Uri {
        uri: uri("show", "talk"),
    };
    car.player.play_with(show, mixed).await.unwrap();
    let [LocalCommand::PlayWith { uri: first, .. }] = &car.sent()[..] else {
        panic!("a podcast starts with an episode");
    };
    assert!(first.as_ref().unwrap().starts_with("spotify:episode:"));
    // Words that name a list start it mixed too.
    let words = MusicTarget::Search {
        query: "liked songs".into(),
        kind: Some(MusicKind::Playlist),
    };
    car.player.play_with(words, mixed).await.unwrap();
    assert!(
        matches!(&car.sent()[..], [LocalCommand::PlayWith { context, shuffle: Some(true), .. }]
        if context == MusicPage::LIKED)
    );
    // Without the order nothing starts.
    let target = MusicTarget::Uri {
        uri: uri("playlist", "p2"),
    };
    car.catalog.down.store(true, Ordering::SeqCst);
    assert!(car.player.play_with(target, sorted).await.is_err());
    assert!(car.sent().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_music_sleeps_after_the_time_that_was_chosen() {
    let mut car = Car::new(|_| ()).await;
    let after = |minutes| Some(SleepTimer::After { minutes });
    assert!(
        car.player.set_sleep(after(15)).await.is_err(),
        "nothing plays"
    );
    car.plays("s1", Vec::new());
    for wrong in [0, 721] {
        assert!(car.player.set_sleep(after(wrong)).await.is_err());
    }
    car.player.set_sleep(after(2)).await.unwrap();
    assert_eq!(car.sleep(), Some(SleepLeft::After { seconds: 120 }));
    car.told();
    car.after(119).await;
    assert!(car.local.now().unwrap().playing);
    let told: Vec<_> = car.told().iter().map(|status| status.sleep).collect();
    let left = |seconds| Some(SleepLeft::After { seconds });
    assert_eq!(told, [left(120), left(60)], "once a minute");
    car.after(2).await;
    assert!(!car.local.now().unwrap().playing);
    assert_eq!(car.sleep(), None);
    assert_eq!(car.told().last().unwrap().sleep, None);
    assert_eq!(car.sent(), [LocalCommand::Pause]);

    // Music that was paused before is not touched, and the timer is gone all the same.
    car.player.set_sleep(after(1)).await.unwrap();
    car.after(61).await;
    assert_eq!((car.sleep(), car.sent().len()), (None, 0));

    // Turned off, or gone with the player: the music goes on.
    car.player.resume().await.unwrap();
    car.player.set_sleep(after(1)).await.unwrap();
    car.player.set_sleep(None).await.unwrap();
    car.after(90).await;
    assert!(car.local.now().unwrap().playing);
    car.player.set_sleep(after(1)).await.unwrap();
    car.player.restart().await.unwrap();
    assert_eq!(car.sleep(), None);
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_timer_is_a_wish_also_while_the_music_waits_for_the_internet() {
    let car = Car::new(|_| ()).await;
    let wishes = car.player.wishes();
    car.plays("s1", Vec::new());
    let timer = Some(SleepTimer::After { minutes: 1 });
    car.player.set_sleep(timer).await.unwrap();
    car.after(1).await;
    // What was loaded is over.
    car.local.state.lock().unwrap().moved(200_000, false);
    car.local.stock.lock().unwrap().dry = true;
    assert_eq!((wishes.count(), wishes.slept()), (0, 0));
    car.after(60).await;
    assert_eq!(car.sleep(), None);
    assert_eq!(car.sent(), [LocalCommand::Pause], "it does not go on later");
    assert_eq!((wishes.count(), wishes.slept()), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn the_music_sleeps_at_the_end_of_the_song() {
    let car = Car::new(|_| ()).await;
    car.plays("s1", Vec::new());
    let end = Some(SleepTimer::EndOfItem);
    car.player.set_sleep(end).await.unwrap();
    car.after(1).await;
    assert_eq!(car.sleep(), Some(SleepLeft::EndOfItem));
    // Another timer takes its place.
    let minutes = SleepTimer::After { minutes: 5 };
    car.player.set_sleep(Some(minutes)).await.unwrap();
    car.player.set_sleep(end).await.unwrap();
    car.player.set_sleep(None).await.unwrap();
    let stop = LocalCommand::StopAfterSong;
    assert_eq!(
        car.sent(),
        [stop(true), stop(false), stop(true), stop(false)]
    );
    // The player stopped there.
    car.player.set_sleep(end).await.unwrap();
    let over = |state: &mut LocalState| state.stops_after_song = false;
    car.local.more.send_modify(over);
    car.after(0).await;
    assert_eq!(car.sleep(), None);
}

#[tokio::test(start_paused = true)]
async fn the_music_moves_between_devices_while_spotify_allows_it() {
    for (hands, allowed) in [
        (Ok(()), true),
        (Err(ServiceError::timeout("late")), true),
        (Err(ServiceError::not_supported("no")), false),
    ] {
        let fails = hands.is_err();
        let mut car = Car::new(|local| local.hands = hands).await;
        let devices = vec![device("a", false), device("here", true)];
        let set = |state: &mut LocalState| state.devices = devices.clone();
        car.local.more.send_modify(set);
        car.after(0).await;
        let mut told = false;
        while let Ok(event) = car.news.try_recv() {
            told |= matches!(event, CoreEvent::MusicDevices(all) if all.len() == 2);
        }
        assert!(told);
        assert!(car.player.music_status().can.devices);
        assert!(car.player.devices().await.unwrap()[0].here);
        assert_eq!(
            car.player.play_on("gone").await.unwrap_err().kind(),
            "not_found"
        );
        let moved = car.player.play_on("a").await;
        assert_eq!(moved.is_err(), fails);
        assert_eq!(car.player.music_status().can.devices, allowed);
        assert_eq!(car.player.devices().await.is_ok(), allowed);
        if allowed {
            car.player.play_on("here").await.unwrap();
            assert_eq!(car.sent(), [LocalCommand::TakeOver]);
            assert!(car.local.now().unwrap().playing);
            continue;
        }
        assert!(!car.told().last().unwrap().can.devices);
        // Somebody else may be allowed to.
        *car.catalog.who.lock().unwrap() = "another".into();
        assert!(car.player.music_status().can.devices);
    }
}

#[tokio::test(start_paused = true)]
async fn what_a_speaker_plays_is_told_without_the_second_sign_in() {
    let car = Car::new(|_| ()).await;
    let there = crate::spotify_local::Elsewhere {
        uri: song("s1"),
        context_uri: Some(uri("playlist", "p1")),
        playing: true,
    };
    let active = |device: MusicDevice| {
        let set = |state: &mut LocalState| state.devices = vec![device.clone()];
        car.local.more.send_modify(set);
    };
    let now = || async { car.player.now_playing().await.unwrap() };
    *car.local.there.lock().unwrap() = Some(there.clone());
    active(device("a", true));
    let speaker = now().await.unwrap();
    assert_eq!(speaker.device.as_deref(), Some("Made-up a"));
    assert_eq!((speaker.title.as_str(), speaker.playing), ("Song s1", true));
    // Nothing here has a hold on it, and no button pretends to.
    assert!(speaker.out_of_reach);
    let player = &car.player;
    let to = SeekTo::Relative { seconds: 15.0 };
    for refused in [
        player.pause().await,
        player.next().await,
        player.previous().await,
        player.seek(to).await,
        player.set_shuffle(true).await,
        player.set_repeat(RepeatMode::All).await,
        player.set_sleep(Some(SleepTimer::EndOfItem)).await,
    ] {
        assert_eq!(refused.unwrap_err().message(), ELSEWHERE);
    }
    // Its song can be liked, and here the like is taken back.
    player.set_liked(false).await.unwrap();
    assert_eq!(car.catalog.changes.lock().unwrap().len(), 1);
    // The pause was for what may be on its way here.
    assert_eq!(car.sent(), [LocalCommand::Pause]);
    // The music of the phone comes here by itself.
    active(MusicDevice {
        kind: DeviceKind::Phone,
        ..device("b", true)
    });
    assert_eq!(now().await, None);
    active(device("a", true));
    car.player.take_over().await.unwrap();
    let here = now().await.unwrap();
    assert!(here.device.is_none() && !here.out_of_reach);
    car.player.pause().await.unwrap();
    car.local.load(&song("s2"), true);
    assert_eq!(now().await.unwrap().uri, Some(song("s2")));
}

#[tokio::test(start_paused = true)]
async fn the_music_of_the_phone_is_here_once_it_plays() {
    let car = Car::new(|_| ()).await;
    car.player.take_over().await.unwrap();
    assert!(car.local.now().unwrap().playing);
    car.player.take_over().await.unwrap();
    assert_eq!(car.sent(), [LocalCommand::TakeOver], "it is here already");
    let deaf = Car::new(|local| local.deaf = true).await;
    assert!(deaf.player.take_over().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn speed_steps_and_sound_reach_the_player() {
    let car = Car::new(|_| ()).await;
    car.local.load(&uri("episode", "e1"), true);
    assert!(car.player.set_speed(125).await.is_err());
    car.player.set_speed(150).await.unwrap();
    assert_eq!(car.local.now().unwrap().speed_pct, Some(150));
    let step = |seconds| car.player.seek(SeekTo::Relative { seconds });
    step(15.0).await.unwrap();
    step(15.0).await.unwrap();
    step(-15.0).await.unwrap();
    let to = |seconds| car.player.seek(SeekTo::Absolute { seconds });
    to(9_999.0).await.unwrap();
    assert!(to(f64::NAN).await.is_err() && step(f64::NAN).await.is_err());
    let sent = car.sent().into_iter().map(|command| match command {
        LocalCommand::Seek(ms) => ms / 1000,
        other => panic!("{other:?}"),
    });
    assert_eq!(sent.collect::<Vec<_>>(), [15, 30, 15, 200]);

    let sound = SoundSettings {
        quality_kbps: 160,
        same_loudness: true,
        similar_songs: Some(false),
    };
    car.player.set_sound(sound);
    let status = car.player.music_status();
    assert_eq!(status.sound, Some(sound));
    assert!(status.can.speed && status.can.sleep && status.can.up_next);

    // Not chosen: what the account says, once it is known.
    let similar_songs = None;
    car.player.set_sound(SoundSettings {
        similar_songs,
        ..sound
    });
    let similar = || car.player.music_status().sound.unwrap().similar_songs;
    assert_eq!(similar(), None);
    for says in [Some(false), Some(true)] {
        let set = |state: &mut LocalState| state.account_similar = says;
        car.local.more.send_modify(set);
        assert_eq!(similar(), says);
    }
}

#[tokio::test(start_paused = true)]
async fn the_screen_is_told_when_the_player_has_its_connection() {
    let mut car = Car::new(|_| {}).await;
    car.told();
    for online in [true, false, true] {
        let set = |state: &mut LocalState| state.online = online;
        car.local.more.send_modify(set);
        car.after(0).await;
        let told: Vec<_> = car.told().iter().map(|status| status.online).collect();
        assert_eq!(told, [Some(online)]);
        assert_eq!(car.player.music_status().online, Some(online));
    }
}

#[tokio::test]
async fn without_a_player_here_nothing_of_this_is_offered() {
    crate::install_test_crypto();
    let client = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
    let player = SpotifyPlayer::new(Arc::default(), client, EventBus::new(4));
    // Only the Web API is there, and it can like a song.
    let mut like = MusicStatus::default();
    like.can.save = vec![MusicKind::Track];
    assert_eq!(player.music_status(), like);
    for refused in [
        player.clear_queue().await,
        player.set_speed(150).await,
        player.set_sleep(None).await,
        player.take_over().await,
        player.browse(MusicPage::QUEUE).await.map(drop),
    ] {
        assert_eq!(refused.unwrap_err().kind(), "not_supported");
    }
}

/// A guard of the players, as in the daemon.
async fn guard(car: &Car) -> (EventBus, ShutdownHandle) {
    let events = EventBus::new(16);
    let (handle, stop) = ShutdownHandle::new();
    let video = crate::youtube::YouTubePlayer::new(
        Config::default().apps.youtube,
        crate::process::ChildEnv::inherit(),
        events.clone(),
    );
    tokio::spawn(crate::media_guard(
        events.clone(),
        Arc::new(video),
        car.player.clone(),
        car.player.wishes(),
        stop,
    ));
    car.after(1).await;
    (events, handle)
}

fn call(active: bool) -> CoreEvent {
    let status = match active {
        true => carlink_core::CallStatus::Active,
        false => carlink_core::CallStatus::Idle,
    };
    CoreEvent::Call(carlink_core::CallState {
        status,
        ..Default::default()
    })
}

/// A speaker at home begins to play on the same account, or stops.
fn speaker_plays(car: &Car, plays: bool) {
    let speaker = |state: &mut LocalState| state.devices = vec![device("speaker", true)];
    car.local.more.send_modify(speaker);
    *car.local.there.lock().unwrap() = plays.then(|| crate::spotify_local::Elsewhere {
        uri: song("s1"),
        context_uri: None,
        playing: true,
    });
}

#[tokio::test(start_paused = true)]
async fn music_does_not_go_on_after_a_call_when_the_sleep_timer_ran_out_in_it() {
    for (minutes, goes_on) in [(1, false), (5, true)] {
        let car = Car::new(|_| ()).await;
        car.plays("s1", Vec::new());
        let (events, _guard) = guard(&car).await;
        let timer = Some(SleepTimer::After { minutes });
        car.player.set_sleep(timer).await.unwrap();
        car.after(50).await;
        events.publish(call(true));
        car.after(30).await;
        assert!(!car.local.now().unwrap().playing, "paused for the call");
        assert_eq!(car.sleep().is_some(), goes_on);
        events.publish(call(false));
        car.after(10).await;
        assert_eq!(car.local.now().unwrap().playing, goes_on, "{minutes}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_does_not_bring_the_music_of_a_speaker_into_the_car() {
    // It played before the call and is turned off in it.
    let car = Car::new(|_| ()).await;
    speaker_plays(&car, true);
    let (events, _guard) = guard(&car).await;
    assert!(car.player.now_playing().await.unwrap().unwrap().playing);
    events.publish(call(true));
    car.after(30).await;
    speaker_plays(&car, false);
    events.publish(call(false));
    car.after(10).await;
    assert_eq!(car.sent(), []);

    // The car played before the call, and somebody moves the music to the speaker in it.
    let car = Car::new(|_| ()).await;
    car.plays("s1", Vec::new());
    let (events, _guard) = guard(&car).await;
    events.publish(call(true));
    car.after(5).await;
    assert_eq!(car.sent(), [LocalCommand::Pause]);
    car.local.restart();
    car.local.offline.store(false, Ordering::SeqCst);
    speaker_plays(&car, true);
    events.publish(call(false));
    car.after(10).await;
    assert_eq!(car.sent(), []);
}
