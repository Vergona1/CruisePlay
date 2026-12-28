//! What plays in this process, what comes next, and how a list has to start.
//!
//! The driver's choice of random order and repeat is kept apart from what plays: a search or
//! a podcast has neither, and the next list still starts as the driver wants it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use carlink_core::apps::{MusicPage, NowPlaying, PickUp, RepeatMode};
use carlink_core::music::MusicOrigin;

use super::{LocalCommand, PlayedList, Stock};
use crate::spotify_likes::Likes;
use crate::spotify_pages::{TrackRecord, can_shuffle, is_list, plain_uri};

/// Steps in a song that follow each other within this time add up.
const STEPS_ADD_UP: Duration = Duration::from_secs(2);

/// What is left when somebody moves to the very end: the player still has to notice it.
const BEFORE_THE_END_MS: u64 = 500;

/// Names of lists that are kept.
const NAMES: usize = 4;

/// A song that is up next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextSong {
    /// The song or episode.
    pub uri: String,
    /// Tells two entries of it apart.
    pub uid: Option<String>,
    /// Why it comes next.
    pub origin: MusicOrigin,
}

/// Where the current song stands, as the connection told it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The song.
    pub uri: String,
    /// The page of the list; `None` for a search and other things without a page.
    pub context: Option<String>,
    /// Why the song plays.
    pub origin: MusicOrigin,
    /// The list goes on after this song of it.
    pub last_of_list: Option<String>,
    /// The list plays in random order.
    pub shuffle: bool,
    /// What repeats.
    pub repeat: RepeatMode,
}

impl Place {
    /// The options of what plays are those that the driver chose.
    fn is_chosen(&self) -> bool {
        self.origin != MusicOrigin::Similar && self.context.as_deref().is_some_and(mixes)
    }
}

/// Something the player is to load.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Load {
    /// The list, or a single song.
    pub context: String,
    /// The songs of the list when they are to play in another order than its own.
    pub order: Vec<String>,
    /// It starts at this song of the list.
    pub track: Option<String>,
    /// This song plays first, and the list goes on after `track`.
    pub queued: Option<String>,
    /// These follow before the list goes on.
    pub queue: Vec<String>,
    /// The list is over: the first of these plays, and the others follow.
    pub similar: Vec<String>,
    /// In random order.
    pub shuffle: bool,
    /// What repeats.
    pub repeat: RepeatMode,
    /// Where in the song, ms.
    pub position_ms: u32,
}

/// `true` for a list with an order of its own that may be mixed. The episodes of a podcast
/// are not.
pub(crate) fn mixes(uri: &str) -> bool {
    can_shuffle(uri)
}

/// The page of a list, by the name that the connection has for it.
pub(crate) fn page_of(context: &str) -> Option<String> {
    let whole = context.split('?').next().unwrap_or(context);
    let collection = whole
        .strip_prefix("spotify:user:")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(_, rest)| rest == "collection");
    if collection || whole == MusicPage::LIKED {
        return Some(MusicPage::LIKED.into());
    }
    let (_, uri) = plain_uri(context)?;
    is_list(&uri).then_some(uri)
}

/// How many songs the way back leads through at most. Fewer of them are still loaded.
const WAY_BACK: usize = 8;

/// The way back: the songs that were played before the one that plays.
#[derive(Debug, Default)]
pub struct Trail {
    now: Option<String>,
    before: Vec<String>,
}

impl Trail {
    /// The song the driver is at, also when it does not play yet.
    pub fn now(&self) -> Option<&str> {
        self.now.as_deref()
    }

    /// This song plays. One that was the last on the way back is a step back.
    pub fn plays(&mut self, uri: &str) {
        if self.now.as_deref() != Some(uri) && self.before.last().is_some_and(|last| last == uri) {
            self.before.pop();
            self.now = Some(uri.into());
        } else {
            self.forward(uri);
        }
    }

