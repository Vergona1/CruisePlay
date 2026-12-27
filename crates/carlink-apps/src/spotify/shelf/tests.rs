use std::sync::atomic::Ordering;

use super::*;
use crate::spotify_local::fake::FakeLocal;
use crate::spotify_pages::fake::{FakeCatalog, uri};
use crate::spotify_pages::{ListEntry, ListRecord};
use carlink_core::apps::MusicSection;
use tokio::sync::broadcast;

struct Car {
    player: Arc<SpotifyPlayer>,
    local: Arc<FakeLocal>,
    catalog: Arc<FakeCatalog>,
    news: broadcast::Receiver<CoreEvent>,
    dir: tempfile::TempDir,
}

fn mine() -> String {
    uri("playlist", "mine")
}

impl Car {
    fn new(change: impl FnOnce(&mut FakeCatalog)) -> Self {
        crate::install_test_crypto();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().to_path_buf();
        cfg.general.secrets_dir = dir.path().to_path_buf();
        cfg.apps.spotify.enabled = true;
        cfg.apps.spotify.api_base = "http://127.0.0.1:1".into();
        cfg.apps.spotify.accounts_base = "http://127.0.0.1:1".into();
        let events = EventBus::new(256);
        let client = crate::geocode::build_client(Duration::from_secs(5)).unwrap();
        let player = SpotifyPlayer::new(Arc::new(cfg), client, events.clone());
        let list = |name: &str, own| ListRecord {
            uri: uri("playlist", name),
            name: format!("The {name} list"),
            own,
            ..ListRecord::default()
        };
        let mut catalog = FakeCatalog {
            lists: vec![list("mine", true), list("road", false)],
            songs: vec![uri("track", "s1"), uri("track", "s2")],
            entries: Mutex::new(vec![ListEntry {
                uri: uri("track", "s1"),
                uid: Some("a".into()),
                added: 5,
            }]),
            ..FakeCatalog::default()
        };
        change(&mut catalog);
        let catalog = Arc::new(catalog);
        let mut local = FakeLocal::new(false);
        local.catalog = Some(catalog.clone());
        let local = Arc::new(local);
        let news = events.subscribe();
        player.attach_local(local.clone());
        Self {
            player: Arc::new(player),
            local,
            catalog,
            news,
            dir,
        }
    }

    fn refuse(&self, what: &'static str) {
        self.catalog.refused.lock().unwrap().push(what);
    }

    /// What was told about saving since the last look.
    fn told(&mut self) -> Vec<Option<bool>> {
        let mut told = Vec::new();
        while let Ok(event) = self.news.try_recv() {
            if let CoreEvent::MusicSaved { saved, .. } = event {
                told.push(saved);
            }
        }
        told
    }

    fn can(&self) -> carlink_core::music::MusicAbilities {
        self.player.music_status().can
    }

    fn last_sent(&self) -> LocalCommand {
        self.local.sent.lock().unwrap().last().cloned().unwrap()
    }

    async fn page(&self, uri: &str) -> MusicPage {
        self.player.browse(uri).await.unwrap()
    }
}

fn items(page: &MusicPage) -> Vec<&MusicItem> {
    page.sections.iter().flat_map(|s| &s.items).collect()
}

fn words(query: &str, kind: Option<MusicKind>) -> MusicTarget {
    MusicTarget::Search {
        query: query.into(),
        kind,
    }
}

#[tokio::test]
async fn everything_can_be_saved_and_taken_back() {
    let mut car = Car::new(|_| {});
    let before = car.player.music_status().library_rev;
    for kind in ["track", "album", "artist", "show", "playlist"] {
        let what = uri(kind, "x");
        for on in [true, false] {
            car.player.set_saved(&what, on).await.unwrap();
            assert_eq!(car.told(), [Some(on)], "{kind} {on}");
            let last = car.catalog.changes.lock().unwrap().last().cloned();
            assert_eq!(last, Some(format!("{what} {on}")));
        }
    }
    assert!(car.player.music_status().library_rev >= before + 10);
    assert!(car.player.set_saved("spotify:home", true).await.is_err());
    assert!(
        car.player
            .set_saved(&uri("episode", "1"), true)
            .await
            .is_err()
    );
    // A page that is open says it at once.
    let album = uri("album", "x");
    assert_eq!(car.page(&album).await.saved, Some(false));
    car.player.set_saved(&album, true).await.unwrap();
    assert_eq!(car.page(&album).await.saved, Some(true));
}

