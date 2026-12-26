//! [`Catalog`] on the librespot session. Only compiled with the cargo feature
//! `librespot`.
//!
//! The same requests as librespot's own, but songs, albums and artists are
//! asked for many at a time. The records are read field by field: what is
//! missing stays empty and never costs the rest. The library (likes, saved
//! albums, followed artists and podcasts) and the queue are not in librespot; their
//! messages are small and written here by hand. Playlists are changed in `changes`.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use carlink_core::apps::{MusicKind, MusicPage};
use carlink_core::{ServiceError, ServiceResult};
use futures_util::StreamExt;
use futures_util::stream;
use librespot_core::error::ErrorKind;
use librespot_core::{Error, Session, SpotifyId, SpotifyUri};
use librespot_protocol::context::Context;
use librespot_protocol::extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery};
use librespot_protocol::extension_kind::ExtensionKind;
use librespot_protocol::metadata as wire;
use librespot_protocol::playlist4_external::{ListAttributes, MetaItem, SelectedListContent};
use protobuf::{CodedInputStream, CodedOutputStream, Message};
use reqwest::Method;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::spotify_pages::{
    AlbumRecord, ArtistRecord, ArtistRef, Catalog, ContextRecord, EpisodeRecord, Found, ITEM_COVER,
    ListChange, ListRecord, SavedItems, ShowRecord, TrackRecord, best_picture, picture_url,
    plain_uri, played_lists,
};
use crate::spotify_pictures::picture_address;

mod changes;
mod library;
mod rights;

pub(crate) use library::Saved;
use library::{Part, Source};
use rights::Rights;

/// Records in one request.
const BATCH: usize = 50;
/// Requests at the same time.
const SIDE_BY_SIDE: usize = 6;
/// Pause before a request for records that failed is sent once more.
const ONCE_MORE: Duration = Duration::from_millis(500);
/// Playlists read from the library, with its folders.
const MAX_LISTS: usize = 2000;

/// Media type of the messages of the library.
const LIBRARY_TYPE: &str = "application/vnd.collection-v2.spotify.proto";
/// The set of the library with the liked songs and the saved albums.
const SAVED: &str = "collection";
/// The set with the followed artists.
const FOLLOWED: &str = "artist";
/// The set with the followed podcasts. ASSUMED: named like the one of the artists.
const PODCASTS: &str = "show";
/// Entries in one page of the library.
const LIBRARY_PAGE: i32 = 300;
/// Lists asked for that were played last.
const MAX_PLAYED: usize = 50;

/// The session, asked on the runtime of the device thread.
pub(crate) struct SessionCatalog {
    session: Session,
    runtime: Handle,
    /// The liked songs and saved albums. They outlive the session.
    saved: Arc<Saved>,
}

/// One line of the library.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    at: i64,
    uri: String,
    gone: bool,
}

/// What the library answers to a question for a page or for changes.
#[derive(Debug, Default)]
struct Answer {
    entries: Vec<Entry>,
    /// The next page.
    next: String,
    /// Where later changes begin.
    mark: String,
    /// The changes since the mark are all here.
    possible: bool,
}

impl Answer {
    /// Not even a library without songs answers like this: it still has a mark.
    fn is_nothing(&self) -> bool {
        self.entries.is_empty() && self.next.is_empty() && self.mark.is_empty()
    }
}

/// A request that ends when nobody waits for it any more.
struct Job<T>(JoinHandle<T>);

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Spotify was there and did not want the question.
fn is_refusal(e: &Error) -> bool {
    matches!(
        e.kind,
        ErrorKind::NotFound
            | ErrorKind::PermissionDenied
            | ErrorKind::FailedPrecondition
            | ErrorKind::InvalidArgument
            | ErrorKind::OutOfRange
            | ErrorKind::Unimplemented
    )
}

/// For a request that is about nothing that could be missing: no such address is a refusal.
fn never_missing(mut e: Error) -> Error {
    if e.kind == ErrorKind::NotFound {
        e.kind = ErrorKind::Unimplemented;
    }
    e
}

fn in_words(e: &Error) -> ServiceError {
    match e.kind {
        ErrorKind::NotFound => ServiceError::not_found("Spotify does not have that"),
        ErrorKind::ResourceExhausted => ServiceError::unavailable("Spotify asks to wait a moment"),
        _ if is_refusal(e) => ServiceError::not_supported("Spotify does not allow that here"),
        _ => ServiceError::unavailable("Spotify did not answer"),
    }
}

impl SessionCatalog {
    /// To be called on the device thread.
    pub(crate) fn new(session: Session, saved: Arc<Saved>) -> Self {
        Self {
            session,
            runtime: Handle::current(),
            saved,
        }
    }

    /// The URI librespot knows a context by.
    pub(crate) fn context_uri(&self, uri: &str) -> String {
        if uri == MusicPage::LIKED {
            format!("spotify:user:{}:collection", self.session.username())
        } else {
            uri.to_string()
        }
    }

