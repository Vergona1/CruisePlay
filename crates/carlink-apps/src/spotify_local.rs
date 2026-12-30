//! The player on the Pi itself, as [`crate::spotify::SpotifyPlayer`] uses it.
//!
//! The Web API needs its own client ID and sign-in. An owner who only tapped
//! the car in the Spotify app has neither, and still wants the buttons on the
//! car screen to work. This module holds the interface of the local player and
//! the state that its events build up; it knows nothing of librespot, so it is
//! tested in every build. `connect.rs` implements it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::apps::{NowPlaying, PickUp, RepeatMode};
use carlink_core::music::{DeviceKind, MusicDevice, SoundSettings};
use carlink_core::{ServiceError, ServiceResult};
use tokio::sync::watch;

use crate::spotify_likes::Likes;
use crate::spotify_pages::{Catalog, TrackRecord};

mod state;

#[cfg(feature = "librespot")]
pub(crate) use state::page_of;
pub use state::{Coast, Load, NextSong, Place, Playback, Trail, to_pick_up};

/// How long a player may take to start what it was asked for.
const START_WAIT: Duration = Duration::from_secs(8);

/// How often it is asked whether it started.
const START_POLL: Duration = Duration::from_millis(100);

/// What the local player can be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalCommand {
    /// Go on with the paused item.
    Resume,
    /// Pause.
    Pause,
    /// Next item.
    Next,
    /// Previous item, or back to the start of this one.
    Previous,
    /// Go to this position, ms.
    Seek(u32),
    /// Volume, percent.
    Volume(u8),
    /// Play a `spotify:` URI (an item, a list or a search).
    Play(String),
    /// Play a list from one of its songs on.
    PlayIn {
        /// The list.
        context: String,
        /// The song.
        uri: String,
    },
    /// Play an item from a position on: music of an earlier drive.
    PlayFrom {
        /// The list it was in, when it is known.
        context: Option<String>,
        /// The item.
        uri: String,
        /// Where in the item, ms.
        position_ms: u32,
    },
    /// Play a list in another way than the driver usually has it.
    PlayWith {
        /// The list.
        context: String,
        /// The song it starts at. Without one: the first, or any in random order.
        uri: Option<String>,
        /// Random order or not; `None`: as the driver has it.
        shuffle: Option<bool>,
        /// The songs in the order they are to play; empty: the list's own.
        order: Vec<String>,
    },
    /// Go on with music of an earlier drive, and with the driver's choices of it.
    PickUp(PickUp),
    /// Go to one of the next songs and play it.
    SkipTo {
        /// The song.
        uri: String,
        /// Tells two entries of it apart.
        uid: Option<String>,
    },
    /// Add a song to the queue.
    Queue(String),
    /// Take a song out of the queue, by its `uid`.
    RemoveQueued(String),
    /// Move a song of the queue.
    MoveQueued {
        /// Its `uid`.
        uid: String,
        /// The song it goes in front of; `None`: to the end of the queue.
        before: Option<String>,
    },
    /// Take all songs out of the queue.
    ClearQueue,
    /// Pause when this song is over, or not.
    StopAfterSong(bool),
    /// Random order on or off.
    Shuffle(bool),
    /// Repeat the list, the song or nothing.
    Repeat(RepeatMode),
    /// Take over what the account plays on another device.
    TakeOver,
}

impl LocalCommand {
    /// It changes what plays, or silences it.
    pub fn chooses_music(&self) -> bool {
        match self {
            Self::Pause
            | Self::Next
            | Self::Previous
            | Self::Play(_)
            | Self::PlayIn { .. }
            | Self::PlayFrom { .. }
            | Self::PlayWith { .. }
            | Self::PickUp(_)
            | Self::SkipTo { .. }
            | Self::TakeOver => true,
            Self::Resume
            | Self::Seek(_)
            | Self::Volume(_)
            | Self::Queue(_)
            | Self::RemoveQueued(_)
            | Self::MoveQueued { .. }
            | Self::ClearQueue
            | Self::StopAfterSong(_)
            | Self::Shuffle(_)
            | Self::Repeat(_) => false,
        }
    }
}

