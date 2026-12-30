//! The music of the demo: a made-up player with its queue, lists, devices and words. All
//! names are invented.

use std::collections::HashMap;

use carlink_core::apps::{MediaSource, MusicKind, RepeatMode, SeekTo};
use carlink_core::ipc::MusicCommand;
use carlink_core::music::{
    DeviceKind, LyricLine, Lyrics, MusicAbilities, MusicDevice, MusicOrigin, MusicSearches,
    MusicSort, MusicStatus, PageRequest, SleepLeft, SleepTimer, SoundSettings,
};
use carlink_core::{
    MusicItem, MusicPage, MusicSection, MusicTarget, NowPlaying, ShellEvent, ToastLevel,
};

/// Title and artist of the songs. A long list goes on with numbers.
const SONGS: [(&str, &str); 9] = [
    ("Open Road", "Demo Artist"),
    ("Long Drive Home", "Demo Artist"),
    ("Morning Radio", "Sample Band"),
    (
        "The Long Way Home Through the Hill Country",
        "Sample Band and the Travelling Orchestra",
    ),
    ("Gravel", "Demo Artist"),
    ("Halfway There", "Demo Artist"),
    ("Porch Light", "Sample Band"),
    ("Mile Marker", "Demo Artist"),
    ("Undertow", "Sample Band"),
];
/// Names of albums and lists.
const ALBUMS: [&str; 12] = [
    "Low Tide",
    "Paper Maps",
    "Night Shift",
    "Blue Ridge",
    "Slow Rivers",
    "Weather Station",
    "Copper Sky",
    "Late Lights",
    "Two Lanes",
    "Salt Flats",
    "River Mile",
    "Old Radio",
];
/// Length of the long lists.
const MANY: usize = 214;
const EPISODES: usize = 124;
/// Minutes of the episodes, the newest first.
const MINUTES: [u64; 7] = [41, 42, 50, 44, 38, 52, 47];
const NEW_PLAYLIST: &str = "spotify:new-playlist";
const SORTS: [MusicSort; 4] = [
    MusicSort::Own,
    MusicSort::Title,
    MusicSort::Artist,
    MusicSort::Added,
];

/// The made-up player.
#[derive(Debug)]
pub(super) struct Music {
    status: MusicStatus,
    chosen: SoundSettings,
    now: MusicItem,
    context: (String, String),
    pub(super) playing: bool,
    position_ms: u64,
    speed: u16,
    volume: u8,
    shuffle: bool,
    repeat: RepeatMode,
    device: usize,
    queue: Vec<MusicItem>,
    queued: usize,
    searches: MusicSearches,
    /// What was saved or taken back since the start.
    saved: HashMap<String, bool>,
    /// Songs that were taken out of the own playlist.
    removed: Vec<String>,
}

/// What it can do, for the demo and for pictures.
fn abilities() -> MusicAbilities {
    MusicAbilities {
        up_next: true,
        edit_queue: true,
        save: vec![
            MusicKind::Track,
            MusicKind::Album,
            MusicKind::Playlist,
            MusicKind::Artist,
            MusicKind::Show,
        ],
        add_to_playlist: true,
        remove_from_playlist: true,
        radio: true,
        lyrics: true,
        devices: true,
        speed: true,
        sleep: true,
    }
}

pub(super) const fn sound() -> SoundSettings {
    SoundSettings {
        quality_kbps: 320,
        same_loudness: false,
        similar_songs: Some(true),
    }
}

impl Music {
    pub(super) fn new() -> Self {
        let words = ["slow rivers", "porch light", "road trip", "demo artist"];
        let mut music = Self {
            status: MusicStatus {
                can: abilities(),
                sleep: None,
                sound: Some(sound()),
                next_rev: 0,
                library_rev: 0,
                online: Some(true),
            },
            chosen: sound(),
            now: song(0),
            context: ("Liked Songs".into(), MusicPage::LIKED.into()),
            playing: false,
            position_ms: 42_000,
            speed: 120,
            volume: 40,
            shuffle: false,
            repeat: RepeatMode::Off,
            device: 0,
            queue: Vec::new(),
            queued: 0,
            searches: MusicSearches {
                items: words.map(str::to_owned).to_vec(),
            },
            saved: HashMap::new(),
            removed: Vec::new(),
        };
        music.enqueue(song(5));
        music.enqueue(song(6));
        music
    }