    async fn ask<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, Error>> + Send + 'static,
    ) -> ServiceResult<T> {
        let mut job = Job(self.runtime.spawn(work));
        match (&mut job.0).await {
            Ok(Ok(got)) => Ok(got),
            Ok(Err(e)) => {
                // Only the kind: the text can name the account.
                tracing::debug!(kind = ?e.kind, "Spotify request failed");
                Err(in_words(&e))
            }
            Err(_) => Err(ServiceError::unavailable("Spotify is not connected")),
        }
    }

    /// Records of one kind, each with the URI it was asked by.
    async fn records<M: Message>(
        &self,
        kind: ExtensionKind,
        uris: &[String],
    ) -> ServiceResult<Found<(String, M)>> {
        let session = self.session.clone();
        let batches: Vec<Vec<String>> = uris.chunks(BATCH).map(<[String]>::to_vec).collect();
        let (raw, whole) = self
            .ask(async move {
                let answers: Vec<_> = stream::iter(batches)
                    .map(|uris| batch(session.clone(), kind, uris))
                    .buffered(SIDE_BY_SIDE)
                    .collect()
                    .await;
                joined(answers)
            })
            .await?;
        Ok(Found {
            all: parsed(raw),
            whole,
        })
    }

    fn rights(&self) -> Rights {
        let catalogue = self.session.get_user_attribute("catalogue");
        Rights {
            country: self.session.country(),
            catalogue: catalogue.unwrap_or_else(|| "premium".into()),
            unix_s: carlink_core::time::unix_ms() / 1000,
        }
    }

    /// URIs of a small set of the library, the last one first.
    async fn set(&self, set: &'static str) -> ServiceResult<Vec<String>> {
        let mut all = Part::new(0);
        all.go_on(self, set).await?;
        Ok(all.uris())
    }
}

/// Reads records of one kind.
fn read_all<M, T>(found: Found<(String, M)>, read: impl Fn(String, &M) -> T) -> Found<T> {
    let all = found
        .all
        .into_iter()
        .map(|(uri, record)| read(uri, &record));
    Found {
        all: all.collect(),
        whole: found.whole,
    }
}

/// The library, asked through the session.
#[async_trait]
impl Source for SessionCatalog {
    async fn page(&self, set: &'static str, next: &str) -> ServiceResult<Option<Answer>> {
        let session = self.session.clone();
        let next = next.to_string();
        self.ask(async move {
            let asked = library_page(&session.username(), set, &next)?;
            match send_library(&session, "/collection/v2/paging", &asked).await {
                Err(e) if is_refusal(&e) => Ok(None),
                Err(e) => Err(e),
                Ok(answer) => read_library(&answer, false).map(Some),
            }
        })
        .await
    }

    async fn changes(&self, mark: &str) -> ServiceResult<Answer> {
        let session = self.session.clone();
        let mark = mark.to_string();
        self.ask(async move {
            let asked = library_since(&session.username(), SAVED, &mark)?;
            match send_library(&session, "/collection/v2/delta", &asked).await {
                // It answers, but not this question: then all of it has to be read.
                Err(e) if is_refusal(&e) => Ok(Answer::default()),
                Err(e) => Err(e),
                Ok(answer) => Ok(read_library(&answer, true).unwrap_or_default()),
            }
        })
        .await
    }
}

/// The records that can be read.
fn parsed<M: Message>(raw: Vec<(String, Vec<u8>)>) -> Vec<(String, M)> {
    raw.into_iter()
        .filter_map(|(uri, bytes)| Some((uri, M::parse_from_bytes(&bytes).ok()?)))
        .collect()
}

/// Many records in one request, or one by one when Spotify refuses that or gives none.
async fn batch(
    session: Session,
    kind: ExtensionKind,
    uris: Vec<String>,
) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut together = request(&session, kind, &uris).await;
    if together.as_ref().is_err_and(|e| !is_refusal(e)) {
        // One lost answer shall not cost a part of the page.
        tokio::time::sleep(ONCE_MORE).await;
        together = request(&session, kind, &uris).await;
    }
    if uris.len() < 2 || !one_by_one(&together) {
        return together;
    }
    let single = uris.into_iter().map(|uri| {
        let session = session.clone();
        async move { request(&session, kind, &[uri]).await }
    });
    let answers = stream::iter(single).buffered(SIDE_BY_SIDE).collect().await;
    // What is missing of these is asked for again with the next page.
    joined(answers).map(|(found, _)| found)
}

/// Whether it is worth asking for each record alone. A connection that fails would only fail
/// many times, and each request counts towards the limit that the music shares.
fn one_by_one<T>(together: &Result<Vec<T>, Error>) -> bool {
    match together {
        Ok(found) => found.is_empty(),
        Err(e) => is_refusal(e),
    }
}

/// What several requests found, and whether none of them failed. An error only when nothing
/// was found and one of them failed.
fn joined<T>(answers: Vec<Result<Vec<T>, Error>>) -> Result<(Vec<T>, bool), Error> {
    let mut found = Vec::new();
    let mut failed = None;
    for answer in answers {
        match answer {
            Ok(some) => found.extend(some),
            Err(e) if e.kind == ErrorKind::NotFound => {}
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) if found.is_empty() => Err(e),
        failed => Ok((found, failed.is_none())),
    }
}