/// What the player did so far, to know what became of a command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Starts {
    /// Songs that were loaded and played.
    pub begun: u64,
    /// What could not be loaded.
    pub failed: u64,
    /// Commands of which [`LocalCommand::chooses_music`] is true.
    pub asked: u64,
}

/// What else is to be known of the player. It tells every change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalState {
    /// What plays next, the queue included.
    pub next: Vec<NextSong>,
    /// Grows whenever `next` is something else.
    pub next_rev: u64,
    /// The page of the list that plays.
    pub context_uri: Option<String>,
    /// It pauses when the song is over.
    pub stops_after_song: bool,
    /// How it sounds.
    pub sound: Option<SoundSettings>,
    /// Whether similar songs follow a list by what the account says. `None` until it is known.
    pub account_similar: Option<bool>,
    /// The devices of the account that can play, this one included.
    pub devices: Vec<MusicDevice>,
    /// It is connected to Spotify, and pages can be asked for.
    pub online: bool,
}

impl LocalState {
    /// Something else comes next. `false` when it is the same.
    pub fn comes_next(&mut self, next: Vec<NextSong>) -> bool {
        let news = self.next != next;
        if news {
            self.next = next;
            self.next_rev += 1;
        }
        news
    }
}

/// The Connect device in this process.
#[async_trait]
pub trait LocalPlayer: Send + Sync {
    /// `true` while it is signed in and connected to Spotify.
    fn online(&self) -> bool;
    /// What it has loaded; `None` while another device, or nothing, plays.
    fn now(&self) -> Option<NowPlaying>;
    /// Hands a command to the player and returns at once.
    fn send(&self, command: LocalCommand) -> ServiceResult<()>;
    /// It is silent and was told to play: a new connection takes the queue first. A pause
    /// now is heard, and nothing starts.
    fn is_starting(&self) -> bool {
        false
    }
    /// Whether it plays, for those who have to make room for it.
    fn playing(&self) -> watch::Receiver<bool>;
    /// Ends its connection and makes a new one. It is offline at once.
    fn restart(&self) {}
    /// Why nothing can play and what helps, when Spotify said that the account is not
    /// Premium.
    fn no_premium(&self) -> Option<&'static str> {
        None
    }
    /// Somebody wants music from such an account: asks Spotify once more. `Ok` when it is
    /// Premium now, and connected.
    async fn look_again(&self) -> ServiceResult<()> {
        Ok(())
    }
    /// Its connection for looking things up, while it is online.
    fn catalog(&self) -> Option<Arc<dyn Catalog>> {
        None
    }
    /// The list that is about to be started, to name it beside its songs.
    fn playing_list(&self, _list: Option<PlayedList>) {}
    /// Whether a song is liked; `None` when that is not known.
    fn liked(&self, _uri: &str, _liked: Option<bool>) {}
    /// Where a song that starts finds whether it is liked.
    fn attach_likes(&self, _likes: Arc<Likes>) {}
    /// The record of a song, for what the player's own events do not tell.
    fn learned(&self, _track: &TrackRecord) {}
    /// What another device of the same account plays, as Spotify last told.
    fn elsewhere(&self) -> Option<Elsewhere> {
        None
    }
    /// Loads this song, so that it can start at once. Nothing is heard of it.
    fn prepare(&self, _uri: &str) {}
    /// What plays without the internet.
    fn stock(&self) -> Stock {
        Stock::default()
    }
    /// What it did so far.
    fn starts(&self) -> Starts {
        Starts::default()
    }
    /// What else is to be known of it.
    fn state(&self) -> watch::Receiver<LocalState> {
        watch::channel(LocalState::default()).1
    }
    /// Where a step of this length in the song leads, ms. Steps in a row add up.
    fn step(&self, by_ms: i64) -> Option<u32> {
        let at = self.now()?.position_ms.unwrap_or(0);
        u32::try_from(at.saturating_add_signed(by_ms)).ok()
    }
    /// How fast episodes play, per cent.
    fn set_speed(&self, _percent: u16) {}
    /// How it sounds. What plays is not interrupted.
    fn set_sound(&self, _sound: SoundSettings) {}
    /// Lets another device of the account go on with the music. `Ok` once it has it,
    /// `NotSupported` when Spotify does not allow that.
    async fn hand_to(&self, _device: &str) -> ServiceResult<()> {
        Err(ServiceError::not_supported("This player cannot do that"))
    }
}