    /// What it tells at the start.
    pub(super) fn hello(&self) -> [ShellEvent; 2] {
        [
            ShellEvent::MusicStatus(self.status.clone()),
            ShellEvent::MusicSearches(self.searches.clone()),
        ]
    }

    /// A second went by. `true` when the player says where it is.
    pub(super) fn second(&mut self, second: u64) -> bool {
        if self.playing {
            self.position_ms = self.position_ms.saturating_add(1000);
        }
        self.playing && second.is_multiple_of(5)
    }

    pub(super) fn now_playing(&self, unix_ms: u64) -> NowPlaying {
        let item = &self.now;
        let episode = item.kind == MusicKind::Episode;
        let song = |on| (!episode).then_some(on);
        NowPlaying {
            source: MediaSource::Spotify,
            title: item.title.clone(),
            artist: item.subtitle.clone(),
            album: Some(
                if episode {
                    "Demo podcast"
                } else {
                    "Demo Album"
                }
                .into(),
            ),
            uri: Some(item.uri.clone()),
            artist_uri: item.artist_uri.clone(),
            album_uri: item.album_uri.clone(),
            shuffle: Some(self.shuffle),
            repeat: Some(self.repeat),
            context_title: Some(self.context.0.clone()),
            context_uri: Some(self.context.1.clone()),
            image_url: item.image_url.clone(),
            duration_ms: Some(if episode { 2_520_000 } else { 215_000 }),
            position_ms: Some(self.position_ms),
            playing: self.playing,
            device: (self.device > 0).then(|| self.devices()[self.device].name.clone()),
            out_of_reach: self.device > 0,
            volume_pct: Some(self.volume),
            liked: song(self.is_saved(&item.uri).unwrap_or(item.saved == Some(true))),
            origin: Some(MusicOrigin::List),
            after_uri: None,
            speed_pct: episode.then_some(self.speed),
            updated_unix_ms: unix_ms,
        }
    }

    fn is_saved(&self, uri: &str) -> Option<bool> {
        self.saved.get(uri).copied()
    }