async fn request(
    session: &Session,
    kind: ExtensionKind,
    uris: &[String],
) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let entity = |uri: &String| EntityRequest {
        entity_uri: uri.clone(),
        query: vec![ExtensionQuery {
            extension_kind: kind.into(),
            ..ExtensionQuery::default()
        }],
        ..EntityRequest::default()
    };
    let asked = BatchedEntityRequest {
        entity_request: uris.iter().map(entity).collect(),
        ..BatchedEntityRequest::default()
    };
    let answer = session.spclient().get_extended_metadata(asked).await?;
    let data = answer
        .extended_metadata
        .into_iter()
        .flat_map(|of_kind| of_kind.extension_data);
    Ok(data
        .filter_map(|mut one| {
            let value = one.extension_data.take()?.value;
            let uri = match uris {
                [only] if one.entity_uri.is_empty() => only.clone(),
                _ => one.entity_uri,
            };
            (!value.is_empty()).then_some((uri, value))
        })
        .collect())
}

async fn send_library(session: &Session, path: &str, body: &[u8]) -> Result<Vec<u8>, Error> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(LIBRARY_TYPE));
    headers.insert(ACCEPT, HeaderValue::from_static(LIBRARY_TYPE));
    let client = session.spclient();
    let sent = client.request(&Method::POST, path, Some(headers), Some(body));
    Ok(sent.await?.to_vec())
}

fn message(
    write: impl FnOnce(&mut CodedOutputStream<'_>) -> protobuf::Result<()>,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    {
        let mut out = CodedOutputStream::vec(&mut bytes);
        write(&mut out)?;
        out.flush()?;
    }
    Ok(bytes)
}

/// `PageRequest`: user, set, token of the page, entries in it.
fn library_page(who: &str, set: &str, next: &str) -> Result<Vec<u8>, Error> {
    message(|out| {
        out.write_string(1, who)?;
        out.write_string(2, set)?;
        if !next.is_empty() {
            out.write_string(3, next)?;
        }
        out.write_int32(4, LIBRARY_PAGE)
    })
}

/// `DeltaRequest`: user, set, mark.
fn library_since(who: &str, set: &str, mark: &str) -> Result<Vec<u8>, Error> {
    message(|out| {
        out.write_string(1, who)?;
        out.write_string(2, set)?;
        out.write_string(3, mark)
    })
}

/// `WriteRequest` with one entry: its URI, when it was added, whether it goes.
fn library_change(
    who: &str,
    set: &str,
    uri: &str,
    on: bool,
    unix_s: i32,
    id: &str,
) -> Result<Vec<u8>, Error> {
    let entry = message(|out| {
        out.write_string(1, uri)?;
        out.write_int32(2, unix_s)?;
        out.write_bool(3, !on)
    })?;
    message(|out| {
        out.write_string(1, who)?;
        out.write_string(2, set)?;
        out.write_bytes(3, &entry)?;
        out.write_string(4, id)
    })
}

/// Reads a `PageResponse`, or a `DeltaResponse` for `changes`: its entries have another
/// number there.
fn read_library(bytes: &[u8], changes: bool) -> Result<Answer, Error> {
    let mut answer = Answer::default();
    let mut input = CodedInputStream::from_bytes(bytes);
    while let Some(tag) = input.read_raw_tag_or_eof()? {
        match (tag, changes) {
            // delta_update_possible = 1
            (8, true) => answer.possible = input.read_bool()?,
            // items = 1, or 2
            (10, false) | (18, true) => {
                let entry = input.read_bytes()?;
                let mut input = CodedInputStream::from_bytes(&entry);
                let (mut uri, mut at, mut gone) = (String::new(), 0, false);
                while let Some(tag) = input.read_raw_tag_or_eof()? {
                    match tag {
                        10 => uri = input.read_string()?,
                        16 => at = input.read_int64()?,
                        24 => gone = input.read_bool()?,
                        other => skip(&mut input, other)?,
                    }
                }
                if !uri.is_empty() {
                    answer.entries.push(Entry { at, uri, gone });
                }
            }
            // next_page_token = 2
            (18, false) => answer.next = input.read_string()?,
            // sync_token = 3
            (26, _) => answer.mark = input.read_string()?,
            (other, _) => skip(&mut input, other)?,
        }
    }
    Ok(answer)
}

fn skip(input: &mut CodedInputStream<'_>, tag: u32) -> Result<(), Error> {
    match tag & 7 {
        0 => input.read_raw_varint64().map(drop)?,
        1 => input.skip_raw_bytes(8)?,
        2 => {
            let length = input.read_raw_varint32()?;
            input.skip_raw_bytes(length)?;
        }
        5 => input.skip_raw_bytes(4)?,
        _ => return Err(Error::invalid_argument("not a library message")),
    }
    Ok(())
}

fn uri_of(kind: &str, gid: &[u8]) -> Option<String> {
    let id = SpotifyId::from_raw(gid).ok()?.to_base62().ok()?;
    Some(format!("spotify:{kind}:{id}"))
}

fn artist_refs(artists: &[wire::Artist]) -> Vec<ArtistRef> {
    let named = artists.iter().filter(|a| !a.name().is_empty());
    named
        .map(|a| ArtistRef {
            name: a.name().into(),
            uri: uri_of("artist", a.gid()).unwrap_or_default(),
        })
        .collect()
}