/// What a device is, by the name that Spotify has for its kind.
pub fn device_kind(name: &str) -> DeviceKind {
    match name {
        "AUTOMOBILE" | "CAR_THING" => DeviceKind::Car,
        "SMARTPHONE" => DeviceKind::Phone,
        "TABLET" => DeviceKind::Tablet,
        "COMPUTER" | "CHROMEBOOK" => DeviceKind::Computer,
        "SPEAKER" | "AVR" | "AUDIO_DONGLE" | "CAST_AUDIO" | "HOME_THING" => DeviceKind::Speaker,
        "TV" | "STB" | "CAST_VIDEO" | "GAME_CONSOLE" => DeviceKind::Tv,
        _ => DeviceKind::Other,
    }
}

/// What another device of the account plays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Elsewhere {
    /// The song or episode.
    pub uri: String,
    /// The list it is from.
    pub context_uri: Option<String>,
    /// It is not paused.
    pub playing: bool,
}

/// A song the player holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    /// `spotify:track:…`
    pub uri: String,
    /// Its name.
    pub title: String,
    /// It is there to its end.
    pub whole: bool,
}

/// The songs the player holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stock {
    /// The one that plays or is paused.
    pub playing: Option<Loaded>,
    /// The next ones, in their order.
    pub ahead: Vec<Loaded>,
    /// The connection is gone, and what was loaded is over.
    pub dry: bool,
    /// So long nothing sounds, because the song that is to play does not come.
    pub silent: Option<Duration>,
    /// So long nothing comes of what is to be loaded, whatever the connection says.
    pub failing: Option<Duration>,
}

impl Stock {
    /// Another song can follow without the internet.
    pub fn goes_on(&self) -> bool {
        self.ahead.iter().any(|song| song.whole)
    }

    /// This song is there to its end.
    pub fn has(&self, uri: &str) -> bool {
        let all = self.playing.iter().chain(&self.ahead);
        all.into_iter().any(|song| song.uri == uri && song.whole)
    }
}

/// A list that was started from the car.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayedList {
    /// Its page.
    pub uri: String,
    /// Its name.
    pub title: String,
    /// The songs known to be in it. Another song was started elsewhere.
    pub songs: Vec<String>,
}

/// Why nothing started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoStart {
    /// The player could not load it.
    Failed,
    /// Somebody wanted something else meanwhile.
    Overtaken,
    /// Nothing came in time.
    TimedOut,
}

/// Gives a command to the player and waits until music plays. After a command that loads
/// something that is only what was loaded since: it may be the song that played before.
async fn start(
    player: &dyn LocalPlayer,
    command: LocalCommand,
) -> ServiceResult<Result<NowPlaying, NoStart>> {
    let goes_on = matches!(command, LocalCommand::Resume | LocalCommand::TakeOver);
    let before = player.starts();
    player.send(command)?;
    let asked = player.starts().asked;
    let deadline = tokio::time::Instant::now() + START_WAIT;
    loop {
        let starts = player.starts();
        if (goes_on || starts.begun != before.begun)
            && let Some(now) = player.now().filter(|now| now.playing)
        {
            return Ok(Ok(now));
        }
        if starts.failed != before.failed {
            return Ok(Err(NoStart::Failed));
        }
        if starts.asked != asked {
            return Ok(Err(NoStart::Overtaken));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(Err(NoStart::TimedOut));
        }
        tokio::time::sleep(START_POLL).await;
    }
}

/// Starts what a play command names and returns what plays then.
pub async fn play(player: &dyn LocalPlayer, command: LocalCommand) -> ServiceResult<NowPlaying> {
    start(player, command).await?.map_err(|why| match why {
        NoStart::Failed => ServiceError::unavailable("Spotify could not start that"),
        NoStart::Overtaken => ServiceError::unavailable("Something else was wanted meanwhile"),
        NoStart::TimedOut => ServiceError::timeout("Spotify did not start that"),
    })
}