#[tokio::test]
async fn an_own_playlist_is_not_thrown_away_and_none_is_there_twice() {
    let car = Car::new(|_| {});
    let refused = car.player.set_saved(&mine(), false).await.unwrap_err();
    assert!(refused.message().contains("yours"));
    car.player
        .set_saved(&uri("playlist", "road"), true)
        .await
        .unwrap();
    assert!(car.catalog.changes.lock().unwrap().is_empty());
    assert_eq!(car.page(&uri("playlist", "road")).await.saved, Some(true));
}

#[tokio::test]
async fn what_spotify_refuses_is_said_once_and_goes_away() {
    let mut car = Car::new(|_| {});
    assert!(car.can().saves(MusicKind::Artist) && car.can().add_to_playlist);
    // A failure of the connection takes nothing away.
    car.catalog.down.store(true, Ordering::SeqCst);
    let artist = uri("artist", "Tom");
    let failed = car.player.set_saved(&artist, true).await.unwrap_err();
    assert_eq!(failed.kind(), "unavailable");
    assert_eq!(car.told(), [None], "nobody knows whether it came through");
    assert!(car.can().saves(MusicKind::Artist));

    car.catalog.down.store(false, Ordering::SeqCst);
    car.refuse("save");
    let refused = car.player.set_saved(&artist, true).await.unwrap_err();
    assert_eq!(refused.kind(), "not_supported");
    assert!(refused.message().contains("follow artists"));
    assert_eq!(car.told(), [Some(false)], "the old sign is back");
    assert!(!car.can().saves(MusicKind::Artist) && car.can().saves(MusicKind::Show));

    car.refuse("list");
    let song = uri("track", "s2");
    assert!(car.player.add_to_playlist(&mine(), &song).await.is_err());
    assert!(!car.can().add_to_playlist && car.can().remove_from_playlist);
    car.refuse("new");
    let new = car.player.add_to_playlist(NEW_LIST, &song).await;
    assert!(new.unwrap_err().message().contains("make playlists"));
    let page = car.page(MusicPage::ADD_TO).await;
    assert!(items(&page).iter().all(|item| item.uri != NEW_LIST));

    // Somebody else signs in: all of it is tried anew.
    *car.catalog.who.lock().unwrap() = "other".into();
    car.page(MusicPage::HOME).await;
    assert!(car.can().add_to_playlist && car.can().saves(MusicKind::Artist));
}

#[tokio::test]
async fn a_new_sign_in_tries_everything_again() {
    use carlink_core::apps::{SignInState, SpotifyStatus};
    let mut car = Car::new(|_| {});
    let (_stop, stop) = carlink_core::shutdown::ShutdownHandle::new();
    let follow = tokio::spawn(status::follow_sign_ins(car.player.clone(), stop));
    tokio::task::yield_now().await;
    let song = uri("track", "s1");
    for (states, back) in [
        (vec![SignInState::SignedIn], false),
        (vec![SignInState::InProgress, SignInState::SignedIn], true),
    ] {
        car.refuse("words");
        assert!(car.player.lyrics(&song).await.is_err());
        for connect_device in states {
            let status = SpotifyStatus {
                connect_device,
                ..SpotifyStatus::default()
            };
            car.player.events.publish(CoreEvent::Spotify(status));
        }
        while car.news.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(car.can().lyrics, back);
        let told = car.news.try_recv();
        assert_eq!(matches!(told, Ok(CoreEvent::MusicStatus(_))), back);
    }
    follow.abort();
}