    /// The devices of a made-up account.
    fn devices(&self) -> Vec<MusicDevice> {
        use DeviceKind::{Car, Computer, Phone, Speaker};
        [
            ("Demo car", Car),
            ("Demo iPhone", Phone),
            ("Kitchen", Speaker),
            ("Office", Computer),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, kind))| MusicDevice {
            id: format!("demo{i}"),
            name: name.into(),
            kind,
            active: i == self.device,
            here: i == 0,
        })
        .collect()
    }

    fn enqueue(&mut self, item: MusicItem) {
        self.queued += 1;
        let uid = Some(format!("queued{}", self.queued));
        self.queue.push(MusicItem { uid, ..item });
    }

    fn start(&mut self, item: MusicItem) {
        self.position_ms = item.heard_ms.unwrap_or(0);
        self.now = item;
        self.playing = true;
        let sound = self.status.sound.get_or_insert_with(sound);
        // The quality counts from the next song on.
        sound.quality_kbps = self.chosen.quality_kbps;
    }

    /// The songs after the one of now, as the list has them.
    fn next(&self, count: usize) -> Vec<MusicItem> {
        let at = number(&self.now.uri).unwrap_or(0);
        (at + 1..=at + count).map(|n| song(n % MANY)).collect()
    }

    /// The sound was set.
    pub(super) fn set_sound(&mut self, chosen: SoundSettings) -> ShellEvent {
        self.chosen = chosen;
        if let Some(sound) = &mut self.status.sound {
            sound.same_loudness = chosen.same_loudness;
            sound.similar_songs = chosen.similar_songs;
        }
        ShellEvent::MusicStatus(self.status.clone())
    }

    /// Carries out a command and says what the daemon would say.
    pub(super) fn handle(&mut self, command: MusicCommand, unix_ms: u64) -> Vec<ShellEvent> {
        let mut said = Vec::new();
        let before = self.status.clone();
        let mut played = true;
        match command {
            MusicCommand::Play { target, options } => {
                self.shuffle = options.shuffle.unwrap_or(self.shuffle);
                let (uri, context) = match target {
                    MusicTarget::Uri { uri } => (uri, None),
                    MusicTarget::InContext { context, uri } => (uri, Some(context)),
                    MusicTarget::Search { query, .. } => (query, None),
                };
                let list = context.or_else(|| match kind(&uri) {
                    Some(MusicKind::Episode) => Some("spotify:show:demo".into()),
                    Some(_) => None,
                    None => Some(uri.clone()),
                });
                if let Some(list) = list {
                    self.context = (self.page(&list).title, list);
                }
                let first = self.first_of(&uri);
                self.start(first);
                self.status.next_rev += 1;
            }
            MusicCommand::Radio { uri } => {
                let of = self.first_of(&uri).title;
                self.context = (format!("{of} radio"), "spotify:playlist:radio".into());
                let next = number(&self.now.uri).unwrap_or(0) + 3;
                self.start(song(next % MANY));
                self.status.next_rev += 1;
            }
            MusicCommand::SkipTo { uri, uid } => {
                if let Some(at) = self.queue.iter().position(|i| i.uid == uid) {
                    let item = self.queue.drain(..=at).next_back();
                    self.start(item.unwrap_or_else(|| song(0)));
                } else {
                    let item = self.first_of(&uri);
                    self.start(item);
                }
                self.status.next_rev += 1;
            }
            MusicCommand::Next => {
                let item = match self.queue.is_empty() {
                    true => self.next(1).remove(0),
                    false => self.queue.remove(0),
                };
                self.start(item);
                self.status.next_rev += 1;
            }
            MusicCommand::Previous => {
                let at = number(&self.now.uri).unwrap_or(0);
                self.start(song((at + MANY - 1) % MANY));
                self.status.next_rev += 1;
            }
            MusicCommand::Pause => self.playing = false,
            MusicCommand::Resume => self.playing = true,
            MusicCommand::Seek { to } => {
                self.position_ms = match to {
                    SeekTo::Absolute { seconds } => (seconds.max(0.0) * 1000.0) as u64,
                    SeekTo::Relative { seconds } => {
                        let delta = (seconds * 1000.0) as i64;
                        (self.position_ms as i64 + delta).max(0) as u64
                    }
                };
            }
            MusicCommand::SetVolume { percent } => self.volume = percent.min(100),
            MusicCommand::SetShuffle { on } => self.shuffle = on,
            MusicCommand::SetRepeat { mode } => self.repeat = mode,
            MusicCommand::SetSpeed { percent } => self.speed = percent,
            MusicCommand::SetLiked { liked } => {
                self.saved.insert(self.now.uri.clone(), liked);
            }
            MusicCommand::TakeOver => {
                (self.device, self.playing) = (0, true);
                said.push(self.devices_event());
            }
            MusicCommand::PlayOn { device } => {
                let place = self.devices().iter().position(|d| d.id == device);
                self.device = place.unwrap_or(0);
                said.push(self.devices_event());
            }
            other => {
                played = false;
                self.pages(other, &mut said);
            }
        }
        if self.status != before {
            said.insert(0, ShellEvent::MusicStatus(self.status.clone()));
        }
        if played {
            let now = Some(self.now_playing(unix_ms));
            said.insert(0, ShellEvent::NowPlaying { now });
        }
        said
    }

    fn devices_event(&self) -> ShellEvent {
        ShellEvent::MusicDevices {
            items: self.devices(),
        }
    }

    /// The commands that change nothing of what plays now.
    fn pages(&mut self, command: MusicCommand, said: &mut Vec<ShellEvent>) {
        let toast = |text: String| ShellEvent::Toast {
            level: ToastLevel::Info,
            text,
        };
        match command {
            MusicCommand::Search { request_id, query } => {
                // The demo has a fixed catalogue; every search returns it.
                let mut items: Vec<MusicItem> = (0..6).map(song).collect();
                items.extend(shelf(MusicKind::Artist, 4));
                items.extend(shelf(MusicKind::Album, 6));
                self.mark(&mut items);
                let result = Ok(items);
                said.push(ShellEvent::MusicResults { request_id, result });
                self.searches.items.retain(|words| *words != query);
                self.searches.items.insert(0, query);
                self.searches.items.truncate(MusicSearches::MAX);
                said.push(ShellEvent::MusicSearches(self.searches.clone()));
            }
            MusicCommand::ForgetSearch { query } => {
                let stays = |words: &String| query.as_ref().is_some_and(|gone| gone != words);
                self.searches.items.retain(stays);
                said.push(ShellEvent::MusicSearches(self.searches.clone()));
            }
            MusicCommand::Browse { request_id, page } => {
                let result = Ok(Box::new(self.part(&page)));
                said.push(ShellEvent::MusicPage { request_id, result });
            }
            MusicCommand::Queue { target } => {
                if let MusicTarget::Uri { uri } = target {
                    let item = self.first_of(&uri);
                    self.enqueue(item);
                    self.status.next_rev += 1;
                }
                said.push(toast("Added to queue".into()));
            }
            MusicCommand::RemoveQueued { uid } => {
                self.queue.retain(|item| item.uid.as_ref() != Some(&uid));
                self.status.next_rev += 1;
            }
            MusicCommand::MoveQueued { uid, before } => {
                let place = |queue: &[MusicItem], uid: &String| {
                    queue.iter().position(|item| item.uid.as_ref() == Some(uid))
                };
                if let Some(from) = place(&self.queue, &uid) {
                    let item = self.queue.remove(from);
                    let to = before.and_then(|before| place(&self.queue, &before));
                    self.queue.insert(to.unwrap_or(self.queue.len()), item);
                }
                self.status.next_rev += 1;
            }
            MusicCommand::ClearQueue => {
                self.queue.clear();
                self.status.next_rev += 1;
            }
            MusicCommand::QueueAgain { uris } => {
                for uri in uris {
                    let item = self.first_of(&uri);
                    self.enqueue(item);
                }
                self.status.next_rev += 1;
            }
            MusicCommand::SetSaved { uri, on } => {
                self.saved.insert(uri.clone(), on);
                let saved = Some(on);
                said.push(ShellEvent::MusicSaved { uri, saved });
            }
            MusicCommand::AddToPlaylist { playlist, .. } => {
                let name = match playlist.as_str() {
                    NEW_PLAYLIST => "New playlist".to_owned(),
                    list => self.page(list).title,
                };
                said.push(toast(format!("Added to {name}")));
                self.status.library_rev += 1;
            }
            MusicCommand::RemoveFromPlaylist { playlist, uid, .. } => {
                self.removed.extend(uid);
                let name = self.page(&playlist).title;
                said.push(toast(format!("Removed from {name}")));
                self.status.library_rev += 1;
            }
            MusicCommand::Lyrics { request_id, uri } => {
                let result = Ok(lyrics(&uri));
                said.push(ShellEvent::Lyrics { request_id, result });
            }
            MusicCommand::Devices => said.push(self.devices_event()),
            MusicCommand::SetSleep { timer } => {
                self.status.sleep = timer.map(|timer| match timer {
                    SleepTimer::After { minutes } => SleepLeft::After {
                        seconds: u32::from(minutes) * 60,
                    },
                    SleepTimer::EndOfItem => SleepLeft::EndOfItem,
                });
            }
            MusicCommand::Picture { url } => {
                let data = if url.starts_with(carlink_core::contact_photo::PREFIX) {
                    super::photos::file(&url)
                } else {
                    Some(cover(&url))
                };
                said.push(ShellEvent::Picture { url, data });
            }
            _ => {}
        }
    }

    /// What plays when `uri` is played.
    fn first_of(&self, uri: &str) -> MusicItem {
        match kind(uri) {
            Some(MusicKind::Episode) => episode(number(uri).unwrap_or(0) % EPISODES),
            Some(_) => song(number(uri).unwrap_or(0) % MANY),
            None if uri.starts_with("spotify:show:") => episode(0),
            None => song(1),
        }
    }

    /// Items with what was saved since the start.
    fn mark(&self, items: &mut [MusicItem]) {
        for item in items {
            item.saved = self.is_saved(&item.uri).or(item.saved);
        }
    }

    /// The part of a page that was asked for.
    fn part(&self, request: &PageRequest) -> MusicPage {
        let mut page = self.page(&request.uri);
        if let Some(saved) = self.is_saved(&page.uri) {
            page.saved = Some(saved);
        }
        let from = request.from as usize;
        let words = request.find.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&words);
        for section in &mut page.sections {
            self.mark(&mut section.items);
            let items = &mut section.items;
            items.retain(|i| has(&i.title) || i.subtitle.as_deref().is_some_and(has));
            match request.sort {
                MusicSort::Own => {}
                MusicSort::Title => items.sort_by_key(|i| i.title.to_lowercase()),
                MusicSort::Artist => items.sort_by_key(|i| i.subtitle.clone()),
                MusicSort::Added if page.uri == MusicPage::LIBRARY => {}
                MusicSort::Added => items.reverse(),
            }
        }
        if page.total.is_some() {
            page.total = page.sections.first().map(|s| s.items.len() as u32);
            for section in &mut page.sections {
                let part = section.items.iter().skip(from).take(MusicPage::PART);
                section.items = part.cloned().collect();
            }
        }
        page.sections.retain(|section| !section.items.is_empty());
        (page.from, page.sort) = (request.from, request.sort);
        page
    }

    fn page(&self, uri: &str) -> MusicPage {
        let page = |title: &str, subtitle: &str, sections| MusicPage {
            uri: uri.into(),
            title: title.into(),
            subtitle: Some(subtitle.into()),
            image_url: Some("demo:2".into()),
            play_uri: Some(uri.into()),
            sections,
            ..MusicPage::default()
        };
        let place = |title: &str, sections| MusicPage {
            image_url: None,
            play_uri: None,
            ..page(title, "", sections)
        };
        let songs = |count: usize| (0..count).map(song).collect::<Vec<_>>();
        match uri {
            MusicPage::HOME => {
                let mut mixes = shelf(MusicKind::Playlist, 6);
                for (i, mix) in mixes.iter_mut().enumerate() {
                    mix.title = format!("Daily Mix {}", i + 1);
                    mix.subtitle = Some("Made for you".into());
                }
                let own = own_lists();
                place(
                    "Home",
                    vec![
                        section("", own[..4].to_vec()),
                        section("Made for you", mixes),
                        section("Your playlists", own),
                        section("Recently played", shelf(MusicKind::Album, 8)),
                    ],
                )
            }
            MusicPage::LIBRARY => MusicPage {
                sorts: SORTS.to_vec(),
                ..place(
                    "Your Library",
                    vec![
                        section("Playlists", own_lists()),
                        section("Artists", shelf(MusicKind::Artist, 6)),
                        section("Albums", shelf(MusicKind::Album, 12)),
                        section("Podcasts", shelf(MusicKind::Show, 3)),
                    ],
                )
            },
            MusicPage::RECENTS => place("Recents", vec![section("", recents())]),
            MusicPage::ADD_TO => {
                let new = MusicItem {
                    kind: MusicKind::Playlist,
                    uri: NEW_PLAYLIST.into(),
                    title: "New playlist".into(),
                    ..MusicItem::default()
                };
                let counts = [24, 31, 8, 112, 57, 19, 40, 66, 12, 90];
                let lists = own_lists().into_iter().skip(1).zip(counts);
                let lists = lists.map(|(list, count)| MusicItem {
                    subtitle: Some(format!("{count} songs")),
                    ..list
                });
                let all = std::iter::once(new).chain(lists).collect();
                place("Add to playlist", vec![section("", all)])
            }
            MusicPage::QUEUE => {
                let list = format!("Next from {}", self.context.0);
                let from = |origin, title: &str, items| MusicSection {
                    origin: Some(origin),
                    ..section(title, items)
                };
                let sections = vec![
                    from(MusicOrigin::Queue, "Your queue", self.queue.clone()),
                    from(MusicOrigin::List, &list, self.next(24)),
                ];
                MusicPage {
                    subtitle: Some(self.context.0.clone()),
                    ..place("Up next", sections)
                }
            }
            MusicPage::LIKED => MusicPage {
                total: Some(MANY as u32),
                sorts: SORTS.to_vec(),
                ..page("Liked Songs", "214 songs", vec![section("", songs(MANY))])
            },
            _ if uri.starts_with("spotify:show:") => {
                let episodes = section("Episodes", (0..EPISODES).map(episode).collect());
                MusicPage {
                    image_url: Some("demo:7".into()),
                    saved: Some(true),
                    total: Some(EPISODES as u32),
                    ..page("Demo podcast", "124 episodes", vec![episodes])
                }
            }
            _ if uri.starts_with("spotify:artist:") => MusicPage {
                radio: true,
                saved: Some(false),
                ..page(
                    "Demo Artist",
                    "Artist",
                    vec![
                        section("Popular", songs(5)),
                        section("Albums", shelf(MusicKind::Album, 6)),
                        section("Fans also like", shelf(MusicKind::Artist, 6)),
                    ],
                )
            },
            _ if uri.starts_with("spotify:album:") => {
                let mut songs = songs(9);
                // One that is not offered any more.
                (songs[4].gone, songs[4].uri) = (true, "spotify:track:demo204".into());
                for song in &mut songs {
                    song.album_uri = None;
                }
                MusicPage {
                    image_url: Some("demo:1".into()),
                    artist_uri: Some("spotify:artist:demo".into()),
                    saved: Some(true),
                    total: Some(9),
                    ..page("Demo Album", "Demo Artist, 2026", vec![section("", songs)])
                }
            }
            // A list of somebody else.
            "spotify:playlist:found" => MusicPage {
                image_url: Some("demo:3".into()),
                saved: Some(true),
                total: Some(MANY as u32),
                sorts: SORTS.to_vec(),
                ..page("Road trip", "214 songs", vec![section("", songs(MANY))])
            },
            _ => {
                let mut songs = songs(24);
                let gone = |uid: &Option<String>| {
                    uid.as_ref().is_some_and(|uid| self.removed.contains(uid))
                };
                songs.retain(|song| !gone(&song.uid));
                let title = own_lists().into_iter().find(|list| list.uri == uri);
                let title = title.map_or("Demo playlist".to_owned(), |list| list.title);
                MusicPage {
                    image_url: Some("demo:3".into()),
                    editable: true,
                    total: Some(24),
                    sorts: SORTS.to_vec(),
                    ..page(&title, "24 songs", vec![section("", songs)])
                }
            }
        }
    }
}