fn image(group: &wire::ImageGroup, single: &[wire::Image]) -> Option<String> {
    let images = if group.image.is_empty() {
        single
    } else {
        &group.image
    };
    let images = images.iter().filter_map(|i| {
        let width = match (i.width(), i.size()) {
            (known @ 1.., _) => known.unsigned_abs(),
            (_, wire::image::Size::SMALL) => 64,
            (_, wire::image::Size::DEFAULT) => 300,
            (_, wire::image::Size::LARGE) => 640,
            (_, wire::image::Size::XLARGE) => 1000,
        };
        Some((width, picture_url(i.file_id())?))
    });
    best_picture(images.collect(), ITEM_COVER)
}

fn album(uri: String, a: &wire::Album) -> AlbumRecord {
    AlbumRecord {
        uri,
        title: a.name().into(),
        artists: artist_refs(&a.artist),
        released: (a.date.year(), a.date.month(), a.date.day()),
        image: image(&a.cover_group, &a.cover),
        tracks: a
            .disc
            .iter()
            .flat_map(|d| &d.track)
            .filter_map(|t| uri_of("track", t.gid()))
            .collect(),
    }
}

/// An ISRC as every record writes it: with or without dashes it is the same.
fn plain_isrc(text: &str) -> Option<String> {
    let letters = text.chars().filter(char::is_ascii_alphanumeric);
    let plain: String = letters.map(|c| c.to_ascii_uppercase()).collect();
    (plain.len() == 12).then_some(plain)
}

fn track(uri: String, t: &wire::Track, rights: &Rights) -> TrackRecord {
    let of = t.album.as_ref();
    let own = uri_of("track", t.gid()).filter(|own| *own != uri);
    let others = t.alternative.iter();
    let others = others.filter_map(|a| uri_of("track", a.gid()));
    let isrc = t.external_id.iter().find(|id| id.type_() == "isrc");
    TrackRecord {
        // Spotify may answer with the record of another release.
        alternatives: own.into_iter().chain(others).collect(),
        isrc: isrc.and_then(|id| plain_isrc(id.id())),
        uri,
        title: t.name().into(),
        artists: artist_refs(&t.artist),
        album: of.map(|a| album(uri_of("album", a.gid()).unwrap_or_default(), a)),
        duration_ms: u64::try_from(t.duration()).ok().filter(|d| *d > 0),
        explicit: t.explicit(),
        gone: rights.track(t),
        number: u32::try_from(t.number()).unwrap_or(0),
        disc: u32::try_from(t.disc_number()).unwrap_or(0),
    }
}

fn show(uri: String, s: &wire::Show) -> ShowRecord {
    ShowRecord {
        uri,
        name: s.name().into(),
        publisher: s.publisher().into(),
        image: image(&s.cover_image, &[]),
        episodes: s
            .episode
            .iter()
            .filter_map(|e| uri_of("episode", e.gid()))
            .collect(),
    }
}

fn episode(uri: String, e: &wire::Episode, rights: &Rights) -> EpisodeRecord {
    let day = &e.publish_time;
    let of = e.show.as_ref();
    EpisodeRecord {
        uri,
        title: e.name().into(),
        show: of.map(|s| show(uri_of("show", s.gid()).unwrap_or_default(), s)),
        released: (day.year(), day.month(), day.day()),
        duration_ms: u64::try_from(e.duration()).ok().filter(|d| *d > 0),
        image: image(&e.cover_image, &[]),
        explicit: e.explicit(),
        gone: rights.episode(e),
    }
}

fn artist(uri: String, a: &wire::Artist, country: &str) -> ArtistRecord {
    let top = [country, ""]
        .iter()
        .find_map(|c| a.top_track.iter().find(|t| t.country() == *c))
        .or_else(|| a.top_track.first());
    // The first of a group is the release on sale now.
    let releases = |groups: &[wire::AlbumGroup]| {
        let now = groups.iter().filter_map(|g| g.album.first());
        now.filter_map(|a| uri_of("album", a.gid())).collect()
    };
    ArtistRecord {
        uri,
        name: a.name().into(),
        image: image(&a.portrait_group, &a.portrait),
        top_tracks: top
            .iter()
            .flat_map(|t| &t.track)
            .filter_map(|t| uri_of("track", t.gid()))
            .collect(),
        albums: releases(&a.album_group),
        singles: releases(&a.single_group),
        related: a
            .related
            .iter()
            .filter_map(|r| uri_of("artist", r.gid()))
            .collect(),
    }
}

fn list(uri: String, about: &ListAttributes, owner: &str, length: i32) -> ListRecord {
    let sizes = about.picture_size.iter().filter_map(|p| {
        let width = match p.target_name() {
            "small" => 60,
            "default" => 300,
            "large" => 640,
            "xlarge" => 1000,
            _ => 0,
        };
        Some((width, picture_address(p.url())?.to_string()))
    });
    ListRecord {
        uri,
        name: about.name().into(),
        by_spotify: owner == "spotify",
        format: about.format().into(),
        length: u32::try_from(length).ok().filter(|n| *n > 0),
        image: best_picture(sizes.collect(), ITEM_COVER).or_else(|| picture_url(about.picture())),
        ..ListRecord::default()
    }
}