    /// This song follows the one that plays.
    pub fn forward(&mut self, uri: &str) {
        if self.now.as_deref() == Some(uri) {
            return;
        }
        self.before.extend(self.now.replace(uri.into()));
        if self.before.len() > WAY_BACK {
            self.before.remove(0);
        }
    }

    /// Goes back to the last song that is still `there`.
    pub fn back(&mut self, there: impl Fn(&str) -> bool) -> Option<String> {
        let at = self.before.iter().rposition(|uri| there(uri))?;
        self.before.truncate(at + 1);
        self.now = self.before.pop();
        self.now.clone()
    }
}

/// A song that did not come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Late {
    /// The song.
    pub uri: String,
    /// Where in it to go on, ms.
    pub position_ms: u32,
    /// It is the one that repeats.
    pub repeats: bool,
}

/// The songs to go on with after the connection to Spotify is lost, until Spotify has
/// the queue again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coast {
    /// The list they are from.
    pub context: Option<String>,
    /// Its songs when it plays in another order than its own.
    pub order: Vec<String>,
    /// The list goes on after this song of it.
    pub last_of_list: Option<String>,
    /// It plays in random order.
    pub shuffle: bool,
    /// What repeats.
    pub repeat: RepeatMode,
    /// What comes next.
    pub next: VecDeque<NextSong>,
    /// Nothing more was there to play.
    pub dry: bool,
    /// The driver wanted silence while nothing played. It does not go on by itself.
    pub paused: bool,
    /// The song that did not come.
    pub late: Option<Late>,
}

impl Coast {
    /// Goes on with these songs.
    pub fn new(context: Option<String>, next: Vec<NextSong>) -> Self {
        Self {
            context,
            next: next.into(),
            ..Self::default()
        }
    }

    /// The song that comes next, loaded or not.
    pub fn following(&self) -> Option<&NextSong> {
        self.next.front()
    }

    /// The driver pauses. `ended` says that no song is there to go on with.
    pub fn pause(&mut self, ended: bool) {
        (self.dry, self.paused) = (ended, true);
    }

    /// The music ended for want of the internet, and nobody wanted that.
    pub fn is_missed(&self) -> bool {
        self.dry && !self.paused
    }

    /// This song is the next one.
    pub fn first(&mut self, song: NextSong) {
        self.next.push_front(song);
    }

    /// This song did not come: another one plays first. It is put off once only, so that one
    /// that never comes does not hold up the others.
    pub fn put_off(&mut self, song: NextSong, position_ms: u32) {
        if self.late.as_ref().is_some_and(|late| late.uri == song.uri) {
            return;
        }
        self.late = Some(Late {
            uri: song.uri.clone(),
            position_ms,
            repeats: self.repeat == RepeatMode::One,
        });
        // The songs that play in its place do not repeat.
        self.play_on();
        // A new connection had the queue and did not bring it: it is still the next one.
        if self.following().is_some_and(|next| next.uri == song.uri)
            && let Some(own) = self.next.pop_front()
            && own.origin == MusicOrigin::List
        {
            self.last_of_list = Some(own.uri);
        }
        // As a song of the queue it is not passed over by what is loaded.
        self.next.push_front(NextSong {
            origin: MusicOrigin::Queue,
            ..song
        });
    }

    /// A single song does not repeat any more.
    pub fn play_on(&mut self) {
        if self.repeat == RepeatMode::One {
            self.repeat = RepeatMode::All;
        }
    }

    /// The driver goes on: the song that repeated does not do so when it comes later.
    pub fn skip(&mut self) {
        self.play_on();
        if let Some(late) = &mut self.late {
            late.repeats = false;
        }
    }

    /// The song that is late, when this is it. It repeats again if it did.
    fn is_late(&mut self, song: &NextSong) -> Option<&Late> {
        let late = self.late.as_ref().filter(|late| late.uri == song.uri)?;
        if late.repeats {
            self.repeat = RepeatMode::One;
        }
        Some(late)
    }