/// Goes on with the music: the loaded item, or what the account last played.
pub async fn resume(player: &dyn LocalPlayer) -> ServiceResult<()> {
    if player.now().is_some() {
        return player.send(LocalCommand::Resume);
    }
    let taken = start(player, LocalCommand::TakeOver).await?;
    taken.map(drop).map_err(|_| {
        ServiceError::unavailable("Nothing to continue: start music in the Spotify app")
    })
}

/// Goes on here with what another device plays. `Ok` once it plays.
pub async fn take_over(player: &dyn LocalPlayer) -> ServiceResult<()> {
    if player.now().is_some_and(|now| now.playing) {
        return Ok(());
    }
    let taken = start(player, LocalCommand::TakeOver).await?;
    taken
        .map(drop)
        .map_err(|_| ServiceError::unavailable("The music did not come over: try it again"))
}

/// Goes on with the music after a start of the car, and waits until it plays: a player
/// whose connection has died still takes the command.
pub async fn go_on(player: &dyn LocalPlayer) -> ServiceResult<()> {
    let command = match player.now() {
        Some(_) => LocalCommand::Resume,
        None => LocalCommand::TakeOver,
    };
    pick_up(player, command).await
}

/// Starts music of an earlier drive. `Denied` when Spotify answers and plays nothing.
pub async fn pick_up(player: &dyn LocalPlayer, command: LocalCommand) -> ServiceResult<()> {
    match start(player, command).await? {
        Ok(_) => return Ok(()),
        Err(NoStart::Overtaken) => {
            return Err(ServiceError::unavailable("Something else was wanted"));
        }
        Err(NoStart::Failed | NoStart::TimedOut) => {}
    }
    if answers(player).await {
        Err(ServiceError::denied("Spotify does not play that"))
    } else {
        Err(ServiceError::timeout("Spotify does not answer"))
    }
}

/// Whether Spotify answers a question right now.
async fn answers(player: &dyn LocalPlayer) -> bool {
    let Some(catalog) = player.catalog() else {
        return false;
    };
    let answer = tokio::time::timeout(START_WAIT, catalog.played()).await;
    matches!(answer, Ok(Ok(_) | Err(ServiceError::NotFound(_))))
}