/// Only what can be played by itself.
fn kind(uri: &str) -> Option<MusicKind> {
    match uri.split(':').nth(1) {
        Some("track") => Some(MusicKind::Track),
        Some("episode") => Some(MusicKind::Episode),
        _ => None,
    }
}

/// The number at the end of a made-up name.
fn number(uri: &str) -> Option<usize> {
    let start = uri.rfind(|c: char| !c.is_ascii_digit())? + 1;
    uri[start..].parse().ok()
}

fn section(title: &str, items: Vec<MusicItem>) -> MusicSection {
    MusicSection {
        title: title.into(),
        items,
        ..MusicSection::default()
    }
}

fn song(n: usize) -> MusicItem {
    let (title, artist) = SONGS[n % SONGS.len()];
    MusicItem {
        kind: MusicKind::Track,
        uri: format!("spotify:track:demo{n}"),
        title: match n < SONGS.len() {
            true => title.into(),
            false => format!("Track {}", n + 1),
        },
        subtitle: Some(artist.into()),
        duration_ms: Some(171_000 + (n % SONGS.len()) as u64 * 13_000),
        image_url: Some(format!("demo:{n}")),
        artist_uri: Some("spotify:artist:demo".into()),
        album_uri: Some("spotify:album:demo".into()),
        uid: Some(format!("demo{n}")),
        saved: Some(n.is_multiple_of(2)),
        explicit: n % 9 == 2,
        number: Some(n as u32 + 1),
        ..MusicItem::default()
    }
}