    /// Goes to the next song that is there to its end. Without one the player is dry, and
    /// the next song stays the next.
    pub fn advance(&mut self, stock: &Stock) -> Option<NextSong> {
        self.paused = false;
        let whole = |song: &NextSong| stock.ahead.iter().any(|s| s.uri == song.uri && s.whole);
        let at = self.next.iter().position(whole);
        self.dry = at.is_none();
        let song = self.take(at?)?;
        self.is_late(&song);
        Some(song)
    }

    /// How a new connection starts the song that comes next.
    pub fn load_next(&self) -> Option<Load> {
        let mut then = self.clone();
        let song = then.take(0)?;
        let position_ms = then.is_late(&song).map_or(0, |late| late.position_ms);
        Some(then.load(&song, position_ms))
    }

    /// Goes to one of the next songs. `false` when it is not among them.
    pub fn go_to(&mut self, uri: &str, uid: Option<&str>) -> bool {
        let this =
            |song: &NextSong| song.uri == uri && (uid.is_none() || song.uid.as_deref() == uid);
        let Some(at) = self.next.iter().position(this) else {
            return false;
        };
        // It counts as played only once it does.
        let last = self.last_of_list.clone();
        if let Some(song) = self.take(at) {
            self.next.push_front(song);
        }
        self.last_of_list = last;
        true
    }

    /// Takes the songs up to this one away and returns it. The queue is not skipped for a
    /// song that comes after it.
    fn take(&mut self, at: usize) -> Option<NextSong> {
        let song = self.next.remove(at)?;
        let mut left: VecDeque<_> = self.next.drain(..at).collect();
        left.retain(|s| s.origin == MusicOrigin::Queue && song.origin != MusicOrigin::Queue);
        left.append(&mut self.next);
        self.next = left;
        if song.origin == MusicOrigin::List {
            self.last_of_list = Some(song.uri.clone());
        }
        Some(song)
    }

    /// Where a song stands that plays from here.
    pub fn place(&self, song: &NextSong) -> Place {
        Place {
            uri: song.uri.clone(),
            context: self.context.as_deref().and_then(page_of),
            origin: song.origin,
            last_of_list: self.last_of_list.clone(),
            shuffle: self.shuffle,
            repeat: self.repeat,
        }
    }

    /// How a new connection goes on with this song, and with what comes after it.
    pub fn load(&self, song: &NextSong, position_ms: u32) -> Load {
        let of = |origin| {
            let next = self.next.iter().filter(move |song| song.origin == origin);
            next.map(|song| song.uri.clone())
        };
        let mut load = Load {
            context: self.context.clone().unwrap_or_else(|| song.uri.clone()),
            order: self.order.clone(),
            queue: of(MusicOrigin::Queue).collect(),
            shuffle: self.shuffle,
            repeat: self.repeat,
            position_ms,
            ..Load::default()
        };
        if self.context.is_none() {
            return load;
        }
        let is_last = self.last_of_list.as_ref() == Some(&song.uri);
        match song.origin {
            MusicOrigin::List => load.track = Some(song.uri.clone()),
            // It was put off, and nothing of the list played since.
            MusicOrigin::Queue if is_last => load.track = Some(song.uri.clone()),
            MusicOrigin::Queue => {
                load.queued = Some(song.uri.clone());
                load.track = self.last_of_list.clone();
            }
            MusicOrigin::Similar => {
                load.similar = vec![song.uri.clone()];
                load.similar.extend(of(MusicOrigin::Similar));
            }
        }
        load
    }
}

/// What the player's events add up to.
#[derive(Debug, Default)]
pub struct Playback {
    item: Option<NowPlaying>,
    /// When `position_ms` of the item was true.
    at: Option<Instant>,
    /// Where the last step in the song leads, until the player is there.
    aim: Option<(u64, Instant)>,
    volume_pct: Option<u8>,
    /// Of the item.
    place: Option<Place>,
    /// Of a song that is still being loaded.
    coming: Option<Place>,
    /// The driver's choice for lists; `None` until there was one.
    shuffle: Option<bool>,
    repeat: Option<RepeatMode>,
    /// Lists with their names, the last one first.
    lists: VecDeque<PlayedList>,
    likes: Option<Arc<Likes>>,
    /// Of episodes, per cent; 0 means 100.
    speed_pct: u16,
}