#[tokio::test]
async fn songs_go_into_own_playlists_and_out_of_them() {
    let car = Car::new(|_| {});
    let page = car.page(MusicPage::ADD_TO).await;
    let shown: Vec<_> = items(&page).iter().map(|i| i.uri.clone()).collect();
    assert_eq!(shown, [NEW_LIST.to_string(), mine()], "only own ones");

    assert_eq!(items(&car.page(&mine()).await).len(), 1);
    let song = uri("track", "s2");
    let name = car.player.add_to_playlist(&mine(), &song).await.unwrap();
    assert_eq!(name, "The mine list");
    let page = car.page(&mine()).await;
    assert_eq!(items(&page).len(), 2, "the open page has it");
    // A second tap does not add it again.
    let again = car.player.add_to_playlist(&mine(), &song).await;
    assert!(again.unwrap_err().message().contains("already"));
    let uid = items(&page)[1].uid.clone();
    car.player
        .remove_from_playlist(&mine(), &song, uid.as_deref())
        .await
        .unwrap();
    assert_eq!(items(&car.page(&mine()).await).len(), 1);

    // Of an album only what is missing.
    let album = uri("album", "x");
    car.player.add_to_playlist(&mine(), &album).await.unwrap();
    assert_eq!(items(&car.page(&mine()).await).len(), 2);
    let other = uri("playlist", "road");
    for done in [
        car.player.add_to_playlist(&other, &song).await,
        car.player.remove_from_playlist(&other, &song, None).await,
    ] {
        assert_eq!(done.unwrap_err().kind(), "denied");
    }
    assert!(
        car.player
            .add_to_playlist(&mine(), &uri("artist", "Tom"))
            .await
            .is_err()
    );
    let name = car.player.add_to_playlist(NEW_LIST, &song).await.unwrap();
    assert_eq!(name, "My playlist 1");
    let changes = car.catalog.changes.lock().unwrap().clone();
    let new = format!("{} list", uri("playlist", "new"));
    assert_eq!(changes[changes.len() - 2..], ["new".to_string(), new]);
}

#[tokio::test]
async fn the_words_of_a_song_are_asked_for_and_not_kept() {
    // Made up for this test.
    let car = Car::new(|catalog| {
        let line = json!({"startTimeMs": "100", "words": "A made-up line"});
        catalog.words = Some(json!({"lyrics": {"syncType": "LINE_SYNCED",
            "lines": [line], "providerDisplayName": "Nobody"}}));
    });
    let song = uri("track", "s1");
    let words = car.player.lyrics(&song).await.unwrap();
    assert!(words.timed && words.uri == song);
    let none = car.player.lyrics(&uri("episode", "1")).await;
    assert_eq!(none.unwrap_err().kind(), "not_found");
    let car = Car::new(|_| {});
    let none = car.player.lyrics(&song).await;
    assert_eq!(none.unwrap_err().kind(), "not_found");
    assert!(car.can().lyrics, "another song may have some");
    car.refuse("words");
    assert!(car.player.lyrics(&song).await.is_err());
    assert!(!car.can().lyrics);
}