/// The playlists of a library. Folders are passed over, what is in them is
/// not.
fn lists(library: &SelectedListContent, who: &str) -> Vec<ListRecord> {
    // The owner sees a list that others may change too, but not whether it can be changed
    // when Spotify leaves that out.
    let own = |meta: &MetaItem| {
        let may = meta.capabilities.as_ref();
        let may = may.is_none_or(|may| may.can_edit_items.unwrap_or(true));
        meta.owner_username() == who && may
    };
    let about = &library.contents.meta_items;
    library
        .contents
        .items
        .iter()
        .zip(about)
        .filter_map(|(item, meta)| {
            let (kind, uri) = plain_uri(item.uri())?;
            (kind == MusicKind::Playlist).then(|| ListRecord {
                own: own(meta),
                added: item.attributes.timestamp(),
                ..list(uri, &meta.attributes, meta.owner_username(), meta.length())
            })
        })
        .collect()
}

fn context(found: &Context) -> ContextRecord {
    let tracks = found.pages.iter().flat_map(|p| &p.tracks);
    ContextRecord {
        tracks: tracks
            .filter_map(|t| match t.uri() {
                "" => uri_of("track", t.gid()),
                uri => Some(uri.to_string()),
            })
            .collect(),
        more: found
            .pages
            .iter()
            .any(|p| p.tracks.is_empty() || !p.next_page_url().is_empty()),
    }
}

#[async_trait]
impl Catalog for SessionCatalog {
    fn account(&self) -> String {
        self.session.username()
    }

    async fn lists(&self) -> ServiceResult<Found<ListRecord>> {
        let session = self.session.clone();
        self.ask(async move {
            let (parts, whole) = changes::library(&session).await?;
            let who = session.username();
            let all = parts.iter().flat_map(|part| lists(part, &who)).collect();
            Ok(Found { all, whole })
        })
        .await
    }

    async fn list(&self, uri: &str) -> ServiceResult<ListRecord> {
        let session = self.session.clone();
        let uri = uri.to_string();
        self.ask(async move {
            let (found, whole) = changes::read(&session, &uri).await?;
            let owner = found.owner_username();
            let may = found.capabilities.as_ref();
            let may = may.is_none_or(|may| may.can_edit_items.unwrap_or(true));
            Ok(ListRecord {
                own: owner == session.username() && may,
                entries: changes::entries(&found),
                cut: !whole,
                ..list(uri, &found.attributes, owner, found.length())
            })
        })
        .await
    }

    async fn context(&self, uri: &str) -> ServiceResult<ContextRecord> {
        let session = self.session.clone();
        let uri = self.context_uri(uri);
        self.ask(async move { Ok(context(&session.spclient().get_context(&uri).await?)) })
            .await
    }

    async fn radio(&self, seed: &str) -> ServiceResult<Value> {
        let session = self.session.clone();
        let seed = seed.to_string();
        self.ask(async move {
            let seed = SpotifyUri::from_uri(&seed)?;
            let answer = session.spclient().get_radio_for_track(&seed).await?;
            Ok(serde_json::from_slice(&answer).unwrap_or_default())
        })
        .await
    }

    async fn tracks(&self, uris: &[String]) -> ServiceResult<Found<TrackRecord>> {
        let rights = self.rights();
        let found = self.records(ExtensionKind::TRACK_V4, uris).await?;
        Ok(read_all(found, |uri, t| track(uri, t, &rights)))
    }

    async fn recordings(&self, uris: &[String]) -> ServiceResult<Vec<TrackRecord>> {
        let session = self.session.clone();
        let uris = uris.to_vec();
        let raw = self.ask(async move { request(&session, ExtensionKind::TRACK_V4, &uris).await });
        let found = parsed(raw.await?).into_iter();
        let rights = self.rights();
        Ok(found.map(|(uri, t)| track(uri, &t, &rights)).collect())
    }

    async fn albums(&self, uris: &[String]) -> ServiceResult<Found<AlbumRecord>> {
        let found = self.records(ExtensionKind::ALBUM_V4, uris).await?;
        Ok(read_all(found, album))
    }

    async fn artists(&self, uris: &[String]) -> ServiceResult<Found<ArtistRecord>> {
        let country = self.session.country();
        let found = self.records(ExtensionKind::ARTIST_V4, uris).await?;
        Ok(read_all(found, |uri, a| artist(uri, a, &country)))
    }

    async fn shows(&self, uris: &[String]) -> ServiceResult<Found<ShowRecord>> {
        let found = self.records(ExtensionKind::SHOW_V4, uris).await?;
        Ok(read_all(found, show))
    }

    async fn episodes(&self, uris: &[String]) -> ServiceResult<Found<EpisodeRecord>> {
        let rights = self.rights();
        let found = self.records(ExtensionKind::EPISODE_V4, uris).await?;
        Ok(read_all(found, |uri, e| episode(uri, e, &rights)))
    }

    async fn saved(&self) -> ServiceResult<SavedItems> {
        self.saved.items(&self.account(), self).await
    }

    async fn followed(&self) -> ServiceResult<Vec<String>> {
        self.set(FOLLOWED).await
    }

    async fn podcasts(&self) -> ServiceResult<Vec<String>> {
        self.set(PODCASTS).await
    }

