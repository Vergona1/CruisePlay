use std::sync::atomic::Ordering;

use carlink_core::shutdown::ShutdownHandle;

use super::*;
use crate::spotify_local::fake::FakeLocal;
use crate::spotify_local::{Loaded, Stock};
use crate::spotify_pages::fake::{FakeCatalog, uri};

fn song(name: &str) -> String {
    uri("track", name)
}

/// The car's player with a library of four songs: `same` is the recording of `old`, and
/// `other` a release that the record of `new` names.
struct Car {
    player: Arc<SpotifyPlayer>,
    local: Arc<FakeLocal>,
    catalog: Arc<FakeCatalog>,
    events: EventBus,
    stop: ShutdownHandle,
    _dir: tempfile::TempDir,
}

impl Car {
    async fn new(closed: bool) -> Self {
        Self::with(|catalog| catalog.closed = closed).await
    }

    async fn with(change: impl FnOnce(&mut FakeCatalog)) -> Self {
        crate::install_test_crypto();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().to_path_buf();
        cfg.general.secrets_dir = dir.path().to_path_buf();
        cfg.apps.spotify.enabled = true;
        let events = EventBus::new(64);
        let client = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
        let player = Arc::new(SpotifyPlayer::new(Arc::new(cfg), client, events.clone()));
        let releases = [
            (song("same"), (vec![], "ONE")),
            (song("old"), (vec![], "ONE")),
            (song("new"), (vec![song("other")], "TWO")),
            (song("not"), (vec![song("x")], "SIX")),
        ];
        let mut catalog = FakeCatalog {
            songs: ["liked", "old", "other", "last"].map(song).to_vec(),
            releases: releases.into_iter().collect(),
            ..FakeCatalog::default()
        };
        change(&mut catalog);
        let catalog = Arc::new(catalog);
        let mut local = FakeLocal::new(false);
        local.catalog = Some(catalog.clone());
        let local = Arc::new(local);
        player.attach_local(local.clone());
        let (stop, stopped) = ShutdownHandle::new();
        tokio::spawn(follow(player.clone(), events.subscribe(), stopped));
        Self {
            player,
            local,
            catalog,
            events,
            stop,
            _dir: dir,
        }
    }

    /// The song starts. What its sign says in that moment.
    fn start(&self, name: &str) -> Option<bool> {
        self.local.load(&song(name), true);
        self.events.publish(CoreEvent::NowPlaying(None));
        self.sign()
    }

    fn sign(&self) -> Option<bool> {
        self.local.now().unwrap().liked
    }

    async fn after(&self, seconds: u64) -> Option<bool> {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        self.sign()
    }

    fn changes(&self) -> Vec<String> {
        self.catalog.changes.lock().unwrap().clone()
    }
}

#[tokio::test(start_paused = true)]
async fn each_song_shows_whether_it_is_liked() {
    let car = Car::new(false).await;
    assert_eq!(car.start("liked"), None);
    assert_eq!(car.after(1).await, Some(true));
    for (name, liked) in [("same", true), ("new", true), ("not", false)] {
        car.start(name);
        assert_eq!(car.after(5).await, Some(liked), "{name}");
        // Known now: the sign is right from the first moment.
        assert_eq!(car.start("liked"), Some(true));
        assert_eq!(car.start(name), Some(liked), "{name}");
    }
    // The song after this one is asked for before it starts.
    let next = |name| Loaded {
        uri: song(name),
        ..Loaded::default()
    };
    *car.local.stock.lock().unwrap() = Stock {
        ahead: vec![next("later")],
        ..Stock::default()
    };
    car.after(50).await;
    assert_eq!(car.start("later"), Some(false));
    // Each song is asked for once, whatever plays and however long.
    car.after(600).await;
    let once = |mut asked: Vec<String>| {
        let all = asked.len();
        asked.sort();
        asked.dedup();
        assert_eq!(asked.len(), all);
    };
    once(car.catalog.asked.lock().unwrap().clone());
    once(car.catalog.learned.lock().unwrap().concat());
    car.stop.trigger();
}

#[tokio::test(start_paused = true)]
async fn without_an_answer_it_is_asked_again_while_the_song_plays() {
    let car = Car::new(false).await;
    car.local.offline.store(true, Ordering::SeqCst);
    car.start("new");
    assert_eq!(car.after(60).await, None);
    // The session is up and does not answer yet.
    car.catalog.down.store(true, Ordering::SeqCst);
    car.local.offline.store(false, Ordering::SeqCst);
    assert_eq!(car.after(300).await, None);
    car.catalog.down.store(false, Ordering::SeqCst);
    assert_eq!(car.after(31).await, Some(true));
}

#[tokio::test(start_paused = true)]
async fn a_like_made_on_the_phone_shows_within_a_minute() {
    let car = Car::new(false).await;
    car.start("not");
    assert_eq!(car.after(5).await, Some(false));
    let change = |to: &str| {
        let line = format!("{} {to}", song("not"));
        car.catalog.changes.lock().unwrap().push(line);
    };
    change("true");
    assert_eq!(car.after(60).await, Some(true));
    change("false");
    assert_eq!(car.after(60).await, Some(false));
}