#[tokio::test]
async fn a_wish_plays_what_the_owner_has_of_that_name() {
    let car = Car::new(|_| {});
    let list = uri("playlist", "road");
    for wish in [
        words("the road list", None),
        words("road", Some(MusicKind::Playlist)),
        words("my playlist The Road List", Some(MusicKind::Playlist)),
    ] {
        car.player.play(wish).await.unwrap();
        assert_eq!(car.last_sent(), LocalCommand::Play(list.clone()));
    }
    car.player
        .play(words("liked songs", Some(MusicKind::Playlist)))
        .await
        .unwrap();
    assert_eq!(car.last_sent(), LocalCommand::Play(MusicPage::LIKED.into()));
    // Never any songs instead of a playlist that is not there.
    let sent = car.local.sent.lock().unwrap().len();
    for (kind, word) in [
        (MusicKind::Playlist, "playlist"),
        (MusicKind::Show, "podcast"),
        (MusicKind::Episode, "episode"),
    ] {
        let missing = car.player.play(words("nowhere", Some(kind))).await;
        let missing = missing.unwrap_err();
        assert_eq!(missing.kind(), "not_found");
        assert!(missing.message().contains(word));
    }
    assert_eq!(car.local.sent.lock().unwrap().len(), sent);
    // Two words of a list are no name of it: these are songs.
    car.player.play(words("road", None)).await.unwrap();
    let songs = LocalCommand::Play("spotify:search:road".into());
    assert_eq!(car.last_sent(), songs);

    let found = car.player.search("road", &[], 5).await.unwrap();
    assert_eq!(found[0].uri, list);
    assert!(found.iter().any(|item| item.kind == MusicKind::Track));
}

#[tokio::test]
async fn a_search_begins_with_the_kind_that_the_words_name() {
    let car = Car::new(|_| ());
    for (query, kind) in [
        ("wildflowers", MusicKind::Album),
        ("tom", MusicKind::Artist),
        ("song s1", MusicKind::Track),
    ] {
        let found = car.player.search(query, &[], 10).await.unwrap();
        assert_eq!(found[0].kind, kind, "{query}");
        assert!(found.iter().any(|item| item.kind == MusicKind::Track));
    }
}

#[tokio::test]
async fn a_queued_song_has_its_name_or_none() {
    let car = Car::new(|_| {});
    car.local.load(&uri("track", "s1"), true);
    let song = MusicTarget::Uri {
        uri: uri("track", "s2"),
    };
    let queued = car.player.queue(song.clone()).await.unwrap();
    assert_eq!(queued.title, "Song s2");
    // Without an answer in time there is no name, and never an address.
    let car = Car::new(|catalog| catalog.stuck = true);
    car.local.load(&uri("track", "s1"), true);
    tokio::time::pause();
    let queued = car.player.queue(song).await.unwrap();
    assert_eq!(queued.title, "");
    let album = MusicTarget::Uri {
        uri: uri("album", "x"),
    };
    let refused = car.player.queue(album).await.unwrap_err();
    assert_eq!(refused.message(), ONLY_SONGS);
}

#[tokio::test]
async fn a_player_that_connects_asks_for_no_sign_in() {
    let car = Car::new(|_| {});
    car.local.offline.store(true, Ordering::SeqCst);
    let page = car.player.browse(MusicPage::HOME).await.unwrap_err();
    assert_eq!(page.message(), NOT_CONNECTED);
    let state = crate::spotify_device::state_dir(&car.player.root);
    std::fs::create_dir_all(&state).unwrap();
    let file = crate::spotify_device::credentials_file(&state);
    std::fs::write(file, "{}").unwrap();
    let song = uri("track", "s1");
    for said in [
        car.player.browse(MusicPage::HOME).await.map(drop),
        car.player.search("road", &[], 5).await.map(drop),
        car.player.play(words("road", None)).await.map(drop),
        car.player.pause().await,
        car.player.next().await,
        car.player.set_liked(true).await,
        car.player.set_saved(&song, true).await,
        car.player.lyrics(&song).await.map(drop),
        car.player.radio(&song).await,
        car.player.add_to_playlist(&mine(), &song).await.map(drop),
    ] {
        assert_eq!(said.unwrap_err().message(), CONNECTING);
    }
    drop(car.dir);
}