/// An episode of the made-up podcast: one was begun, one was heard.
fn episode(n: usize) -> MusicItem {
    let ms = MINUTES[n % MINUTES.len()] * 60_000;
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 19);
    let day = day.and_then(|day| day.checked_sub_days(chrono::Days::new(7 * n as u64)));
    MusicItem {
        kind: MusicKind::Episode,
        uri: format!("spotify:episode:demo{n}"),
        title: format!("Episode {}: a made-up talk", EPISODES - n),
        subtitle: Some("Demo podcast".into()),
        duration_ms: Some(ms),
        image_url: Some("demo:7".into()),
        album_uri: Some("spotify:show:demo".into()),
        released: day.map(|day| day.to_string()),
        heard_ms: (n == 1).then_some(1_800_000),
        finished: n == 2,
        ..MusicItem::default()
    }
}

fn shelf(kind: MusicKind, count: usize) -> Vec<MusicItem> {
    let (word, below) = match kind {
        MusicKind::Artist => ("artist", None),
        MusicKind::Playlist => ("playlist", None),
        MusicKind::Show => ("show", Some("Demo Studio")),
        _ => ("album", Some("Demo Artist")),
    };
    (0..count)
        .map(|i| MusicItem {
            kind,
            uri: format!("spotify:{word}:demo{i}"),
            title: ALBUMS[(i + word.len()) % ALBUMS.len()].into(),
            subtitle: below.map(str::to_owned),
            image_url: Some(format!("demo:{}", i * 5 + word.len())),
            ..MusicItem::default()
        })
        .collect()
}

