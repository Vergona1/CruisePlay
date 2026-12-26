//! The pages of the music screen, made from what the player's own Spotify
//! connection answers.
//!
//! [`Catalog`] is that connection: `connect.rs` implements it on the librespot
//! session. Everything here is free of librespot, so choosing, ordering and
//! limiting is tested in every build. The pages of the Web API, which stand in
//! when the player is not connected, are read here as well.
//!
//! A page is bounded in size and time: what did not come within [`PAGE_TIME`]
//! is left out, and the page says so. Only complete pages are kept for the way back.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::apps::{MusicItem, MusicKind, MusicPage, MusicSection};
use carlink_core::{ServiceError, ServiceResult};
use serde_json::Value;

use crate::spotify::{parse_item, parse_spotify_uri, text_at};
use crate::spotify_local::search_uri;

mod clock;
mod library;
mod lists;
mod lyrics;
mod memory;
mod own;

use clock::Clock;
pub(crate) use memory::Kept;
pub use memory::Pages;
pub use own::{Fit, best_first, fold, own};

pub(crate) use lyrics::read as read_lyrics;

/// Longest time a page, a search or the choice of a radio takes.
pub const PAGE_TIME: Duration = Duration::from_secs(8);

/// Songs on one page.
pub const MAX_TRACKS: usize = 200;
/// Covers on one shelf.
const MAX_SHELF: usize = 20;
/// Songs under "Popular".
const MAX_POPULAR: usize = 10;
/// Things on the start page to go back to at once.
const MAX_QUICK: usize = 8;
/// Heading of what was played last.
const RECENT: &str = "Recently played";
/// Artists under "Fans also like".
const MAX_RELATED: usize = 12;
/// Artists and albums derived from a search for anything.
const MAX_DERIVED: usize = 6;

/// Width asked for in a list, pixels.
pub const ITEM_COVER: u32 = 300;
/// Width asked for of the playing song, pixels.
pub const PLAYING_COVER: u32 = 640;

/// Cover Spotify itself shows for the liked songs.
const LIKED_COVER: &str = "https://misc.scdn.co/liked-songs/liked-songs-300.png";

/// Parts of the `format` of playlists that Spotify makes for one listener.
const PERSONAL_FORMATS: [&str; 12] = [
    "daily",
    "discover",
    "release-radar",
    "on-repeat",
    "repeat-rewind",
    "your-top",
    "time-capsule",
    "inspiredby",
    "personal",
    "made-for",
    "blend",
    "-mix",
];

/// Name and page of an artist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtistRef {
    /// Name.
    pub name: String,
    /// `spotify:artist:…`
    pub uri: String,
}

/// A song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackRecord {
    /// `spotify:track:…`
    pub uri: String,
    /// Title.
    pub title: String,
    /// The main artist first.
    pub artists: Vec<ArtistRef>,
    /// Its album, without the songs.
    pub album: Option<AlbumRecord>,
    /// Length, when known.
    pub duration_ms: Option<u64>,
    /// Other releases of the same song that Spotify names.
    pub alternatives: Vec<String>,
    /// The number of the recording, the same for every release of it.
    pub isrc: Option<String>,
    /// Marked as explicit.
    pub explicit: bool,
    /// Spotify does not offer it here, and that is certain.
    pub gone: bool,
    /// Its number on the disc; 0 when not known.
    pub number: u32,
    /// The disc of the album; 0 when not known.
    pub disc: u32,
}

/// A podcast.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowRecord {
    /// `spotify:show:…`
    pub uri: String,
    /// Name.
    pub name: String,
    /// Who makes it.
    pub publisher: String,
    /// Cover.
    pub image: Option<String>,
    /// URIs of the episodes, in the order Spotify names them.
    pub episodes: Vec<String>,
}

/// An episode of a podcast.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeRecord {
    /// `spotify:episode:…`
    pub uri: String,
    /// Title.
    pub title: String,
    /// Its podcast, without the episodes.
    pub show: Option<ShowRecord>,
    /// Year, month and day; 0 where not known.
    pub released: (i32, i32, i32),
    /// Length, when known.
    pub duration_ms: Option<u64>,
    /// Its own picture.
    pub image: Option<String>,
    /// Marked as explicit.
    pub explicit: bool,
    /// Spotify does not offer it here, and that is certain.
    pub gone: bool,
}

/// An album or single.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlbumRecord {
    /// `spotify:album:…`
    pub uri: String,
    /// Title.
    pub title: String,
    /// The main artist first.
    pub artists: Vec<ArtistRef>,
    /// Year, month and day; 0 where not known.
    pub released: (i32, i32, i32),
    /// Cover.
    pub image: Option<String>,
    /// URIs of the songs, in order.
    pub tracks: Vec<String>,
}

/// An artist. The lists hold URIs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtistRecord {
    /// `spotify:artist:…`
    pub uri: String,
    /// Name.
    pub name: String,
    /// Portrait.
    pub image: Option<String>,
    /// Most played songs.
    pub top_tracks: Vec<String>,
    /// Albums.
    pub albums: Vec<String>,
    /// Singles.
    pub singles: Vec<String>,
    /// Similar artists.
    pub related: Vec<String>,
}

/// A playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListRecord {
    /// `spotify:playlist:…`
    pub uri: String,
    /// Name.
    pub name: String,
    /// Made by Spotify itself.
    pub by_spotify: bool,
    /// It belongs to the owner of the account, who can change it.
    pub own: bool,
    /// What kind of generated list it is; empty for an ordinary one.
    pub format: String,
    /// Number of songs, when known.
    pub length: Option<u32>,
    /// Cover.
    pub image: Option<String>,
    /// When it came into the library, ms since the Unix epoch; 0 when not known.
    pub added: i64,
    /// What is in it; empty when only the list of lists was read.
    pub entries: Vec<ListEntry>,
    /// Spotify did not send all of it.
    pub cut: bool,
}

impl ListRecord {
    /// The URIs of what is in it.
    pub fn uris(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.uri.clone()).collect()
    }
}

/// One line of a playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListEntry {
    /// The song or episode.
    pub uri: String,
    /// Tells it from another line with the same song.
    pub uid: Option<String>,
    /// When it was added, ms since the Unix epoch; 0 when not known.
    pub added: i64,
}

/// A change of a playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListChange {
    /// These come at its end.
    Add(Vec<String>),
    /// This line goes, the one with the `uid` when it has one.
    Remove {
        /// The song or episode.
        uri: String,
        /// See [`ListEntry::uid`].
        uid: Option<String>,
    },
}

/// What some requests found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found<T> {
    /// It, in no special order.
    pub all: Vec<T>,
    /// None of the requests failed.
    pub whole: bool,
}

impl<T> From<Vec<T>> for Found<T> {
    fn from(all: Vec<T>) -> Self {
        Self { all, whole: true }
    }
}

impl<T> std::ops::Deref for Found<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.all
    }
}

impl<T> IntoIterator for Found<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.all.into_iter()
    }
}

/// What plays for a context.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextRecord {
    /// URIs, in order.
    pub tracks: Vec<String>,
    /// There are more than these.
    pub more: bool,
}

/// The liked songs and saved albums.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedItems {
    /// Their URIs, the last one first.
    pub uris: Vec<String>,
    /// There are no more than these. A very large library is not read to its end.
    pub whole: bool,
}

/// Stands for a playlist that is made when something is added to it.
pub const NEW_LIST: &str = "spotify:new-playlist";