#[tokio::test]
async fn a_podcast_goes_on_where_it_was_left() {
    let car = Car::new(|_| {});
    let show = uri("show", "talk");
    let episode = |n: u32| uri("episode", &n.to_string());
    let all = MusicTarget::Uri { uri: show.clone() };
    // The newest one, when none was heard.
    car.player.play(all.clone()).await.unwrap();
    let newest = LocalCommand::PlayIn {
        context: show.clone(),
        uri: episode(4),
    };
    assert_eq!(car.last_sent(), newest);
    car.local.load(&episode(2), true);
    car.local.state.lock().unwrap().moved(90_000, false);
    car.player.now_playing().await.unwrap();
    let left = LocalCommand::PlayFrom {
        context: Some(show.clone()),
        uri: episode(2),
        position_ms: 87_000,
    };
    car.player.play(all).await.unwrap();
    assert_eq!(car.last_sent(), left);
    let one = MusicTarget::InContext {
        context: show.clone(),
        uri: episode(2),
    };
    car.player.play(one).await.unwrap();
    assert_eq!(car.last_sent(), left);
    let page = car.page(&show).await;
    let heard: Vec<_> = items(&page).iter().map(|i| i.heard_ms).collect();
    assert_eq!(heard, [None, None, Some(90_000), None, None]);
}

#[tokio::test]
async fn the_songs_of_a_page_show_whether_they_are_liked() {
    let car = Car::new(|_| {});
    let page = car.page(MusicPage::LIKED).await;
    assert!(items(&page).iter().all(|i| i.saved == Some(true)));
    let album = uri("album", "x");
    let signs = |page: &MusicPage| items(page).iter().map(|i| i.saved).collect::<Vec<_>>();
    assert_eq!(signs(&car.page(&album).await), [Some(true), Some(true)]);
    // The page comes from the memory, the sign does not.
    let song = uri("track", "s1");
    car.player.set_saved(&song, false).await.unwrap();
    assert_eq!(signs(&car.page(&album).await), [Some(false), Some(true)]);
    let page = car.page(MusicPage::LIKED).await;
    assert_eq!(items(&page).len(), 1);
}

#[tokio::test]
async fn searches_are_told_and_can_be_forgotten() {
    let mut car = Car::new(|_| {});
    car.player.note_search("road songs").await;
    assert_eq!(car.player.searches().items, ["road songs"]);
    car.player.forget_search(None).await.unwrap();
    let mut counts = Vec::new();
    while let Ok(event) = car.news.try_recv() {
        if let CoreEvent::MusicSearches(searches) = event {
            counts.push(searches.items.len());
        }
    }
    assert_eq!(counts, [1, 0]);
}

#[tokio::test]
async fn the_radio_of_a_song_starts() {
    let car = Car::new(|_| {});
    assert!(car.can().radio);
    car.player.radio(&uri("track", "s1")).await.unwrap();
    assert_eq!(car.last_sent(), LocalCommand::Play(uri("playlist", "mix")));
}

#[tokio::test]
async fn every_difference_is_told_once() {
    let mut car = Car::new(|_| {});
    let now = |title: &str, playing, position_ms| {
        Some(NowPlaying {
            title: title.into(),
            playing,
            position_ms: Some(position_ms),
            ..NowPlaying::default()
        })
    };
    let mut told = |now: Option<NowPlaying>| {
        car.player.publish_news(now);
        let mut count = 0;
        while let Ok(event) = car.news.try_recv() {
            count += usize::from(matches!(event, CoreEvent::NowPlaying(_)));
        }
        count
    };
    assert_eq!(told(now("a", false, 0)), 0, "paused, and nobody heard it");
    assert_eq!(told(now("a", true, 0)), 1);
    assert_eq!(told(now("a", true, 5)), 1, "the time runs on");
    // The question before this one had no answer.
    assert_eq!(told(now("a", false, 9)), 1);
    assert_eq!(told(now("a", false, 9)), 0);
    assert_eq!(told(now("b", false, 0)), 1, "changed on the phone");
    assert_eq!(told(None), 1);
    assert_eq!(told(None), 0);
}

#[test]
fn an_empty_list_of_playlists_still_offers_a_new_one() {
    let car = Car::new(|_| {});
    let mut page = MusicPage::default();
    car.player.offer_new_list(&mut page);
    let MusicSection { items, .. } = &page.sections[0];
    assert_eq!(items[0].title, "New playlist");
}