impl Playback {
    /// Where a song that starts finds whether it is liked.
    pub fn attach_likes(&mut self, likes: Arc<Likes>) {
        self.likes = Some(likes);
    }

    /// Another item was loaded; it does not play yet.
    pub fn loaded(&mut self, mut item: NowPlaying) {
        // Known at once, the sign does not change a moment after the song.
        if let (Some(likes), Some(uri)) = (&self.likes, &item.uri) {
            item.liked = likes.shown(uri);
        }
        let of_it = |place: &Place| Some(&place.uri) == item.uri.as_ref();
        let coming = self.coming.take_if(|place| of_it(place));
        self.place = coming.or(self.place.take().filter(of_it));
        self.item = Some(item);
        self.at = None;
        self.aim = None;
    }

    /// The player plays or pauses at a position. Returns the new state when an
    /// item is loaded.
    pub fn moved(&mut self, position_ms: u32, playing: bool) -> Option<NowPlaying> {
        let item = self.item.as_mut()?;
        item.position_ms = Some(u64::from(position_ms));
        item.playing = playing;
        self.at = Some(Instant::now());
        self.now()
    }

    /// The position changed; whether it plays did not.
    pub fn sought(&mut self, position_ms: u32) -> Option<NowPlaying> {
        let playing = self.item.as_ref()?.playing;
        self.moved(position_ms, playing)
    }

    /// Where a step of this length leads, within the item. The answer of the player takes a
    /// moment: a second step goes on from where the first one leads.
    pub fn step(&mut self, by_ms: i64) -> Option<u32> {
        let now = self.now()?;
        let aim = self.aim.filter(|(_, at)| at.elapsed() < STEPS_ADD_UP);
        let from = aim.map_or(now.position_ms.unwrap_or(0), |(to, _)| to);
        let to = self.within(from.saturating_add_signed(by_ms))?;
        self.aim = Some((u64::from(to), Instant::now()));
        Some(to)
    }

    /// This position, or the end of the item when it is past that.
    pub fn within(&self, position_ms: u64) -> Option<u32> {
        let length = self.item.as_ref()?.duration_ms.unwrap_or(u64::MAX);
        let end = length.saturating_sub(BEFORE_THE_END_MS);
        Some(u32::try_from(position_ms.min(end)).unwrap_or(u32::MAX))
    }

    /// The volume changed; `u16::MAX` is full.
    pub fn volume(&mut self, volume: u16) {
        self.volume_pct = Some((f64::from(volume) * 100.0 / f64::from(u16::MAX)).round() as u8);
    }

    /// Where the song stands. Returns the new state when that is news about the item.
    pub fn placed(&mut self, place: Place) -> Option<NowPlaying> {
        if place.is_chosen() {
            self.shuffle = Some(place.shuffle);
            self.repeat = Some(place.repeat);
        }
        let of_item = self.item.as_ref().and_then(|i| i.uri.as_ref()) == Some(&place.uri);
        if !of_item {
            self.coming = Some(place);
            return None;
        }
        self.coming = None;
        if self.place.as_ref() == Some(&place) {
            return None;
        }
        self.place = Some(place);
        self.now()
    }

    /// The driver wants the next list in random order, or not. `None` when what plays has to
    /// be told; otherwise it only counts for the next one, and this is the new state.
    pub fn choose_shuffle(&mut self, on: bool) -> Option<NowPlaying> {
        self.shuffle = Some(on);
        self.now().filter(|_| self.is_past_the_list())
    }