/// What the player's connection to Spotify can look up. Lists of records may
/// come back shorter and in another order than asked for.
///
/// `NotSupported` always means that Spotify was there and does not want the question. A
/// connection that fails, a time limit or too many requests are other errors.
#[async_trait]
pub trait Catalog: Send + Sync {
    /// Tells accounts apart. Only compared, never logged or sent.
    fn account(&self) -> String;
    /// The playlists in the owner's library.
    async fn lists(&self) -> ServiceResult<Found<ListRecord>>;
    /// One playlist with its songs.
    async fn list(&self, uri: &str) -> ServiceResult<ListRecord>;
    /// What plays for a context URI, [`MusicPage::LIKED`] included.
    async fn context(&self, uri: &str) -> ServiceResult<ContextRecord>;
    /// The radio playlist for a seed, as Spotify's JSON.
    async fn radio(&self, seed: &str) -> ServiceResult<Value>;
    /// Songs.
    async fn tracks(&self, uris: &[String]) -> ServiceResult<Found<TrackRecord>>;
    /// Songs, in a single request that is not repeated in parts. A song that is missing in
    /// the answer was asked for and got none; a request that failed is an error.
    async fn recordings(&self, uris: &[String]) -> ServiceResult<Vec<TrackRecord>>;
    /// Albums.
    async fn albums(&self, uris: &[String]) -> ServiceResult<Found<AlbumRecord>>;
    /// Artists.
    async fn artists(&self, uris: &[String]) -> ServiceResult<Found<ArtistRecord>>;
    /// Podcasts, with the URIs of their episodes.
    async fn shows(&self, uris: &[String]) -> ServiceResult<Found<ShowRecord>>;
    /// Episodes.
    async fn episodes(&self, uris: &[String]) -> ServiceResult<Found<EpisodeRecord>>;
    /// The liked songs and saved albums.
    async fn saved(&self) -> ServiceResult<SavedItems>;
    /// URIs of the followed artists, the last one first.
    async fn followed(&self) -> ServiceResult<Vec<String>>;
    /// URIs of the followed podcasts, the last one first.
    async fn podcasts(&self) -> ServiceResult<Vec<String>>;
    /// URIs of the lists, albums and artists played last on any device, the last
    /// one first.
    async fn played(&self) -> ServiceResult<Vec<String>>;
    /// Likes a song, saves an album, follows an artist, a podcast or a playlist, or takes it
    /// back.
    async fn save(&self, uri: &str, on: bool) -> ServiceResult<()>;
    /// Changes a playlist of the owner.
    async fn change_list(&self, uri: &str, change: &ListChange) -> ServiceResult<()>;
    /// Makes an empty playlist in the owner's library; returns its URI.
    async fn create_list(&self, name: &str) -> ServiceResult<String>;
    /// The words of a song, as Spotify's JSON. `NotFound` when it has none.
    async fn lyrics(&self, uri: &str) -> ServiceResult<Value>;
    /// Plays a song after the one that plays now.
    async fn queue(&self, uri: &str) -> ServiceResult<()>;
}