    async fn save(&self, uri: &str, on: bool) -> ServiceResult<()> {
        let session = self.session.clone();
        let asked = uri.to_string();
        let set = match plain_uri(uri) {
            Some((MusicKind::Playlist, _)) => {
                let follow = async move { changes::follow(&session, &asked, on).await };
                let follow = async move { follow.await.map_err(never_missing) };
                return self.ask(follow).await;
            }
            Some((MusicKind::Track | MusicKind::Album, _)) => SAVED,
            Some((MusicKind::Artist, _)) => FOLLOWED,
            Some((MusicKind::Show, _)) => PODCASTS,
            _ => return Err(ServiceError::invalid("This cannot be saved")),
        };
        let sending = self.saved.sending();
        self.ask(async move {
            let now = carlink_core::time::unix_ms();
            let unix_s = i32::try_from(now / 1000).unwrap_or(i32::MAX);
            let id = &crate::encode::sha256_hex(format!("{asked}{now}").as_bytes())[..16];
            let body = library_change(&session.username(), set, &asked, on, unix_s, id)?;
            send_library(&session, "/collection/v2/write", &body)
                .await
                .map(drop)
                .map_err(never_missing)
        })
        .await?;
        if set != SAVED {
            // The liked songs did not change.
            sending.elsewhere();
            return Ok(());
        }
        let at = i64::try_from(carlink_core::time::unix_ms() / 1000).unwrap_or(i64::MAX);
        let (uri, gone) = (uri.to_string(), !on);
        sending.done(self.account(), Entry { at, uri, gone });
        Ok(())
    }

    async fn change_list(&self, uri: &str, change: &ListChange) -> ServiceResult<()> {
        let (session, uri, change) = (self.session.clone(), uri.to_string(), change.clone());
        self.ask(async move { changes::change(&session, &uri, &change).await })
            .await
    }

    async fn create_list(&self, name: &str) -> ServiceResult<String> {
        let (session, name) = (self.session.clone(), name.to_string());
        let made = self.ask(async move {
            let uri = changes::create(&session, &name).await;
            let uri = uri.map_err(never_missing)?;
            // Without a place in the library nobody would find it again.
            let follow = changes::follow(&session, &uri, true).await;
            follow.map_err(never_missing).map(|()| uri)
        });
        let (kind, uri) = plain_uri(&made.await?).unwrap_or_default();
        if kind != MusicKind::Playlist || uri.is_empty() {
            return Err(ServiceError::backend("Spotify made no playlist"));
        }
        Ok(uri)
    }

    async fn lyrics(&self, uri: &str) -> ServiceResult<Value> {
        let session = self.session.clone();
        let uri = uri.to_string();
        self.ask(async move {
            let id = SpotifyId::try_from(&SpotifyUri::from_uri(&uri)?)?;
            let answer = session.spclient().get_lyrics(&id).await?;
            Ok(serde_json::from_slice(&answer).unwrap_or_default())
        })
        .await
    }

    async fn played(&self) -> ServiceResult<Vec<String>> {
        let session = self.session.clone();
        self.ask(async move {
            let who = session.username();
            let path = format!(
                "/recently-played/v3/user/{who}/recently-played?format=json&offset=0&limit={MAX_PLAYED}&filter=default"
            );
            let answer = session
                .spclient()
                .request_as_json(&Method::GET, &path, None, None)
                .await?;
            let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
            Ok(played_lists(&answer))
        })
        .await
    }