    /// The same for what repeats.
    pub fn choose_repeat(&mut self, mode: RepeatMode) -> Option<NowPlaying> {
        self.repeat = Some(mode);
        self.now().filter(|_| self.is_past_the_list())
    }

    fn is_past_the_list(&self) -> bool {
        let origin = self.place.as_ref().map(|place| place.origin);
        origin == Some(MusicOrigin::Similar)
    }

    /// Names a list that is about to be started, or that plays. Returns the new state when it
    /// names what plays.
    pub fn playing_list(&mut self, list: Option<PlayedList>) -> Option<NowPlaying> {
        let list = list?;
        let before = self.now().and_then(|now| now.context_title);
        self.lists.retain(|known| known.uri != list.uri);
        self.lists.push_front(list);
        self.lists.truncate(NAMES);
        self.now().filter(|now| now.context_title != before)
    }

    /// Whether a song is liked. Returns the new state when that is news.
    pub fn liked(&mut self, uri: &str, liked: Option<bool>) -> Option<NowPlaying> {
        let item = self.item.as_mut();
        let item = item.filter(|i| i.uri.as_deref() == Some(uri) && i.liked != liked)?;
        item.liked = liked;
        self.now()
    }

    /// How a play command starts. `None` for the other commands. Random order and repeat are
    /// the driver's; a list starts from its beginning, so it cannot repeat one song.
    pub fn load(&self, command: LocalCommand) -> Option<Load> {
        let new = |context: String, track: Option<String>, position_ms: u32| {
            let repeat = match self.repeat {
                Some(RepeatMode::All | RepeatMode::One) if mixes(&context) => RepeatMode::All,
                _ => RepeatMode::Off,
            };
            Load {
                shuffle: mixes(&context) && self.shuffle == Some(true),
                context,
                track,
                repeat,
                position_ms,
                ..Load::default()
            }
        };
        Some(match command {
            LocalCommand::Play(uri) => new(uri, None, 0),
            LocalCommand::PlayIn { context, uri } => new(context, Some(uri), 0),
            LocalCommand::PlayWith {
                context,
                uri,
                shuffle,
                order,
            } => {
                let load = new(context, uri, 0);
                let mixed = shuffle.unwrap_or(load.shuffle) && mixes(&load.context);
                Load {
                    shuffle: mixed,
                    order,
                    ..load
                }
            }
            LocalCommand::PlayFrom {
                context: Some(context),
                uri,
                position_ms,
            } => new(context, Some(uri), position_ms),
            LocalCommand::PlayFrom {
                context: None,
                uri,
                position_ms,
            } => new(uri, None, position_ms),
            LocalCommand::PickUp(music) => {
                let PickUp {
                    uri: Some(uri),
                    context_uri,
                    after,
                    shuffle,
                    repeat,
                    ..
                } = music
                else {
                    return None;
                };
                let position_ms = u32::try_from(music.position_ms).unwrap_or(0);
                let Some(context) = context_uri else {
                    return Some(new(uri, None, position_ms));
                };
                let load = new(context, None, position_ms);
                let mixes = mixes(&load.context);
                let after = after.filter(|after| *after != uri);
                Load {
                    shuffle: shuffle.unwrap_or(load.shuffle) && mixes,
                    // The same song goes on, so this one may repeat.
                    repeat: repeat.filter(|_| mixes).unwrap_or(load.repeat),
                    queued: after.is_some().then(|| uri.clone()),
                    track: Some(after.unwrap_or(uri)),
                    ..load
                }
            }
            _ => return None,
        })
    }

    /// The driver's choice of the last drive.
    pub fn chose_before(&mut self, music: &PickUp) {
        self.shuffle = music.shuffle.or(self.shuffle);
        self.repeat = music.repeat.or(self.repeat);
    }