/// What was played last, from Spotify's JSON; each once.
pub fn played_lists(answer: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    json_items(answer, &["playContexts"])
        .filter_map(|c| text_at(c, &["uri"]))
        .filter_map(|uri| list_uri(&uri))
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

/// A URI in its plain form, with its kind: without a query and without the
/// user that old playlist URIs name.
pub fn plain_uri(uri: &str) -> Option<(MusicKind, String)> {
    let uri = uri.split('?').next().unwrap_or(uri);
    let short = uri
        .strip_prefix("spotify:user:")
        .and_then(|rest| rest.split_once(':'))
        .map(|(_, rest)| format!("spotify:{rest}"));
    let uri = short.unwrap_or_else(|| uri.to_string());
    let (kind, _) = parse_spotify_uri(&uri)?;
    Some((kind, uri))
}

fn of_kind(uri: &str, kind: MusicKind) -> Option<String> {
    plain_uri(uri).filter(|(k, _)| *k == kind).map(|(_, u)| u)
}

/// `true` for a URI that has a page.
pub fn has_page(uri: &str) -> bool {
    [
        MusicPage::HOME,
        MusicPage::LIBRARY,
        MusicPage::RECENTS,
        MusicPage::ADD_TO,
    ]
    .contains(&uri)
        || is_list(uri)
}

/// `true` for a URI that stands for several songs.
pub fn is_list(uri: &str) -> bool {
    uri == MusicPage::LIKED
        || matches!(
            parse_spotify_uri(uri),
            Some((
                MusicKind::Artist | MusicKind::Album | MusicKind::Playlist | MusicKind::Show,
                _
            ))
        )
}

/// `true` for a list that can play in random order. Nobody wants that of a podcast.
pub fn can_shuffle(uri: &str) -> bool {
    is_list(uri) && !matches!(parse_spotify_uri(uri), Some((MusicKind::Show, _)))
}

/// The list a context stands for: Spotify names the liked songs by the account.
pub fn list_uri(context: &str) -> Option<String> {
    if context == MusicPage::LIKED
        || (context.starts_with("spotify:user:") && context.ends_with(":collection"))
    {
        return Some(MusicPage::LIKED.into());
    }
    plain_uri(context)
        .map(|(_, uri)| uri)
        .filter(|u| is_list(u))
}

/// The picture nearest above the wanted width, else the widest. A width of 0
/// is not known; the first of equals wins.
pub fn best_picture(pictures: Vec<(u32, String)>, want: u32) -> Option<String> {
    let mut best: Option<(u32, String)> = None;
    for (width, url) in pictures {
        let better = match &best {
            None => true,
            Some((b, _)) if *b >= want => width >= want && width < *b,
            Some((b, _)) => width > *b,
        };
        if better {
            best = Some((width, url));
        }
    }
    best.map(|(_, url)| url)
}

/// Address of a picture given by its 20-byte id.
pub fn picture_url(id: &[u8]) -> Option<String> {
    (id.len() == 20).then(|| {
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        format!("https://i.scdn.co/image/{hex}")
    })
}

/// The songs among some URIs, in order, each once.
pub(crate) fn songs(uris: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    uris.iter()
        .filter_map(|u| of_kind(u, MusicKind::Track))
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

/// The first playlist named anywhere in the answer to a radio request.
pub fn radio_playlist(answer: &Value) -> Option<String> {
    match answer {
        Value::String(s) => of_kind(s, MusicKind::Playlist),
        Value::Array(a) => a.iter().find_map(radio_playlist),
        Value::Object(o) => o.values().find_map(radio_playlist),
        _ => None,
    }
}

fn names(artists: &[ArtistRef]) -> Option<String> {
    let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

fn known(uri: &str) -> Option<String> {
    (!uri.is_empty()).then(|| uri.to_string())
}

fn first_artist(artists: &[ArtistRef]) -> Option<String> {
    artists.first().and_then(|a| known(&a.uri))
}

/// The records an answer has for the URIs asked for, in the order asked.
fn in_order<T>(wanted: &[String], got: Vec<T>, uri: impl Fn(&T) -> &str) -> Vec<T> {
    let mut by_uri: HashMap<String, T> =
        got.into_iter().map(|t| (uri(&t).to_string(), t)).collect();
    wanted.iter().filter_map(|u| by_uri.remove(u)).collect()
}

fn track_item(t: &TrackRecord) -> Option<MusicItem> {
    (!t.title.is_empty()).then(|| MusicItem {
        kind: MusicKind::Track,
        uri: t.uri.clone(),
        title: t.title.clone(),
        subtitle: names(&t.artists),
        duration_ms: t.duration_ms,
        image_url: t.album.as_ref().and_then(|a| a.image.clone()),
        artist_uri: first_artist(&t.artists),
        album_uri: t.album.as_ref().and_then(|a| known(&a.uri)),
        explicit: t.explicit,
        gone: t.gone,
        ..MusicItem::default()
    })
}

fn album_item(a: &AlbumRecord, subtitle: Option<String>) -> Option<MusicItem> {
    (!a.title.is_empty() && !a.uri.is_empty()).then(|| MusicItem {
        kind: MusicKind::Album,
        uri: a.uri.clone(),
        title: a.title.clone(),
        subtitle,
        image_url: a.image.clone(),
        artist_uri: first_artist(&a.artists),
        ..MusicItem::default()
    })
}

fn artist_item(uri: &str, name: &str, image: Option<String>) -> Option<MusicItem> {
    (!name.is_empty()).then(|| MusicItem {
        kind: MusicKind::Artist,
        uri: uri.into(),
        title: name.into(),
        image_url: image,
        ..MusicItem::default()
    })
}

fn show_item(s: &ShowRecord) -> Option<MusicItem> {
    (!s.name.is_empty()).then(|| MusicItem {
        kind: MusicKind::Show,
        uri: s.uri.clone(),
        title: s.name.clone(),
        subtitle: known(&s.publisher),
        image_url: s.image.clone(),
        ..MusicItem::default()
    })
}

fn year(a: &AlbumRecord) -> Option<String> {
    (a.released.0 > 0).then(|| a.released.0.to_string())
}

/// The newest first, one of several releases with the same title.
fn album_shelf(mut albums: Vec<AlbumRecord>) -> Vec<MusicItem> {
    albums.sort_by_key(|a| std::cmp::Reverse(a.released));
    let mut seen = HashSet::new();
    albums
        .iter()
        .filter(|a| seen.insert(a.title.to_lowercase()))
        .filter_map(|a| album_item(a, year(a)))
        .take(MAX_SHELF)
        .collect()
}

fn song_count(n: usize) -> String {
    if n == 1 {
        "1 song".into()
    } else {
        format!("{n} songs")
    }
}

fn list_subtitle(list: &ListRecord) -> Option<String> {
    // The owner of any other list is an account name nobody can read.
    let count = list.length.map(|n| song_count(n as usize));
    match (list.by_spotify, count) {
        (true, Some(count)) => Some(format!("Spotify • {count}")),
        (true, None) => Some("Spotify".into()),
        (false, count) => count,
    }
}

fn personal(list: &ListRecord) -> bool {
    PERSONAL_FORMATS.iter().any(|w| list.format.contains(w))
}

fn section(title: &str, items: Vec<MusicItem>) -> Option<MusicSection> {
    (!items.is_empty()).then(|| MusicSection {
        title: title.into(),
        items,
        ..MusicSection::default()
    })
}

/// The name of the liked songs.
const LIKED_TITLE: &str = "Liked Songs";

fn liked_item(songs: Option<usize>) -> MusicItem {
    MusicItem {
        kind: MusicKind::Playlist,
        uri: MusicPage::LIKED.into(),
        title: LIKED_TITLE.into(),
        subtitle: songs.map(song_count),
        image_url: Some(LIKED_COVER.into()),
        ..MusicItem::default()
    }
}

fn list_item(l: ListRecord) -> MusicItem {
    MusicItem {
        kind: MusicKind::Playlist,
        subtitle: list_subtitle(&l),
        // A list without a picture stands for itself: see `list_cover`.
        image_url: l.image.or_else(|| Some(l.uri.clone())),
        uri: l.uri,
        title: l.name,
        ..MusicItem::default()
    }
}

/// A song or an episode by its URI, when it is there in time.
pub async fn item(from: &dyn Catalog, uri: &str, limit: Duration) -> Option<MusicItem> {
    let asked = [uri.to_string()];
    let ask = async {
        match plain_uri(uri)?.0 {
            MusicKind::Track => track_item(from.tracks(&asked).await.ok()?.first()?),
            MusicKind::Episode => lists::episode_item(from.episodes(&asked).await.ok()?.first()?),
            _ => None,
        }
    };
    tokio::time::timeout(limit, ask).await.ok()?
}

/// The address of the cover for a list without a picture: that of its first song.
pub async fn list_cover(from: &dyn Catalog, uri: &str) -> ServiceResult<String> {
    let clock = Clock::of(PAGE_TIME);
    let list = clock.need(from.list(uri)).await?;
    let wanted = first(&songs(&list.uris()), 3);
    let tracks = clock.tracks(from, &wanted).await;
    let mut covers = tracks
        .iter()
        .filter_map(|t| t.album.as_ref()?.image.clone());
    covers.next().ok_or_else(gone)
}

/// The start page. The first section has no title: the few things to go back
/// to at once, the liked songs and what was `played` last.
pub fn home_page(lists: Vec<ListRecord>, played: Vec<MusicItem>) -> MusicPage {
    let mut seen = HashSet::new();
    // Spotify also keeps the liked songs as a playlist of that name.
    let liked = |name: &str| name == LIKED_TITLE;
    let played: Vec<_> = played.into_iter().filter(|i| !liked(&i.title)).collect();
    let (mut made, own): (Vec<_>, Vec<_>) = lists
        .into_iter()
        .filter(|l| !(l.by_spotify && liked(&l.name)))
        .filter(|l| !l.name.is_empty() && seen.insert(l.uri.clone()))
        .partition(|l| l.by_spotify || personal(l));
    // Stable: lists for this listener before those for everybody.
    made.sort_by_key(|l| !personal(l));
    let made: Vec<_> = made.into_iter().map(list_item).take(MAX_SHELF).collect();
    let own: Vec<_> = own.into_iter().map(list_item).take(MAX_TRACKS).collect();
    let mut seen = HashSet::new();
    let mut quick: Vec<_> = std::iter::once(liked_item(None))
        .chain(played.iter().cloned())
        .chain(own.iter().cloned())
        .chain(made.iter().cloned())
        .filter(|i| seen.insert(i.uri.clone()))
        .take(MAX_QUICK)
        .collect();
    // Whole rows of two and of four only.
    quick.truncate((quick.len() / 4 * 4).max(1));
    let shown: HashSet<_> = quick.iter().map(|i| i.uri.clone()).collect();
    let recent = played.into_iter().filter(|i| !shown.contains(&i.uri));
    let recent = recent.take(MAX_SHELF).collect();
    MusicPage {
        uri: MusicPage::HOME.into(),
        title: "Home".into(),
        sections: [
            section("", quick),
            section("Made for you", made),
            section(RECENT, recent),
            section("Your playlists", own),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..MusicPage::default()
    }
}

/// Lists, albums and artists by their URIs, in that order.
async fn named(from: &dyn Catalog, clock: &Clock, uris: &[String]) -> Vec<MusicItem> {
    let of = |kind| {
        let wanted = uris.iter().filter(|u| of_kind(u, kind).is_some());
        wanted.cloned().collect::<Vec<_>>()
    };
    let (albums, artists) = (of(MusicKind::Album), of(MusicKind::Artist));
    let shows = of(MusicKind::Show);
    let lists = of(MusicKind::Playlist);
    let lists = futures_util::future::join_all(lists.iter().map(|u| async move {
        // One that is gone must not hold up the page or keep it from being kept.
        let found = tokio::time::timeout_at(clock.end, from.list(u)).await;
        let mut list = found.ok()?.ok().filter(|l| !l.name.is_empty())?;
        if list.image.is_none() {
            let first = first(&songs(&list.uris()), 1);
            let song = clock.tracks(from, &first).await;
            list.image = song.first().and_then(|t| t.album.as_ref()?.image.clone());
        }
        Some(list_item(list))
    }));
    let (lists, albums, artists, shows) = tokio::join!(
        lists,
        clock.albums(from, &albums),
        clock.artists(from, &artists),
        clock.shows(from, &shows),
    );
    let mut found: Vec<MusicItem> = lists.into_iter().flatten().collect();
    found.extend(
        albums
            .iter()
            .filter_map(|a| album_item(a, names(&a.artists))),
    );
    let artists = artists.iter();
    found.extend(artists.filter_map(|a| artist_item(&a.uri, &a.name, a.image.clone())));
    found.extend(shows.iter().filter_map(show_item));
    if uris.iter().any(|uri| uri == MusicPage::LIKED) {
        found.push(liked_item(None));
    }
    in_order(uris, found, |i| &i.uri)
}

async fn start_page(reading: &Reading<'_>) -> ServiceResult<MusicPage> {
    let Reading { pages, from, clock } = reading;
    let from = *from;
    let played = async {
        let played = clock.want(from.played()).await;
        let played = played.into_iter().filter(|u| u != MusicPage::LIKED);
        named(from, clock, &played.take(MAX_SHELF).collect::<Vec<_>>()).await
    };
    let (lists, played) = tokio::join!(clock.found(pages.owned(from)), played);
    clock.check()?;
    Ok(home_page(lists, played))
}

/// Each URI once: the names with most of the words first, then the most
/// frequent.
fn ranked<T>(
    all: impl Iterator<Item = T>,
    words: &[String],
    uri_and_name: impl Fn(&T) -> (&str, &str),
) -> Vec<T> {
    let mut found: Vec<(usize, T)> = Vec::new();
    for one in all {
        let uri = uri_and_name(&one).0;
        match found.iter_mut().find(|(_, f)| uri_and_name(f).0 == uri) {
            Some((n, _)) => *n += 1,
            None => found.push((1, one)),
        }
    }
    found.sort_by_key(|(n, one)| {
        let name = uri_and_name(one).1.to_lowercase();
        let hits = words.iter().filter(|w| name.contains(w.as_str())).count();
        std::cmp::Reverse((hits, *n))
    });
    found.into_iter().map(|(_, one)| one).collect()
}

/// The artists and albums that somebody who gets `tracks` for a query was
/// probably looking for.
fn derive(query: &str, tracks: &[TrackRecord]) -> (Vec<ArtistRef>, Vec<AlbumRecord>) {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let artists = tracks.iter().filter_map(|t| t.artists.first().cloned());
    let artists = artists.filter(|a| !a.uri.is_empty());
    let albums = tracks.iter().filter_map(|t| t.album.clone());
    let albums = albums.filter(|a| !a.uri.is_empty());
    (
        ranked(artists, &words, |a| (&a.uri, &a.name)),
        ranked(albums, &words, |a| (&a.uri, &a.title)),
    )
}

/// A page that is being read.
struct Reading<'a> {
    pages: &'a Pages,
    from: &'a dyn Catalog,
    clock: Clock,
}

/// The first `n`, for a request.
fn first(uris: &[String], n: usize) -> Vec<String> {
    uris.iter().take(n).cloned().collect()
}

fn items(tracks: &[TrackRecord]) -> Vec<MusicItem> {
    tracks.iter().filter_map(track_item).collect()
}

fn gone() -> ServiceError {
    ServiceError::not_found("Spotify does not have that any more")
}

async fn artist_page(reading: &Reading<'_>, uri: &str) -> ServiceResult<MusicPage> {
    let Reading { from, clock, .. } = reading;
    let from = *from;
    let asked = [uri.to_string()];
    let (artist, followed) = tokio::join!(
        clock.need(from.artists(&asked)),
        clock.ask(Duration::from_millis(1500), from.followed()),
    );
    let artist = artist?;
    let artist = artist.into_iter().next().ok_or_else(gone)?;
    let popular = async {
        let mut uris = songs(&artist.top_tracks);
        if uris.is_empty() {
            // The context of an artist starts with the popular songs.
            uris = songs(&clock.want(from.context(uri)).await.tracks);
        }
        clock.tracks(from, &first(&uris, MAX_POPULAR)).await
    };
    // Twice the shelf: some are other releases of the same album.
    let albums = first(&artist.albums, 2 * MAX_SHELF);
    let singles = first(&artist.singles, 2 * MAX_SHELF);
    let related = first(&artist.related, MAX_RELATED);
    let (popular, albums, singles, related) = tokio::join!(
        popular,
        clock.albums(from, &albums),
        clock.albums(from, &singles),
        clock.artists(from, &related),
    );
    let related = related
        .into_iter()
        .filter_map(|a| artist_item(&a.uri, &a.name, a.image))
        .collect();
    Ok(MusicPage {
        uri: uri.into(),
        title: artist.name,
        image_url: artist.image,
        play_uri: Some(uri.into()),
        radio: true,
        saved: followed.map(|all| all.iter().any(|u| u == uri)),
        sections: [
            section("Popular", items(&popular)),
            section("Albums", album_shelf(albums)),
            section("Singles", album_shelf(singles)),
            section("Fans also like", related),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..MusicPage::default()
    })
}

/// Songs for some words, with the artists and albums they belong to. `limit`
/// counts per kind.
pub async fn search(
    from: &dyn Catalog,
    query: &str,
    kinds: &[MusicKind],
    limit: usize,
) -> ServiceResult<Vec<MusicItem>> {
    let clock = Clock::of(PAGE_TIME);
    let limit = limit.clamp(1, MAX_TRACKS);
    let wants = |kind| kinds.is_empty() || kinds.contains(&kind);
    let derived = if kinds.is_empty() {
        limit.min(MAX_DERIVED)
    } else {
        limit
    };
    let context = clock.need(from.context(&search_uri(query))).await?;
    let uris = first(&songs(&context.tracks), MAX_TRACKS);
    if uris.is_empty() {
        return Ok(Vec::new());
    }
    let tracks = clock.need(from.tracks(&uris)).await?;
    let tracks = in_order(&uris, tracks.all, |t| &t.uri);
    let (mut artists, albums) = derive(query, &tracks);
    let mut out = Vec::new();
    if wants(MusicKind::Track) {
        out.extend(tracks.iter().filter_map(track_item).take(limit));
    }
    if wants(MusicKind::Artist) {
        artists.truncate(derived);
        let uris: Vec<String> = artists.iter().map(|a| a.uri.clone()).collect();
        let portraits = clock.artists(from, &uris).await;
        out.extend(artists.iter().filter_map(|a| {
            let portrait = portraits.iter().find(|p| p.uri == a.uri);
            artist_item(&a.uri, &a.name, portrait.and_then(|p| p.image.clone()))
        }));
    }
    if wants(MusicKind::Album) {
        let albums = albums.iter().take(derived);
        out.extend(albums.filter_map(|a| album_item(a, names(&a.artists))));
    }
    Ok(out)
}

/// What to play for the radio of an artist, album, song or playlist.
pub async fn radio(from: &dyn Catalog, uri: &str) -> ServiceResult<String> {
    let (kind, uri) =
        plain_uri(uri).ok_or_else(|| ServiceError::invalid("There is no radio for this"))?;
    let clock = Clock::of(PAGE_TIME);
    if let Some(found) = radio_of(from, &clock, &uri).await? {
        return Ok(found);
    }
    if kind == MusicKind::Album {
        // An album without a radio of its own: that of its artist.
        let album = clock.albums(from, std::slice::from_ref(&uri)).await;
        let artist = album.first().and_then(|a| a.artists.first());
        if let Some(artist) = artist.and_then(|a| known(&a.uri))
            && let Some(found) = radio_of(from, &clock, &artist).await?
        {
            return Ok(found);
        }
    }
    Err(ServiceError::not_found("Spotify has no radio for this"))
}

async fn radio_of(from: &dyn Catalog, clock: &Clock, seed: &str) -> ServiceResult<Option<String>> {
    match clock.need(from.radio(seed)).await {
        Ok(answer) => {
            if let Some(found) = radio_playlist(&answer) {
                return Ok(Some(found));
            }
        }
        Err(e @ ServiceError::Timeout(_)) => return Err(e),
        Err(e) => tracing::debug!(kind = e.kind(), "Spotify gave no radio playlist"),
    }
    let station = seed.replacen("spotify:", "spotify:station:", 1);
    let context = clock.want(from.context(&station)).await;
    Ok((!songs(&context.tracks).is_empty()).then_some(station))
}

// ---- The Web API's JSON ----

/// The elements of an array at a path of object keys.
fn json_items<'a>(v: &'a Value, path: &[&str]) -> impl Iterator<Item = &'a Value> + use<'a> {
    let found = path.iter().try_fold(v, |v, key| v.get(key));
    found.and_then(Value::as_array).into_iter().flatten()
}

/// The fitting one of the pictures of a Web API object.
pub fn json_picture(images: Option<&Value>, want: u32) -> Option<String> {
    let pictures = images.and_then(Value::as_array).into_iter().flatten();
    let pictures = pictures.filter_map(|i| {
        let width = i.get("width").and_then(Value::as_u64).unwrap_or(0);
        Some((width as u32, text_at(i, &["url"])?))
    });
    best_picture(pictures.collect(), want)
}

/// `GET /me/playlists`.
pub fn web_lists(v: &Value) -> Vec<ListRecord> {
    json_items(v, &["items"])
        .filter_map(|l| {
            let songs = l.get("items").or_else(|| l.get("tracks"));
            let total = songs.and_then(|t| t.get("total")).and_then(Value::as_u64);
            Some(ListRecord {
                uri: of_kind(&text_at(l, &["uri"])?, MusicKind::Playlist)?,
                name: text_at(l, &["name"])?,
                by_spotify: text_at(l, &["owner", "id"]).as_deref() == Some("spotify"),
                length: total.map(|n| n as u32),
                image: json_picture(l.get("images"), ITEM_COVER),
                ..ListRecord::default()
            })
        })
        .collect()
}

/// Songs of a Web API list. The entries of a playlist wrap them.
fn web_songs(v: &Value, path: &[&str], cover: Option<&String>) -> Vec<MusicItem> {
    json_items(v, path)
        .map(|e| e.get("track").or_else(|| e.get("item")).unwrap_or(e))
        .filter_map(|t| parse_item(t, MusicKind::Track))
        .filter(|t| of_kind(&t.uri, MusicKind::Track).is_some())
        .take(MAX_TRACKS)
        .map(|mut t| {
            t.image_url = t.image_url.or_else(|| cover.cloned());
            t
        })
        .collect()
}

fn release_year(v: &Value) -> Option<String> {
    text_at(v, &["release_date"]).and_then(|d| d.get(..4).map(str::to_string))
}

/// `GET /me/tracks`.
pub fn web_liked(v: &Value) -> MusicPage {
    let songs = web_songs(v, &["items"], None);
    let total = v.get("total").and_then(Value::as_u64);
    let total = total.map_or(songs.len(), |n| n as usize);
    MusicPage {
        uri: MusicPage::LIKED.into(),
        title: LIKED_TITLE.into(),
        subtitle: Some(song_count(total)),
        image_url: Some(LIKED_COVER.into()),
        play_uri: (!songs.is_empty()).then(|| MusicPage::LIKED.into()),
        total: Some(total as u32),
        sections: section("", songs).into_iter().collect(),
        ..MusicPage::default()
    }
}

/// `GET /albums/{id}` or `GET /playlists/{id}`.
pub fn web_list(v: &Value, uri: &str) -> Option<MusicPage> {
    let image = json_picture(v.get("images"), ITEM_COVER);
    let holder = if v.get("items").is_some() {
        "items"
    } else {
        "tracks"
    };
    let songs = web_songs(v, &[holder, "items"], image.as_ref());
    let artists: Vec<String> = json_items(v, &["artists"])
        .filter_map(|a| text_at(a, &["name"]))
        .collect();
    let by = if artists.is_empty() {
        text_at(v, &["owner", "display_name"])
    } else {
        Some(artists.join(", "))
    };
    let parts: Vec<String> = by.into_iter().chain(release_year(v)).collect();
    let total = v.get(holder).and_then(|t| t.get("total"));
    let total = total.and_then(Value::as_u64);
    let total = total.unwrap_or(0).max(songs.len() as u64);
    let mut artists = json_items(v, &["artists"]);
    Some(MusicPage {
        uri: uri.into(),
        title: text_at(v, &["name"])?,
        subtitle: (!parts.is_empty()).then(|| parts.join(" • ")),
        image_url: image,
        play_uri: Some(uri.into()),
        artist_uri: artists.next().and_then(|a| text_at(a, &["uri"])),
        total: Some(total as u32),
        sections: section("", songs).into_iter().collect(),
        ..MusicPage::default()
    })
}

/// A later part of `GET /me/tracks` or `GET /playlists/{id}/tracks` under what the first
/// part said of the list.
pub fn web_part(v: &Value, from: u32, uri: &str) -> MusicPage {
    let total = v.get("total").and_then(Value::as_u64);
    let songs = web_songs(v, &["items"], None);
    MusicPage {
        uri: uri.into(),
        from,
        total: total.map(|n| n as u32),
        sections: section("", songs).into_iter().collect(),
        ..MusicPage::default()
    }
}

/// `GET /artists/{id}` with its albums and, where Spotify still gives them,
/// its top tracks.
pub fn web_artist(v: &Value, uri: &str, albums: &Value, top: &Value) -> Option<MusicPage> {
    let mut popular = web_songs(top, &["tracks"], None);
    popular.truncate(MAX_POPULAR);
    let shelf = |single: bool| {
        let mut seen = HashSet::new();
        json_items(albums, &["items"])
            .filter(|a| (text_at(a, &["album_type"]).as_deref() == Some("single")) == single)
            .filter_map(|a| {
                let mut item = parse_item(a, MusicKind::Album)?;
                item.subtitle = release_year(a);
                Some(item)
            })
            .filter(|i| seen.insert(i.title.to_lowercase()))
            .take(MAX_SHELF)
            .collect::<Vec<_>>()
    };
    Some(MusicPage {
        uri: uri.into(),
        title: text_at(v, &["name"])?,
        image_url: json_picture(v.get("images"), ITEM_COVER),
        play_uri: Some(uri.into()),
        sections: [
            section("Popular", popular),
            section("Albums", shelf(false)),
            section("Singles", shelf(true)),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..MusicPage::default()
    })
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    /// A URI of a kind with a readable end.
    pub(crate) fn uri(kind: &str, name: &str) -> String {
        format!("spotify:{kind}:{name:0>22}")
    }

    pub(crate) fn artist(name: &str) -> ArtistRef {
        ArtistRef {
            name: name.into(),
            uri: uri("artist", name),
        }
    }

    /// A Spotify where every URI exists.
    #[derive(Default)]
    pub(crate) struct FakeCatalog {
        pub(crate) lists: Vec<ListRecord>,
        /// Songs of every playlist, album and context.
        pub(crate) songs: Vec<String>,
        pub(crate) calls: AtomicUsize,
        /// Songs never arrive.
        pub(crate) stuck: bool,
        /// There is no radio playlist.
        pub(crate) no_mix: bool,
        pub(crate) who: Mutex<String>,
        pub(crate) played: Vec<String>,
        /// What was saved and queued.
        pub(crate) changes: Mutex<Vec<String>>,
        /// Other releases and the ISRC of some songs.
        pub(crate) releases: HashMap<String, (Vec<String>, &'static str)>,
        /// Neither the library nor records come.
        pub(crate) down: AtomicBool,
        /// Several records at once are answered with none.
        pub(crate) empty: AtomicBool,
        /// The most records asked for at once.
        pub(crate) most: AtomicUsize,
        /// The library takes no changes.
        pub(crate) closed: bool,
        /// Songs whose records were asked for.
        pub(crate) asked: Mutex<Vec<String>>,
        /// Each request for recordings.
        pub(crate) learned: Mutex<Vec<Vec<String>>>,
        /// Songs that Spotify has no record of.
        pub(crate) lost: Vec<String>,
        /// The library is not read to its end.
        pub(crate) cut: bool,
        /// Seconds until the library is there.
        pub(crate) slow: AtomicU64,
        /// Half of the records do not come.
        pub(crate) half: AtomicBool,
        /// Spotify does not want this player to do or see that: `save`, `list`, `new`, `words`,
        /// `podcasts`.
        pub(crate) refused: Mutex<Vec<&'static str>>,
        /// The playlist of the owner that has these lines, with their marks.
        pub(crate) entries: Mutex<Vec<ListEntry>>,
        /// Podcasts name their oldest episode first.
        pub(crate) oldest_first: bool,
        /// An album has two discs with three songs each.
        pub(crate) discs: bool,
        /// The answer with the words of a song.
        pub(crate) words: Option<Value>,
    }

    impl FakeCatalog {
        fn up(&self) -> ServiceResult<()> {
            if self.down.load(Ordering::SeqCst) {
                return Err(ServiceError::unavailable("Spotify did not answer"));
            }
            Ok(())
        }

        fn allow(&self, what: &str) -> ServiceResult<()> {
            if self.refused.lock().unwrap().contains(&what) {
                return Err(ServiceError::not_supported("Spotify does not allow that"));
            }
            self.up()
        }

        fn place(&self, song: &str) -> (u32, u32) {
            let at = self.songs.iter().position(|s| s == song).unwrap_or(0) as u32;
            if self.discs {
                (1 + at / 3, 1 + at % 3)
            } else {
                (1, 1 + at)
            }
        }

        /// All of them, or the first half with a request that failed.
        fn part<T>(&self, mut all: Vec<T>, asked: usize) -> Found<T> {
            let whole = !self.half.load(Ordering::SeqCst);
            if !whole {
                all.truncate(asked.div_ceil(2));
            }
            Found { all, whole }
        }

        fn records(&self, uris: &[String]) -> Vec<TrackRecord> {
            if self.empty.load(Ordering::SeqCst) && uris.len() > 1 {
                return Vec::new();
            }
            let release = |uri: &String| self.releases.get(uri).cloned().unwrap_or_default();
            // The other way round, to see that the order is put right.
            uris.iter()
                .rev()
                .filter(|uri| !self.lost.contains(uri))
                .map(|u| TrackRecord {
                    uri: u.clone(),
                    title: format!("Song {}", &u[u.len() - 2..]),
                    artists: vec![artist("Tom")],
                    album: Some(AlbumRecord {
                        uri: uri("album", "wild"),
                        title: "Wildflowers".into(),
                        image: Some("https://i.scdn.co/image/w".into()),
                        ..AlbumRecord::default()
                    }),
                    duration_ms: Some(1000),
                    alternatives: release(u).0,
                    isrc: Some(release(u).1.to_string()).filter(|isrc| !isrc.is_empty()),
                    disc: self.place(u).0,
                    number: self.place(u).1,
                    ..TrackRecord::default()
                })
                .collect()
        }
    }

    #[async_trait]
    impl Catalog for FakeCatalog {
        fn account(&self) -> String {
            self.who.lock().unwrap().clone()
        }

        async fn lists(&self) -> ServiceResult<Found<ListRecord>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.up()?;
            Ok(self.lists.clone().into())
        }

        async fn list(&self, uri: &str) -> ServiceResult<ListRecord> {
            self.up()?;
            let known = self.lists.iter().find(|l| l.uri == uri);
            let own = known.is_some_and(|l| l.own);
            let plain = |uri: &String| ListEntry {
                uri: uri.clone(),
                ..ListEntry::default()
            };
            let entries = if own {
                self.entries.lock().unwrap().clone()
            } else {
                self.songs.iter().map(plain).collect()
            };
            Ok(ListRecord {
                uri: uri.into(),
                name: known.map_or("Road".into(), |l| l.name.clone()),
                length: Some(entries.len() as u32),
                own,
                entries,
                ..ListRecord::default()
            })
        }

        async fn context(&self, _uri: &str) -> ServiceResult<ContextRecord> {
            Ok(ContextRecord {
                tracks: self.songs.clone(),
                more: false,
            })
        }

        async fn radio(&self, _seed: &str) -> ServiceResult<Value> {
            if self.no_mix {
                return Err(gone());
            }
            Ok(serde_json::json!({"total": 1, "mediaItems": [{"uri": uri("playlist", "mix")}]}))
        }

        async fn tracks(&self, uris: &[String]) -> ServiceResult<Found<TrackRecord>> {
            if self.stuck {
                std::future::pending::<()>().await;
            }
            self.up()?;
            self.asked.lock().unwrap().extend_from_slice(uris);
            Ok(self.part(self.records(uris), uris.len()))
        }

        async fn recordings(&self, uris: &[String]) -> ServiceResult<Vec<TrackRecord>> {
            self.up()?;
            self.most.fetch_max(uris.len(), Ordering::SeqCst);
            self.learned.lock().unwrap().push(uris.to_vec());
            Ok(self.records(uris))
        }

        async fn albums(&self, uris: &[String]) -> ServiceResult<Found<AlbumRecord>> {
            self.up()?;
            let all = uris
                .iter()
                .enumerate()
                .map(|(i, u)| AlbumRecord {
                    uri: u.clone(),
                    title: format!("Album {}", &u[u.len() - 2..]),
                    artists: vec![artist("Tom")],
                    released: (1990 + i as i32, 1, 1),
                    image: None,
                    tracks: self.songs.clone(),
                })
                .collect();
            Ok(self.part(all, uris.len()))
        }

        async fn shows(&self, uris: &[String]) -> ServiceResult<Found<ShowRecord>> {
            self.up()?;
            let mut episodes: Vec<_> = (0..5).map(|n| uri("episode", &n.to_string())).collect();
            if !self.oldest_first {
                episodes.reverse();
            }
            let all = uris.iter().map(|u| ShowRecord {
                uri: u.clone(),
                name: "Made Up Talk".into(),
                publisher: "Somebody".into(),
                image: Some("https://i.scdn.co/image/s".into()),
                episodes: episodes.clone(),
            });
            Ok(all.collect::<Vec<_>>().into())
        }

        async fn episodes(&self, uris: &[String]) -> ServiceResult<Found<EpisodeRecord>> {
            self.up()?;
            let all = uris.iter().map(|u| {
                let number = u[u.len() - 1..].parse().unwrap_or(0);
                EpisodeRecord {
                    uri: u.clone(),
                    title: format!("Talk {number}"),
                    show: Some(ShowRecord {
                        uri: uri("show", "talk"),
                        name: "Made Up Talk".into(),
                        ..ShowRecord::default()
                    }),
                    released: (2026, 1, 1 + number),
                    duration_ms: Some(1_800_000),
                    ..EpisodeRecord::default()
                }
            });
            Ok(all.collect::<Vec<_>>().into())
        }

        async fn podcasts(&self) -> ServiceResult<Vec<String>> {
            self.allow("podcasts")?;
            Ok(vec![uri("show", "talk")])
        }

        async fn change_list(&self, uri: &str, change: &ListChange) -> ServiceResult<()> {
            self.allow("list")?;
            let mut entries = self.entries.lock().unwrap();
            match change {
                ListChange::Add(songs) => {
                    let next = entries.len();
                    entries.extend(songs.iter().enumerate().map(|(n, song)| ListEntry {
                        uri: song.clone(),
                        uid: Some(format!("m{}", next + n)),
                        added: 1000 + (next + n) as i64,
                    }));
                }
                ListChange::Remove { uid, .. } => entries.retain(|e| e.uid != *uid),
            }
            self.changes.lock().unwrap().push(format!("{uri} list"));
            Ok(())
        }

        async fn create_list(&self, _name: &str) -> ServiceResult<String> {
            self.allow("new")?;
            self.changes.lock().unwrap().push("new".into());
            Ok(uri("playlist", "new"))
        }

        async fn lyrics(&self, _uri: &str) -> ServiceResult<Value> {
            self.allow("words")?;
            let none = || ServiceError::not_found("There are no words for this song");
            self.words.clone().ok_or_else(none)
        }

        async fn saved(&self) -> ServiceResult<SavedItems> {
            self.up()?;
            let mut saved = self.songs.clone();
            for change in self.changes.lock().unwrap().iter() {
                match change.split_once(' ') {
                    Some((uri, "true")) => saved.push(uri.to_string()),
                    Some((uri, "false")) => saved.retain(|song| song != uri),
                    _ => {}
                }
            }
            saved.push(uri("album", "wild"));
            // As it was when it was asked for.
            tokio::time::sleep(Duration::from_secs(self.slow.load(Ordering::SeqCst))).await;
            Ok(SavedItems {
                uris: saved,
                whole: !self.cut,
            })
        }

        async fn followed(&self) -> ServiceResult<Vec<String>> {
            self.up()?;
            Ok(vec![uri("artist", "Tom")])
        }

        async fn played(&self) -> ServiceResult<Vec<String>> {
            self.up()?;
            Ok(self.played.clone())
        }

        async fn save(&self, uri: &str, on: bool) -> ServiceResult<()> {
            if self.closed {
                return Err(ServiceError::unavailable("Spotify asks to wait a moment"));
            }
            self.allow("save")?;
            self.changes.lock().unwrap().push(format!("{uri} {on}"));
            Ok(())
        }

        async fn queue(&self, uri: &str) -> ServiceResult<()> {
            self.changes.lock().unwrap().push(format!("{uri} next"));
            Ok(())
        }

        async fn artists(&self, uris: &[String]) -> ServiceResult<Found<ArtistRecord>> {
            self.up()?;
            let all = uris
                .iter()
                .map(|u| ArtistRecord {
                    uri: u.clone(),
                    name: "Tom".into(),
                    image: Some("https://i.scdn.co/image/t".into()),
                    albums: (0..60).map(|i| uri("album", &format!("a{i:02}"))).collect(),
                    singles: vec![uri("album", "s1")],
                    related: vec![uri("artist", "r1")],
                    ..ArtistRecord::default()
                })
                .collect();
            Ok(self.part(all, uris.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeCatalog, uri};
    use super::*;
    use carlink_core::apps::NowPlaying;
    use carlink_core::music::{MusicSort, PageRequest};
    use serde_json::json;
    use std::sync::atomic::Ordering;

    fn songs_of(n: usize) -> Vec<String> {
        (0..n).map(|i| uri("track", &format!("{i:02}"))).collect()
    }

    fn list(name: &str, by_spotify: bool, format: &str) -> ListRecord {
        ListRecord {
            uri: uri("playlist", name),
            name: name.into(),
            by_spotify,
            format: format.into(),
            length: Some(1),
            ..ListRecord::default()
        }
    }

    fn titles(page: &MusicPage) -> Vec<&str> {
        page.sections.iter().map(|s| s.title.as_str()).collect()
    }

    fn names_in(page: &MusicPage, section: usize) -> Vec<&str> {
        let items = &page.sections[section].items;
        items.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn uris_are_made_plain_and_checked() {
        let plain = uri("playlist", "x");
        let old = plain.replace("spotify:", "spotify:user:somebody:");
        assert_eq!(plain_uri(&old), Some((MusicKind::Playlist, plain.clone())));
        assert_eq!(
            plain_uri(&format!("{}?a=b", uri("track", "x"))),
            Some((MusicKind::Track, uri("track", "x")))
        );
        assert!(plain_uri("spotify:start-group:1:Folder").is_none());
        assert!(plain_uri("spotify:local:a:b:c:1").is_none());
        assert!(has_page(MusicPage::HOME) && has_page(MusicPage::LIKED) && has_page(&plain));
        for no in [uri("track", "x"), old, "spotify:user:me".into(), "".into()] {
            assert!(!has_page(&no), "{no}");
        }
    }

    #[test]
    fn the_picture_that_fits_is_taken() {
        let of = |widths: &[u32], want| {
            let all = widths.iter().map(|w| (*w, w.to_string())).collect();
            best_picture(all, want)
        };
        assert_eq!(of(&[640, 300, 64], 300).as_deref(), Some("300"));
        assert_eq!(of(&[64, 2000, 640], 640).as_deref(), Some("640"));
        assert_eq!(of(&[64, 160], 300).as_deref(), Some("160"));
        assert_eq!(of(&[], 300), None);
        assert_eq!(
            picture_url(&[0xab; 20]),
            Some(format!("https://i.scdn.co/image/{}", "ab".repeat(20)))
        );
        assert!(picture_url(&[]).is_none());
    }

    #[tokio::test]
    async fn the_start_page_has_the_lists_in_their_groups() {
        let lists = vec![
            list("Own", false, ""),
            list("Everybody", true, "editorial"),
            list("Daily", true, "daily-mix"),
            list("Own", false, ""),
            list("", false, ""),
        ];
        let from = FakeCatalog {
            lists,
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let page = pages.browse(&from, MusicPage::HOME).await.unwrap();
        assert_eq!(titles(&page), ["", "Made for you", "Your playlists"]);
        let quick = ["Liked Songs", "Own", "Daily", "Everybody"];
        assert_eq!(names_in(&page, 0), quick);
        assert_eq!(page.sections[0].items[0].uri, MusicPage::LIKED);
        assert_eq!(names_in(&page, 1), ["Daily", "Everybody"]);
        assert_eq!(names_in(&page, 2), ["Own"]);
        let daily = &page.sections[1].items[0];
        assert_eq!(daily.subtitle.as_deref(), Some("Spotify • 1 song"));
        // Without a picture of its own it stands for itself.
        assert_eq!(daily.image_url, Some(uri("playlist", "Daily")));

        // The way back asks nothing, and shows what was played since.
        pages.started(&uri("playlist", "Daily"));
        let mut now = parse_now(&uri("album", "wild"));
        pages.heard(&now);
        now.playing = false;
        now.album_uri = Some(uri("album", "other"));
        pages.heard(&now);
        let page = pages.browse(&from, MusicPage::HOME).await.unwrap();
        assert_eq!(from.calls.load(Ordering::Relaxed), 1);
        let recent = page.sections.iter().position(|s| s.title == RECENT);
        assert_eq!(names_in(&page, recent.unwrap()), ["Wildflowers"]);

        // Somebody else sees none of it.
        *from.who.lock().unwrap() = "other".into();
        let page = pages.browse(&from, MusicPage::HOME).await.unwrap();
        assert_eq!(from.calls.load(Ordering::Relaxed), 2);
        assert_eq!(names_in(&page, 0), quick);
    }

    #[tokio::test]
    async fn the_library_and_what_was_played_elsewhere_are_shown() {
        let from = FakeCatalog {
            lists: vec![list("Own", false, "")],
            songs: songs_of(2),
            played: (0..12).map(|i| uri("album", &format!("a{i}"))).collect(),
            ..FakeCatalog::default()
        };
        let home = Pages::default().browse(&from, MusicPage::HOME).await;
        let home = home.unwrap();
        assert_eq!(home.sections[0].items.len(), MAX_QUICK);
        assert_eq!(home.sections[0].items[1].uri, uri("album", "a0"));
        let recent = home.sections.iter().find(|s| s.title == RECENT);
        assert_eq!(recent.unwrap().items[0].uri, uri("album", "a7"));

        let library = Pages::default().browse(&from, MusicPage::LIBRARY).await;
        assert_eq!(names_in(&library.unwrap(), 0)[..2], ["Liked Songs", "Own"]);
        let cover = list_cover(&from, &uri("playlist", "Own")).await.unwrap();
        assert!(!cover.is_empty());
    }

    fn parse_now(album: &str) -> NowPlaying {
        let v = json!({"is_playing": true, "item": {"name": "S",
            "album": {"name": "Wildflowers", "uri": album}}});
        crate::spotify::parse_now_playing(&v, 0).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn everything_that_was_played_is_in_the_recents() {
        for count in [5usize, 7, 12] {
            let mut played: Vec<_> = (0..count)
                .map(|i| uri("album", &format!("{i:02}")))
                .collect();
            played.insert(1, MusicPage::LIKED.into());
            let from = FakeCatalog {
                played: played.clone(),
                ..FakeCatalog::default()
            };
            let pages = Pages::default();
            let uris = |page: &MusicPage| -> Vec<String> {
                let items = page.sections.iter().flat_map(|s| &s.items);
                items.map(|i| i.uri.clone()).collect()
            };
            let page = pages.browse(&from, MusicPage::RECENTS).await.unwrap();
            assert_eq!(page.sections[0].title, "");
            assert_eq!(uris(&page), played, "{count}");

            // What plays now is on top at once, and once only.
            tokio::time::advance(Duration::from_secs(1)).await;
            let mut now = parse_now(&uri("album", "wild"));
            now.context_uri = Some(uri("album", "04"));
            pages.heard(&now);
            now.context_uri = None;
            pages.heard(&now);
            let page = pages.browse(&from, MusicPage::RECENTS).await.unwrap();
            let shown = uris(&page);
            assert_eq!(shown[..2], [uri("album", "wild"), uri("album", "04")]);
            assert_eq!(shown.len(), played.len() + 1);
            // Similar songs after a list are nobody's choice.
            now.origin = Some(carlink_core::music::MusicOrigin::Similar);
            now.album_uri = Some(uri("album", "zz"));
            pages.heard(&now);
            let page = pages.browse(&from, MusicPage::RECENTS).await.unwrap();
            assert_eq!(uris(&page), shown);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_page_is_shown_and_asked_for_anew() {
        let from = FakeCatalog {
            songs: songs_of(2),
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let home = PageRequest::of(MusicPage::HOME);
        assert!(!pages.page(&from, &home).await.unwrap().stale);
        assert!(!pages.page(&from, &home).await.unwrap().stale);
        tokio::time::advance(Duration::from_secs(40)).await;
        assert!(pages.page(&from, &home).await.unwrap().stale);
        assert_eq!(from.calls.load(Ordering::Relaxed), 1);
        let fresh = PageRequest {
            fresh: true,
            ..home.clone()
        };
        assert!(!pages.page(&from, &fresh).await.unwrap().stale);
        assert_eq!(from.calls.load(Ordering::Relaxed), 2);
        assert!(!pages.page(&from, &home).await.unwrap().stale);
        // A change here asks anew by itself.
        pages.library_changed();
        assert!(pages.kept("", MusicPage::LIBRARY).is_none());
    }

    #[tokio::test]
    async fn the_library_can_be_searched_and_put_in_order() {
        use MusicSort::{Added, Own, Title};
        let mut lists = vec![
            list("Zebra", false, ""),
            list("The Road", false, ""),
            list("Alpha", false, ""),
        ];
        for (n, list) in lists.iter_mut().enumerate() {
            list.added = [10, 30, 20][n];
        }
        let from = FakeCatalog {
            lists,
            songs: songs_of(2),
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let ask = |sort, find: &str| PageRequest {
            sort,
            find: find.into(),
            ..PageRequest::of(MusicPage::LIBRARY)
        };
        let page = pages.page(&from, &ask(Own, "")).await.unwrap();
        assert_eq!(
            titles(&page),
            ["Playlists", "Artists", "Albums", "Podcasts"]
        );
        assert_eq!(names_in(&page, 3), ["Made Up Talk"]);
        assert!(page.sorts.contains(&Added));
        let page = pages.page(&from, &ask(Title, "")).await.unwrap();
        let sorted = ["Liked Songs", "Alpha", "The Road", "Zebra"];
        assert_eq!(names_in(&page, 0), sorted);
        let page = pages.page(&from, &ask(Added, "")).await.unwrap();
        let sorted = ["Liked Songs", "The Road", "Alpha", "Zebra"];
        assert_eq!(names_in(&page, 0), sorted);
        let page = pages.page(&from, &ask(Own, "made talk")).await.unwrap();
        assert_eq!((titles(&page), page.total), (vec!["Podcasts"], Some(1)));
        // Spotify may keep the podcasts to itself: the rest is there all the same.
        from.refused.lock().unwrap().push("podcasts");
        let page = Pages::default().browse(&from, MusicPage::LIBRARY).await;
        let page = page.unwrap();
        assert!(!page.incomplete);
        assert_eq!(titles(&page), ["Playlists", "Artists", "Albums"]);
    }

    #[tokio::test]
    async fn a_huge_library_still_fits_into_one_message() {
        let lists = (0..1900).map(|n| ListRecord {
            image: Some(format!("https://i.scdn.co/image/{}", "a".repeat(40))),
            ..list(&format!("A list with a rather long name {n}"), false, "")
        });
        let from = FakeCatalog {
            lists: lists.collect(),
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let page = pages.browse(&from, MusicPage::LIBRARY).await.unwrap();
        let line = serde_json::to_vec(&page).unwrap();
        assert!(line.len() < carlink_core::ipc::MAX_LINE_BYTES * 9 / 10);
        assert!(page.sections[0].items.len() > 500);
        assert!(page.subtitle.is_some(), "it says that something is missing");
        let last = PageRequest {
            find: "name 1899".into(),
            ..PageRequest::of(MusicPage::LIBRARY)
        };
        let page = pages.page(&from, &last).await.unwrap();
        assert_eq!(page.sections[0].items.len(), 1);
    }

    #[tokio::test]
    async fn an_artist_has_shelves() {
        let from = FakeCatalog {
            songs: songs_of(30),
            ..FakeCatalog::default()
        };
        let page = Pages::default()
            .browse(&from, &uri("artist", "Tom"))
            .await
            .unwrap();
        assert!(page.radio);
        assert_eq!(
            titles(&page),
            ["Popular", "Albums", "Singles", "Fans also like"]
        );
        assert_eq!(page.sections[0].items.len(), MAX_POPULAR);
        let albums = &page.sections[1].items;
        assert_eq!(albums.len(), MAX_SHELF);
        // The newest first.
        assert_eq!(albums[0].subtitle.as_deref(), Some("2029"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_comes_in_time_without_what_is_missing() {
        let from = FakeCatalog {
            songs: songs_of(3),
            stuck: true,
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let start = tokio::time::Instant::now();
        let asked = uri("artist", "Tom");
        let page = pages.browse(&from, &asked).await.unwrap();
        assert!(start.elapsed() <= PAGE_TIME + Duration::from_millis(10));
        assert_eq!(titles(&page), ["Albums", "Singles", "Fans also like"]);
        // It is asked for again next time.
        assert!(pages.kept("", &asked).is_none());
    }

    #[tokio::test]
    async fn a_search_gives_songs_artists_and_albums() {
        let from = FakeCatalog {
            songs: songs_of(30),
            ..FakeCatalog::default()
        };
        let found = search(&from, "tom", &[], 5).await.unwrap();
        let count = |k| found.iter().filter(|i| i.kind == k).count();
        assert_eq!(count(MusicKind::Track), 5);
        assert_eq!((count(MusicKind::Artist), count(MusicKind::Album)), (1, 1));
        assert!(found.iter().all(|i| i.image_url.is_some()));
        let only = search(&from, "tom", &[MusicKind::Album], 5).await.unwrap();
        assert_eq!(only.len(), 1);
    }

    #[test]
    fn a_name_with_the_words_comes_before_a_frequent_one() {
        let track = |a: &str| TrackRecord {
            artists: vec![fake::artist(a)],
            ..TrackRecord::default()
        };
        let tracks = [
            track("Once"),
            track("Often"),
            track("Often"),
            track("Petty"),
        ];
        let (artists, _) = derive("petty", &tracks);
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Petty", "Often", "Once"]);
    }

    #[tokio::test]
    async fn a_radio_is_a_playlist_or_a_station() {
        let mut from = FakeCatalog {
            songs: songs_of(3),
            ..FakeCatalog::default()
        };
        let seed = uri("artist", "Tom");
        assert_eq!(radio(&from, &seed).await.unwrap(), uri("playlist", "mix"));
        from.no_mix = true;
        let station = radio(&from, &seed).await.unwrap();
        assert_eq!(station, seed.replace("spotify:", "spotify:station:"));
        from.songs.clear();
        for none in [seed.as_str(), &uri("album", "a"), "spotify:home"] {
            assert!(radio(&from, none).await.is_err());
        }
    }

    #[test]
    fn web_api_pages() {
        let song = json!({"name": "Song", "uri": uri("track", "t"), "duration_ms": 5});
        let images = json!([{"url": "L", "width": 640}, {"url": "M", "width": 300}]);
        let lists = web_lists(&json!({"items": [null,
            {"name": "Mine", "uri": uri("playlist", "p"), "owner": {"id": "me"},
             "images": images, "tracks": {"total": 7}}]}));
        assert_eq!(lists.len(), 1);
        assert_eq!((lists[0].length, lists[0].by_spotify), (Some(7), false));
        assert_eq!(lists[0].image.as_deref(), Some("M"));

        let liked = web_liked(&json!({"total": 900, "items": [{"track": song}, {"track": null}]}));
        assert_eq!(liked.subtitle.as_deref(), Some("900 songs"));
        assert_eq!(liked.sections[0].items.len(), 1);

        let asked = uri("album", "a");
        let album = json!({"name": "Album", "images": images, "release_date": "1994-11-01",
            "artists": [{"name": "Tom", "uri": uri("artist", "Tom")}], "tracks": {"items": [song]}});
        let album = web_list(&album, &asked).unwrap();
        assert_eq!(album.subtitle.as_deref(), Some("Tom • 1994"));
        assert_eq!(album.sections[0].title, "");
        assert_eq!(album.sections[0].items[0].image_url.as_deref(), Some("M"));
        // The newer shape of a playlist.
        let list = json!({"name": "P", "items": {"items": [{"item": song}]}});
        assert_eq!(web_list(&list, &asked).unwrap().sections.len(), 1);
        assert!(web_list(&json!({}), &asked).is_none());

        let albums = json!({"items": [
            {"name": "One", "uri": uri("album", "1"), "album_type": "album", "release_date": "2001"},
            {"name": "Two", "uri": uri("album", "2"), "album_type": "single"}]});
        let page = web_artist(&json!({"name": "Tom"}), &asked, &albums, &Value::Null).unwrap();
        assert_eq!(titles(&page), ["Albums", "Singles"]);
        assert_eq!(page.sections[0].items[0].subtitle.as_deref(), Some("2001"));
    }
}