/// The context that plays the results of a search.
pub fn search_uri(query: &str) -> String {
    let words: Vec<String> = query.split_whitespace().map(crate::uri::enc).collect();
    format!("spotify:search:{}", words.join("+"))
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    /// A player that does at once what it is told.
    pub(crate) struct FakeLocal {
        pub(crate) state: Mutex<Playback>,
        pub(crate) sent: Mutex<Vec<LocalCommand>>,
        /// `TakeOver`, `Resume` and `Play` have no effect.
        pub(crate) deaf: bool,
        pub(crate) offline: std::sync::atomic::AtomicBool,
        pub(crate) playing: watch::Sender<bool>,
        pub(crate) catalog: Option<Arc<dyn Catalog>>,
        pub(crate) stock: Mutex<Stock>,
        pub(crate) starts: Mutex<Starts>,
        pub(crate) more: watch::Sender<LocalState>,
        /// What comes of handing the music over.
        pub(crate) hands: ServiceResult<()>,
        /// What another device plays.
        pub(crate) there: Mutex<Option<Elsewhere>>,
        /// The account is not Premium, and what comes of asking again.
        pub(crate) no_premium: Mutex<Option<&'static str>>,
        pub(crate) looks: Mutex<Vec<ServiceResult<()>>>,
    }

    impl FakeLocal {
        pub(crate) fn new(deaf: bool) -> Self {
            Self {
                state: Mutex::default(),
                sent: Mutex::default(),
                deaf,
                offline: false.into(),
                playing: watch::channel(false).0,
                catalog: None,
                stock: Mutex::default(),
                starts: Mutex::default(),
                more: watch::Sender::default(),
                hands: Ok(()),
                there: Mutex::default(),
                no_premium: Mutex::default(),
                looks: Mutex::default(),
            }
        }

        pub(crate) fn load(&self, uri: &str, playing: bool) {
            let mut state = self.state.lock().unwrap();
            state.loaded(NowPlaying {
                source: carlink_core::apps::MediaSource::Spotify,
                title: format!("title of {uri}"),
                uri: Some(uri.into()),
                image_url: Some("https://i.scdn.co/image/x".into()),
                duration_ms: Some(200_000),
                ..NowPlaying::default()
            });
            state.moved(0, playing);
            drop(state);
            self.playing.send_replace(playing);
        }

        /// The song is the `of` one in the list, and this comes next.
        pub(crate) fn place(&self, place: Place, next: Vec<NextSong>) {
            let context_uri = place.context.clone();
            self.state.lock().unwrap().placed(place);
            self.more.send_modify(|state| {
                state.context_uri = context_uri;
                state.comes_next(next);
            });
        }

        fn starts_with(&self, load: Load) {
            let uri = load.queued.or(load.track).unwrap_or(load.context);
            self.starts.lock().unwrap().begun += 1;
            self.load(&uri, true);
            self.state.lock().unwrap().moved(load.position_ms, true);
        }
    }

    #[async_trait]
    impl LocalPlayer for FakeLocal {
        fn online(&self) -> bool {
            !self.offline.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn elsewhere(&self) -> Option<Elsewhere> {
            self.there.lock().unwrap().clone()
        }

        fn restart(&self) {
            self.offline
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.state.lock().unwrap().stopped();
        }

        fn no_premium(&self) -> Option<&'static str> {
            *self.no_premium.lock().unwrap()
        }

        async fn look_again(&self) -> ServiceResult<()> {
            let answer = self.looks.lock().unwrap().pop().expect("nobody asks");
            if answer.is_ok() {
                *self.no_premium.lock().unwrap() = None;
                self.offline
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
            answer
        }

        fn now(&self) -> Option<NowPlaying> {
            self.state.lock().unwrap().now()
        }

        fn send(&self, command: LocalCommand) -> ServiceResult<()> {
            self.sent.lock().unwrap().push(command.clone());
            let load = self.state.lock().unwrap().load(command.clone());
            if let Some(load) = load.filter(|_| !self.deaf) {
                self.starts_with(load);
            }
            match command {
                LocalCommand::Shuffle(on) => {
                    self.state.lock().unwrap().choose_shuffle(on);
                }
                LocalCommand::Repeat(mode) => {
                    self.state.lock().unwrap().choose_repeat(mode);
                }
                LocalCommand::StopAfterSong(on) => {
                    self.more.send_modify(|state| state.stops_after_song = on);
                }
                LocalCommand::TakeOver if !self.deaf => self.load("spotify:track:taken", true),
                LocalCommand::Pause => {
                    self.state.lock().unwrap().moved(0, false);
                }
                LocalCommand::Resume if !self.deaf => {
                    self.state.lock().unwrap().moved(0, true);
                }
                _ => {}
            }
            Ok(())
        }

        fn playing(&self) -> watch::Receiver<bool> {
            self.playing.subscribe()
        }

        fn catalog(&self) -> Option<Arc<dyn Catalog>> {
            self.catalog.clone().filter(|_| self.online())
        }

        fn playing_list(&self, list: Option<PlayedList>) {
            self.state.lock().unwrap().playing_list(list);
        }

        fn liked(&self, uri: &str, liked: Option<bool>) {
            self.state.lock().unwrap().liked(uri, liked);
        }

        fn attach_likes(&self, likes: Arc<Likes>) {
            self.state.lock().unwrap().attach_likes(likes);
        }

        fn learned(&self, track: &TrackRecord) {
            self.state.lock().unwrap().learned(track);
        }

        fn stock(&self) -> Stock {
            self.stock.lock().unwrap().clone()
        }

        fn starts(&self) -> Starts {
            *self.starts.lock().unwrap()
        }

        fn state(&self) -> watch::Receiver<LocalState> {
            self.more.subscribe()
        }

        fn step(&self, by_ms: i64) -> Option<u32> {
            self.state.lock().unwrap().step(by_ms)
        }

        fn set_speed(&self, percent: u16) {
            self.state.lock().unwrap().set_speed(percent);
        }

        fn set_sound(&self, sound: SoundSettings) {
            self.more.send_modify(|state| state.sound = Some(sound));
        }

        async fn hand_to(&self, _device: &str) -> ServiceResult<()> {
            self.hands.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeLocal;
    use super::*;

    #[test]
    fn searches_are_translated() {
        assert_eq!(
            search_uri("  never gonna/give "),
            "spotify:search:never+gonna%2Fgive"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn starting_waits_for_the_player_and_says_when_nothing_comes() {
        let fake = FakeLocal::new(false);
        let start = || LocalCommand::Play("spotify:track:a".into());
        let now = play(&fake, start()).await.unwrap();
        assert_eq!(now.uri.as_deref(), Some("spotify:track:a"));
        fake.send(LocalCommand::Pause).unwrap();
        resume(&fake).await.unwrap();
        assert_eq!(
            fake.sent.lock().unwrap().last(),
            Some(&LocalCommand::Resume)
        );

        let deaf = FakeLocal::new(true);
        assert!(play(&deaf, start()).await.is_err());
        assert!(resume(&deaf).await.is_err());
        assert_eq!(
            deaf.sent.lock().unwrap().last(),
            Some(&LocalCommand::TakeOver)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_song_again_counts_and_a_refusal_is_told_at_once() {
        let song = || LocalCommand::Play("spotify:track:a".into());
        let fake = FakeLocal::new(false);
        fake.load("spotify:track:a", true);
        let began = tokio::time::Instant::now();
        play(&fake, song()).await.unwrap();
        assert!(began.elapsed() < START_POLL, "it is there at once");

        // The old music goes on: that is no start.
        let deaf = Arc::new(FakeLocal::new(true));
        deaf.load("spotify:track:b", true);
        assert_eq!(play(&*deaf, song()).await.unwrap_err().kind(), "timeout");
        let after = |change: fn(&mut Starts)| {
            let player = Arc::clone(&deaf);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                change(&mut player.starts.lock().unwrap());
            })
        };
        for change in [(|s: &mut Starts| s.failed += 1) as fn(&mut Starts), |s| {
            s.asked += 1
        }] {
            let began = tokio::time::Instant::now();
            let changed = after(change);
            let end = play(&*deaf, song()).await.unwrap_err();
            assert_eq!(end.kind(), "unavailable");
            assert!(
                began.elapsed() < Duration::from_secs(2),
                "nobody waits for it"
            );
            changed.await.unwrap();
        }
    }

    #[test]
    fn devices_have_a_kind() {
        assert_eq!(device_kind("AUTOMOBILE"), DeviceKind::Car);
        assert_eq!(device_kind("SMARTPHONE"), DeviceKind::Phone);
        assert_eq!(device_kind("CAST_VIDEO"), DeviceKind::Tv);
        assert_eq!(device_kind("fridge"), DeviceKind::Other);
    }

    #[tokio::test(start_paused = true)]
    async fn music_of_the_last_drive_counts_only_once_it_plays() {
        use crate::spotify_pages::fake::FakeCatalog;
        let from = || LocalCommand::PlayFrom {
            context: None,
            uri: "spotify:track:a".into(),
            position_ms: 5_000,
        };
        // The song is still loaded, and the connection is dead.
        let mut dead = FakeLocal::new(true);
        dead.load("spotify:track:a", false);
        assert_eq!(go_on(&dead).await.unwrap_err().kind(), "timeout");
        let told = dead.sent.lock().unwrap().last().cloned();
        assert_eq!(told, Some(LocalCommand::Resume));
        assert_eq!(pick_up(&dead, from()).await.unwrap_err().kind(), "timeout");
        // Spotify answers and does not play it.
        dead.catalog = Some(Arc::new(FakeCatalog::default()));
        assert_eq!(pick_up(&dead, from()).await.unwrap_err().kind(), "denied");

        let good = FakeLocal::new(false);
        go_on(&good).await.unwrap();
        good.send(LocalCommand::Pause).unwrap();
        go_on(&good).await.unwrap();
        pick_up(&good, from()).await.unwrap();
        assert!(good.now().unwrap().playing);
    }
}