    async fn queue(&self, uri: &str) -> ServiceResult<()> {
        let session = self.session.clone();
        let command = serde_json::json!({"command": {
            "endpoint": "add_to_queue",
            "track": {"uri": uri, "metadata": {"is_queued": "true"}, "provider": "queue"},
        }});
        self.ask(async move {
            let here = session.device_id();
            let path = format!("/connect-state/v1/player/command/from/{here}/to/{here}");
            let body = command.to_string();
            session
                .spclient()
                .request_as_json(&Method::POST, &path, None, Some(&body))
                .await
                .map(drop)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_protocol::context_page::ContextPage;
    use librespot_protocol::context_track::ContextTrack;
    use librespot_protocol::playlist4_external::{Item, ListItems, MetaItem};

    fn cover(width: i32, id: u8) -> wire::Image {
        let mut image = wire::Image::new();
        image.set_width(width);
        image.set_file_id(vec![id; 20]);
        image
    }

    #[test]
    fn songs_albums_and_artists_are_read() {
        let mut by = wire::Artist::new();
        by.set_name("Tom".into());
        by.set_gid(vec![1; 16]);
        let mut on = wire::Album::new();
        on.set_name("Wildflowers".into());
        on.set_gid(vec![2; 16]);
        on.artist.push(by.clone());
        let mut covers = wire::ImageGroup::new();
        covers.image = vec![cover(64, 1), cover(300, 2), cover(640, 3)];
        on.cover_group = Some(covers).into();
        let mut song = wire::Track::new();
        song.set_name("Song".into());
        song.set_gid(vec![3; 16]);
        song.set_duration(1000);
        song.artist.push(by.clone());
        let mut other = wire::Track::new();
        other.set_gid(vec![4; 16]);
        song.alternative.push(other);
        for (kind, id) in [("upc", "1"), ("isrc", "us-aaa-00-00001")] {
            let mut number = wire::ExternalId::new();
            number.set_type(kind.into());
            number.set_id(id.into());
            song.external_id.push(number);
        }
        song.album = Some(on.clone()).into();

        let rights = Rights {
            country: "US".into(),
            catalogue: "premium".into(),
            unix_s: 0,
        };
        song.set_explicit(true);
        song.set_number(7);
        song.set_disc_number(2);
        let read = track("u".into(), &song, &rights);
        assert!(read.explicit && !read.gone);
        assert_eq!((read.number, read.disc), (7, 2));
        assert_eq!((read.uri.as_str(), read.duration_ms), ("u", Some(1000)));
        assert_eq!(read.artists[0].name, "Tom");
        assert_eq!(read.isrc.as_deref(), Some("USAAA0000001"));
        let others = [vec![3; 16], vec![4; 16]].map(|id| uri_of("track", &id).unwrap());
        assert_eq!(read.alternatives, others);
        let itself = track(others[0].clone(), &song, &rights);
        assert_eq!(itself.alternatives, others[1..]);
        let its_album = read.album.unwrap();
        assert_eq!(its_album.image, picture_url(&[2; 20]));
        assert_eq!(Some(its_album.uri), uri_of("album", &[2; 16]));

        let mut disc = wire::Disc::new();
        disc.track.push(song.clone());
        on.disc.push(disc);
        assert_eq!(album("a".into(), &on).tracks.len(), 1);

        let mut group = wire::AlbumGroup::new();
        group.album = vec![on.clone(), on];
        by.album_group.push(group);
        for country in ["US", "DE"] {
            let mut top = wire::TopTracks::new();
            top.set_country(country.into());
            top.track = vec![song.clone(); if country == "DE" { 2 } else { 1 }];
            by.top_track.push(top);
        }
        let read = artist("t".into(), &by, "DE");
        assert_eq!((read.albums.len(), read.top_tracks.len()), (1, 2));
        assert_eq!(artist("t".into(), &by, "FR").top_tracks.len(), 1);

        // An empty record is no trouble.
        let empty = track("e".into(), &wire::Track::new(), &rights);
        assert_eq!((empty.title.as_str(), empty.album), ("", None));
    }

    #[test]
    fn a_library_is_read_without_its_folders() {
        let id = "0".repeat(22);
        let mut library = SelectedListContent::new();
        let mut contents = ListItems::new();
        for uri in [
            "spotify:start-group:1:Folder".to_string(),
            format!("spotify:user:me:playlist:{id}"),
            "spotify:end-group:1".to_string(),
        ] {
            let mut item = Item::new();
            item.set_uri(uri);
            contents.items.push(item);
            let mut about = ListAttributes::new();
            about.set_name("Mix".into());
            about.set_picture(vec![7; 20]);
            let mut meta = MetaItem::new();
            meta.set_owner_username("spotify".into());
            meta.attributes = Some(about).into();
            contents.meta_items.push(meta);
        }
        library.contents = Some(contents).into();
        let mut mine = Item::new();
        mine.set_uri(format!("spotify:playlist:{}", "1".repeat(22)));
        library.contents.mut_or_insert_default().items.push(mine);
        let mut meta = MetaItem::new();
        meta.set_owner_username("me".into());
        let contents = library.contents.mut_or_insert_default();
        contents.meta_items.push(meta);
        let mut found = lists(&library, "me");
        assert!(found.pop().unwrap().own && !found[0].own);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uri, format!("spotify:playlist:{id}"));
        assert!(found[0].by_spotify && found[0].image.is_some());
        assert!(lists(&SelectedListContent::new(), "me").is_empty());
    }

    #[test]
    fn only_a_refusal_is_asked_again_one_by_one() {
        let failed = |kind| Err::<Vec<u8>, _>(Error::new(kind, "x"));
        assert!(one_by_one(&Ok(Vec::<u8>::new())) && !one_by_one(&Ok(vec![1])));
        assert!(one_by_one(&failed(ErrorKind::InvalidArgument)));
        for kind in [
            ErrorKind::Unknown,
            ErrorKind::Aborted,
            ErrorKind::Unavailable,
            ErrorKind::ResourceExhausted,
        ] {
            assert!(!one_by_one(&failed(kind)), "{kind:?}");
        }
        // Failed requests are no answer; what came is still worth showing.
        let gone = || failed(ErrorKind::NotFound);
        assert!(joined(vec![gone(), failed(ErrorKind::Unknown)]).is_err());
        assert_eq!(joined(vec![gone(), gone()]).unwrap(), (vec![], true));
        // And it is known that something is missing.
        let part = joined(vec![failed(ErrorKind::Unknown), Ok(vec![1])]);
        assert_eq!(part.unwrap(), (vec![1], false));
        // Only a refusal says that Spotify does not want it.
        let said = |kind| in_words(&Error::new(kind, "x")).kind();
        assert_eq!(said(ErrorKind::PermissionDenied), "not_supported");
        assert_ne!(said(ErrorKind::ResourceExhausted), "not_supported");
        assert_ne!(said(ErrorKind::Unavailable), "not_supported");
        let nowhere = never_missing(Error::not_found("x"));
        assert_eq!(in_words(&nowhere).kind(), "not_supported");
    }

    #[test]
    fn a_context_is_read() {
        let mut named = ContextTrack::new();
        named.set_uri("spotify:track:x".into());
        let mut by_id = ContextTrack::new();
        by_id.set_gid(vec![3; 16]);
        let mut page = ContextPage::new();
        page.tracks = vec![named, by_id];
        let mut found = Context::new();
        found.pages.push(page);
        assert_eq!(context(&found).tracks.len(), 2);
        assert!(!context(&found).more);
        found.pages.push(ContextPage::new());
        assert!(context(&found).more);
    }

    #[test]
    fn the_library_is_read_and_changed() {
        let entry = |uri: &str, at: i32, gone: bool| {
            message(|out| {
                out.write_string(1, uri)?;
                out.write_int32(2, at)?;
                out.write_bool(3, gone)?;
                // Something new that is passed over.
                out.write_string(9, "x")
            })
            .unwrap()
        };
        let page = message(|out| {
            out.write_bytes(1, &entry("spotify:track:a", 5, false))?;
            out.write_bytes(1, &entry("spotify:track:b", 6, true))?;
            out.write_string(2, "more")?;
            out.write_string(3, "mark")?;
            out.write_fixed64(8, 1)
        })
        .unwrap();
        let line = |uri: &str, at, gone| Entry {
            at,
            uri: uri.into(),
            gone,
        };
        let (a, b) = ("spotify:track:a", "spotify:track:b");
        let read = read_library(&page, false).unwrap();
        assert_eq!((read.next.as_str(), read.mark.as_str()), ("more", "mark"));
        assert_eq!(read.entries, [line(a, 5, false), line(b, 6, true)]);
        assert!(read_library(&page[..7], false).is_err());
        assert!(!read.is_nothing() && read_library(&[], false).unwrap().is_nothing());

        // Only what changed.
        let delta = message(|out| {
            out.write_bool(1, true)?;
            out.write_bytes(2, &entry(a, 7, true))?;
            out.write_bytes(2, &entry(b, 8, false))?;
            out.write_string(3, "later")
        })
        .unwrap();
        let read = read_library(&delta, true).unwrap();
        assert!(read.possible && read.next.is_empty());
        assert_eq!(read.mark, "later");
        assert_eq!(read.entries, [line(a, 7, true), line(b, 8, false)]);
        let asked = library_since("me", SAVED, "mark").unwrap();
        assert_eq!(asked, b"\x0a\x02me\x12\x0acollection\x1a\x04mark");

        let change = library_change("me", SAVED, "spotify:track:a", false, 7, "id").unwrap();
        let entry = [b"\x0a\x0fspotify:track:a".as_slice(), b"\x10\x07\x18\x01"].concat();
        let mut wanted = b"\x0a\x02me\x12\x0acollection\x1a\x15".to_vec();
        wanted.extend(entry);
        wanted.extend(b"\x22\x02id");
        assert_eq!(change, wanted);
    }

    /// Reads a real library with a stored sign-in and prints what the music
    /// screen would show. It plays and changes nothing.
    /// `CARLINK_TEST_SPOTIFY=/var/lib/carlink/spotify`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a stored Spotify sign-in"]
    async fn a_real_library_gives_pages() {
        use crate::spotify_pages::{Pages, search};
        let dir = std::env::var("CARLINK_TEST_SPOTIFY").unwrap();
        let cache =
            librespot_core::cache::Cache::new(Some(dir), None, None::<String>, None).unwrap();
        let session = Session::new(librespot_core::SessionConfig::default(), None);
        let credentials = cache.credentials().unwrap();
        session.connect(credentials, false).await.unwrap();
        let from = SessionCatalog::new(session, Arc::default());
        let count = |r: ServiceResult<Vec<String>>| r.map(|v| v.len());
        println!(
            "saved {:?}",
            from.saved().await.map(|s| (s.uris.len(), s.whole))
        );
        println!("followed {:?}", count(from.followed().await));
        println!("played {:?}", from.played().await);
        let formats = from.lists().await.map(|l| {
            let one = |l: &ListRecord| (l.by_spotify, l.format.clone(), l.image.is_some());
            l.iter().map(one).collect::<Vec<_>>()
        });
        println!("lists {formats:?}");
        let pages = Pages::default();
        let mut todo = vec![
            MusicPage::HOME.to_string(),
            MusicPage::LIKED.into(),
            MusicPage::LIBRARY.into(),
        ];
        let mut deeper = 0;
        while let Some(uri) = todo.pop() {
            let at = std::time::Instant::now();
            let page = match pages.browse(&from, &uri).await {
                Ok(page) => page,
                Err(e) => {
                    println!("== {uri}: {e}");
                    continue;
                }
            };
            println!(
                "== {} ({:?}) in {:?}",
                page.title,
                page.subtitle,
                at.elapsed()
            );
            for s in &page.sections {
                let covers = s.items.iter().filter(|i| i.image_url.is_some()).count();
                let some: Vec<_> = s
                    .items
                    .iter()
                    .take(4)
                    .map(|i| (&i.title, &i.subtitle))
                    .collect();
                println!(
                    "  [{}] {} items, {covers} covers: {some:?}",
                    s.title,
                    s.items.len()
                );
                let next = s
                    .items
                    .iter()
                    .find(|i| crate::spotify_pages::has_page(&i.uri));
                if let Some(next) = next.filter(|_| deeper < 5) {
                    deeper += 1;
                    todo.push(next.uri.clone());
                }
            }
        }
        let found = search(&from, "tom petty wildflowers", &[], 5).await;
        println!("search {:?}", found.map(|f| f.len()));
    }
}