#[tokio::test(start_paused = true)]
async fn a_tap_changes_what_is_really_in_the_library() {
    let car = Car::new(false).await;
    // Liked as another release, whether that is on the screen yet or not: no second one.
    for name in ["new", "same", "liked"] {
        car.start(name);
        car.player.set_liked(true).await.unwrap();
        assert_eq!(car.after(5).await, Some(true));
    }
    assert!(car.changes().is_empty());
    for (name, there) in [("new", "other"), ("same", "old"), ("liked", "liked")] {
        car.start(name);
        car.after(5).await;
        car.player.set_liked(false).await.unwrap();
        assert_eq!(car.sign(), Some(false));
        assert_eq!(
            car.changes().last(),
            Some(&format!("{} false", song(there)))
        );
    }
    car.start("not");
    car.player.set_liked(true).await.unwrap();
    assert_eq!(car.sign(), Some(true));
    assert_eq!(car.changes().last(), Some(&format!("{} true", song("not"))));
    assert_eq!(car.after(120).await, Some(true));
}

#[tokio::test(start_paused = true)]
async fn a_tap_shows_at_once_and_goes_back_when_spotify_refuses() {
    let car = Car::new(true).await;
    car.start("not");
    assert_eq!(car.after(5).await, Some(false));
    {
        let busy = car.player.like_turn.lock().await;
        let mut tap = std::pin::pin!(car.player.set_liked(true));
        let waits = tokio::time::timeout(Duration::from_secs(1), &mut tap).await;
        assert!(waits.is_err());
        assert_eq!(car.sign(), Some(true), "at once");
        drop(busy);
        assert!(tap.await.is_err());
    }
    assert_eq!(car.sign(), Some(false));
    // The same for a song that is liked.
    car.start("liked");
    car.after(5).await;
    assert!(car.player.set_liked(false).await.is_err());
    assert_eq!(car.sign(), Some(true));
}

#[tokio::test(start_paused = true)]
async fn of_several_taps_only_the_last_one_counts() {
    let car = Car::new(false).await;
    car.start("not");
    car.after(5).await;
    let busy = car.player.like_turn.lock().await;
    let taps = async {
        tokio::join!(
            car.player.set_liked(true),
            car.player.set_liked(false),
            car.player.set_liked(true),
        )
    };
    let free = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(busy);
    };
    let ((a, b, c), ()) = tokio::join!(taps, free);
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(car.sign(), Some(true));
    assert_eq!(car.changes(), [format!("{} true", song("not"))]);
}

#[tokio::test(start_paused = true)]
async fn an_empty_answer_is_no_plus_and_the_music_loads_first() {
    let car = Car::new(false).await;
    *car.local.stock.lock().unwrap() = Stock {
        playing: Some(Loaded::default()),
        ..Stock::default()
    };
    let many = (0..40).map(|n| song(&format!("m{n}")));
    let lines = many.map(|uri| format!("{uri} true"));
    car.catalog.changes.lock().unwrap().extend(lines);
    car.catalog.empty.store(true, Ordering::SeqCst);
    car.start("same");
    // The song itself is known; of the library nothing comes.
    assert_eq!(car.after(9).await, None);
    car.catalog.empty.store(false, Ordering::SeqCst);
    assert_eq!(car.after(40).await, Some(true));
    assert!(car.catalog.most.load(Ordering::SeqCst) <= FEW_BESIDE);
}

#[tokio::test(start_paused = true)]
async fn a_song_that_is_not_loaded_yet_comes_before_the_library() {
    let songs = |catalog: &mut FakeCatalog| {
        catalog.songs = (0..200).map(|n| song(&format!("m{n}"))).collect();
    };
    let car = Car::with(songs).await;
    // The player has nothing yet.
    assert_eq!(car.local.stock().playing, None);
    car.start("not");
    car.after(9).await;
    assert_eq!(car.catalog.most.load(Ordering::SeqCst), FEW_BESIDE);
    let whole = Loaded {
        whole: true,
        ..Loaded::default()
    };
    car.local.stock.lock().unwrap().playing = Some(whole);
    assert_eq!(car.after(15).await, Some(false));
    assert_eq!(car.catalog.most.load(Ordering::SeqCst), FEW);
}

#[tokio::test(start_paused = true)]
async fn songs_that_spotify_has_no_record_of_hold_up_nothing() {
    let many: Vec<_> = (0..60).map(|n| song(&format!("gone{n}"))).collect();
    let car = Car::with(|catalog| {
        catalog.songs.extend(many.clone());
        catalog.lost = many;
    })
    .await;
    car.local.stock.lock().unwrap().playing = Some(Loaded {
        whole: true,
        ..Loaded::default()
    });
    car.start("not");
    assert_eq!(car.after(12).await, Some(false));
    let asked = car.catalog.learned.lock().unwrap().len();
    assert!(asked <= 5, "{asked}");
}