/// The songs one likes, and the own playlists.
fn own_lists() -> Vec<MusicItem> {
    let list = |uri: &str, title: &str, below: &str, picture: Option<usize>| MusicItem {
        kind: MusicKind::Playlist,
        uri: uri.into(),
        title: title.into(),
        subtitle: Some(below.into()),
        image_url: picture.map(|n| format!("demo:{n}")),
        ..MusicItem::default()
    };
    let mut all = vec![
        list(MusicPage::LIKED, "Liked Songs", "214 songs", None),
        list("spotify:playlist:demo", "Road trip", "By you", Some(1)),
    ];
    all.extend(ALBUMS[..8].iter().enumerate().map(|(i, title)| {
        let by = if i % 2 == 0 { "By you" } else { "Demo Artist" };
        let uri = format!("spotify:playlist:demo{}", i + 2);
        list(&uri, title, by, Some(i + 2))
    }));
    all
}

/// What was played last, of every kind.
fn recents() -> Vec<MusicItem> {
    use MusicKind::{Album, Artist, Playlist, Show};
    let kinds = [Album, Playlist, Artist, Album, Show, Playlist];
    ALBUMS
        .iter()
        .enumerate()
        .map(|(i, title)| MusicItem {
            title: (*title).into(),
            image_url: Some(format!("demo:{i}")),
            ..shelf(kinds[i % kinds.len()], i + 1).remove(i)
        })
        .collect()
}