    /// Adds what the player's events do not tell, when that song is still
    /// loaded.
    pub fn learned(&mut self, track: &TrackRecord) -> Option<NowPlaying> {
        let item = self.item.as_mut();
        let item = item.filter(|i| i.uri.as_deref() == Some(&track.uri))?;
        let before = item.clone();
        let album = track.album.as_ref().filter(|a| !a.uri.is_empty());
        item.album_uri = album.map(|a| a.uri.clone());
        let names: Vec<&str> = track.artists.iter().map(|a| a.name.as_str()).collect();
        if item.artist.is_none() && !names.is_empty() {
            item.artist = Some(names.join(", "));
        }
        let artist = track.artists.first().filter(|a| !a.uri.is_empty());
        if item.artist_uri.is_none() {
            item.artist_uri = artist.map(|a| a.uri.clone());
        }
        if item.image_url.is_none() {
            item.image_url = album.and_then(|a| a.image.clone());
        }
        let news = *item != before;
        self.now().filter(|_| news)
    }

    /// Episodes play this fast from now on, per cent. Returns the new state when one is
    /// there.
    pub fn set_speed(&mut self, percent: u16) -> Option<NowPlaying> {
        // What was heard until now was heard at the old speed.
        let now = self.now();
        self.speed_pct = percent;
        let now = now.filter(NowPlaying::is_episode)?;
        let position = u32::try_from(now.position_ms?).unwrap_or(u32::MAX);
        self.moved(position, now.playing)
    }

    /// How fast episodes play, per cent.
    pub fn speed(&self) -> u16 {
        match self.speed_pct {
            0 => 100,
            percent => percent,
        }
    }

    /// Nothing is loaded any more, or another device took over. The driver's choice stays.
    pub fn stopped(&mut self) {
        self.place = None;
        self.coming = None;
        self.item = None;
        self.at = None;
        self.aim = None;
    }

    /// The state with the position as it is at this moment.
    pub fn now(&self) -> Option<NowPlaying> {
        let mut now = self.item.clone()?;
        if now.is_episode() {
            now.speed_pct = Some(self.speed());
        }
        if let (true, Some(at), Some(position)) = (now.playing, self.at, now.position_ms) {
            let position = position + now.played_on(at.elapsed().as_millis() as u64);
            now.position_ms = Some(position.min(now.duration_ms.unwrap_or(u64::MAX)));
        }
        now.volume_pct = self.volume_pct;
        let told = self.place.as_ref().filter(|_| !self.is_past_the_list());
        now.shuffle = told.map(|place| place.shuffle).or(self.shuffle);
        let repeat = told.map(|place| place.repeat).or(self.repeat);
        now.repeat = Some(repeat.unwrap_or_default());
        let list = match &self.place {
            Some(place) => {
                now.origin = Some(place.origin);
                let after = place.last_of_list.clone();
                now.after_uri = after.filter(|after| *after != place.uri);
                now.context_uri = place.context.clone();
                let context = place.context.as_ref();
                self.lists.iter().find(|list| Some(&list.uri) == context)
            }
            // Until the connection says it.
            None => {
                let song =
                    |list: &&PlayedList| now.uri.as_ref().is_some_and(|u| list.songs.contains(u));
                let list = self.lists.front().filter(song);
                now.context_uri = list.map(|list| list.uri.clone());
                list
            }
        };
        now.context_title = list
            .map(|list| list.title.clone())
            .filter(|t| !t.is_empty());
        now.updated_unix_ms = carlink_core::time::unix_ms();
        Some(now)
    }
}

/// What to keep of the music so that it can go on later as it is now.
pub fn to_pick_up(now: NowPlaying) -> PickUp {
    // Elsewhere the options say nothing of what the driver chose.
    let chosen = now.context_uri.as_deref().is_some_and(mixes);
    PickUp {
        uri: now.uri,
        context_uri: now.context_uri,
        position_ms: now.position_ms.unwrap_or(0),
        after: now.after_uri,
        shuffle: now.shuffle.filter(|_| chosen),
        repeat: now.repeat.filter(|_| chosen),
    }
}

#[cfg(test)]
mod tests;