#[tokio::test(start_paused = true)]
async fn a_tap_is_sent_although_the_library_does_not_come() {
    let car = Car::new(false).await;
    car.catalog.slow.store(600, Ordering::SeqCst);
    car.start("not");
    car.after(3).await;
    // Taking back needs to know what is there.
    assert!(car.player.set_liked(false).await.is_err());
    assert!(car.changes().is_empty());
    let at = tokio::time::Instant::now();
    car.player.set_liked(true).await.unwrap();
    assert!(at.elapsed() <= BEFORE_LIKE);
    assert_eq!(car.changes(), [format!("{} true", song("not"))]);
    assert_eq!(car.sign(), Some(true), "what Spotify took is known");
    // With a library that was read before, what is in that can go.
    car.catalog.slow.store(0, Ordering::SeqCst);
    assert_eq!(car.after(60).await, Some(true));
    car.catalog.slow.store(600, Ordering::SeqCst);
    car.player.set_liked(false).await.unwrap();
    assert_eq!(car.sign(), Some(false));
}

#[tokio::test(start_paused = true)]
async fn a_library_that_is_too_large_says_nothing_about_other_songs() {
    let car = Car::with(|catalog| catalog.cut = true).await;
    car.start("same");
    assert_eq!(car.after(5).await, Some(true));
    car.start("not");
    assert_eq!(car.after(60).await, None);
    car.player.set_liked(true).await.unwrap();
    assert_eq!(car.after(60).await, Some(true));
}

#[test]
fn the_pauses_grow() {
    let waits = |next: Next| [1, 2, 5, 40].map(|tries| next.wait(tries).as_secs());
    assert_eq!(waits(Next::Failed), [2, 4, 30, 30]);
    assert_eq!(waits(Next::WebFailed), [15, 30, 240, 240]);
    assert_eq!(waits(Next::After(AGAIN)), [45; 4]);
}

/// A Web API with one liked song that plays on a phone. Returns its address and what it
/// was asked.
async fn web_api() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = asked.clone();
    tokio::spawn(async move {
        let mut liked = true;
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut line = String::new();
            let mut reader = BufReader::new(&mut stream);
            reader.read_line(&mut line).await.unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).await.unwrap() <= 2 {
                    break;
                }
            }
            let mut words = line.split(' ');
            let (method, target) = (words.next().unwrap(), words.next().unwrap());
            log.lock().unwrap().push(format!("{method} {target}"));
            let body = match method {
                "GET" if target.starts_with("/me/library/contains") => format!("[{liked}]"),
                "GET" => json!({
                    "is_playing": true,
                    "device": {"name": "Phone"},
                    "item": {
                        "name": "Song",
                        "uri": song("played"),
                        "linked_from": {"uri": song("asked")},
                    },
                })
                .to_string(),
                _ => {
                    liked = method == "PUT";
                    String::new()
                }
            };
            respond(stream, "200 OK", &body).await;
        }
    });
    (base, asked)
}

#[tokio::test]
async fn a_song_on_another_device_shows_the_same_truth() {
    crate::install_test_crypto();
    let (base, asked) = web_api().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rt"), "RT").unwrap();
    let mut cfg = Config::default();
    cfg.general.data_dir = dir.path().to_path_buf();
    cfg.general.secrets_dir = dir.path().to_path_buf();
    cfg.general.enforce_secret_permissions = false;
    cfg.apps.spotify.enabled = true;
    cfg.apps.spotify.client_id = "cid".into();
    cfg.apps.spotify.refresh_token_file = "rt".into();
    cfg.apps.spotify.api_base = base;
    let events = EventBus::new(64);
    let client = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
    let player = Arc::new(SpotifyPlayer::new(Arc::new(cfg), client, events.clone()));
    let until = Instant::now() + Duration::from_secs(600);
    player.token.lock().await.value = Some(("AT".into(), until));

    let now = player.now_playing().await.unwrap().unwrap();
    // The release in the list, not the one Spotify plays for it.
    assert_eq!((now.uri, now.liked), (Some(song("asked")), None));
    let mut news = events.subscribe();
    let song_there = player.current().unwrap();
    assert_eq!(player.look(Some(&song_there), 0).await, Next::After(AGAIN));
    let Ok(CoreEvent::NowPlaying(Some(now))) = news.try_recv() else {
        panic!("it is told");
    };
    assert_eq!(now.liked, Some(true));
    player.set_liked(false).await.unwrap();
    let now = player.now_playing().await.unwrap().unwrap();
    assert_eq!(now.liked, Some(false));
    let removed = asked.lock().unwrap().iter().any(|line| {
        line.starts_with("DELETE /me/library?uris=") && line.contains(&"asked".to_string())
    });
    assert!(removed);
}