/// Made-up words of a song that does not exist, a line every four seconds.
fn lyrics(uri: &str) -> Lyrics {
    const WORDS: [&str; 8] = [
        "This is the first line of a demo",
        "The second one is a little longer",
        "Here is a short one",
        "",
        "Line five stands after a pause",
        "Nobody ever sang line number six",
        "The seventh runs on until it needs a second row on the screen, and then some more",
        "Then comes the last line",
    ];
    let lines = (0..48).map(|i| LyricLine {
        at_ms: Some(24_000 + i as u64 * 4_000),
        text: WORDS[i % WORDS.len()].into(),
    });
    Lyrics {
        uri: uri.into(),
        lines: lines.collect(),
        timed: true,
        provider: Some("the demo".into()),
    }
}

/// A cover of our own, drawn from the number at the end of `url`.
fn cover(url: &str) -> String {
    use base64::Engine as _;
    let n: f32 = url
        .rsplit(':')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0.0);
    let wave = |phase: f32| 0.5 + 0.5 * (n * 1.7 + phase).sin();
    let sky = [wave(0.0), wave(2.1), wave(4.2)];
    let land = [wave(3.0), wave(5.1), wave(1.2)];
    let size = 240_u32;
    let picture = image::RgbImage::from_fn(size, size, |x, y| {
        let (u, v) = (x as f32 / size as f32, y as f32 / size as f32);
        let sun = (u - 0.3 - 0.4 * wave(1.0)).hypot(v - 0.34) < 0.13 + 0.08 * wave(2.0);
        let hill = v > 0.62 + 0.13 * (u * (4.0 + n % 4.0) + n).sin();
        let near = v > 0.8 + 0.08 * (u * (6.0 + n % 3.0) + n * 2.0).cos();
        image::Rgb(std::array::from_fn(|i| {
            let shade = if near {
                land[i] * 0.35
            } else if hill {
                land[i] * 0.75
            } else if sun {
                0.95 - 0.25 * land[i]
            } else {
                sky[i] * (0.55 + 0.4 * v)
            };
            (shade * 255.0) as u8
        }))
    });
    let mut file = std::io::Cursor::new(Vec::new());
    let _ = picture.write_to(&mut file, image::ImageFormat::Png);
    base64::engine::general_purpose::STANDARD.encode(file.into_inner())
}
