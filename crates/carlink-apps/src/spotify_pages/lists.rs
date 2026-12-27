//! Lists of songs: the liked songs, playlists, albums and podcasts. What is in one is read as
//! a whole, only the names of the songs come in parts. So the length is known from the start,
//! and a long list can be scrolled to its end, searched and put into another order.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use carlink_core::apps::{MusicItem, MusicKind, MusicPage, MusicSection};
use carlink_core::music::{MusicSort, PageRequest};
use carlink_core::{ServiceError, ServiceResult};

use super::own::{fold, has_words};
use super::{
    EpisodeRecord, LIKED_COVER, LIKED_TITLE, ListEntry, Reading, ShowRecord, TrackRecord,
    first_artist, gone, known, names, of_kind, plain_uri, song_count, track_item, year,
};
use crate::spotify::parse_spotify_uri;

/// How long a page waits for the answer whether it is in the library.
const SIGN_TIME: Duration = Duration::from_millis(1500);
/// Names asked for at once while a whole list has to be known.
const STEP: usize = 400;

/// A list without the names of its songs.
#[derive(Debug, Clone)]
pub(super) struct Rows {
    /// The page without its songs.
    pub(super) head: MusicPage,
    pub(super) rows: Vec<Row>,
}

/// One line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) uri: String,
    uid: Option<String>,
    added: i64,
}

/// What is known of a song or an episode.
#[derive(Debug, Clone)]
pub(super) struct Known {
    pub(super) item: MusicItem,
    album: String,
    disc: u32,
    number: u32,
    /// Other releases of it, and its recording: whether it is liked depends on them.
    pub(super) others: Vec<String>,
    pub(super) isrc: Option<String>,
}

impl Known {
    fn of_track(t: TrackRecord) -> Option<Self> {
        Some(Self {
            item: track_item(&t)?,
            album: t.album.map(|a| a.title).unwrap_or_default(),
            disc: t.disc,
            number: t.number,
            others: t.alternatives,
            isrc: t.isrc,
        })
    }

    fn plain(item: MusicItem) -> Self {
        Self {
            item,
            album: String::new(),
            disc: 0,
            number: 0,
            others: Vec::new(),
            isrc: None,
        }
    }

    /// Spotify answered and has no record of it. It keeps its place in the list.
    fn lost(uri: &str) -> Self {
        Self::plain(MusicItem {
            kind: parse_spotify_uri(uri).map_or(MusicKind::Track, |(kind, _)| kind),
            uri: uri.into(),
            title: "Not available any more".into(),
            gone: true,
            ..MusicItem::default()
        })
    }
}

pub(super) fn day((year, month, day): (i32, i32, i32)) -> Option<String> {
    (year > 0 && month > 0 && day > 0).then(|| format!("{year:04}-{month:02}-{day:02}"))
}

pub(super) fn episode_item(e: &EpisodeRecord) -> Option<MusicItem> {
    let show = e.show.as_ref();
    (!e.title.is_empty()).then(|| MusicItem {
        kind: MusicKind::Episode,
        uri: e.uri.clone(),
        title: e.title.clone(),
        subtitle: show.and_then(|s| known(&s.name)),
        duration_ms: e.duration_ms,
        image_url: e.image.clone().or_else(|| show?.image.clone()),
        album_uri: show.and_then(|s| known(&s.uri)),
        explicit: e.explicit,
        gone: e.gone,
        released: day(e.released),
        ..MusicItem::default()
    })
}

/// The songs and episodes of a list. The same one twice only when the lines can be told apart.
fn rows(entries: impl IntoIterator<Item = ListEntry>) -> Vec<Row> {
    let mut seen = HashSet::new();
    let playable = |uri: &str| {
        let (kind, uri) = plain_uri(uri)?;
        matches!(kind, MusicKind::Track | MusicKind::Episode).then_some(uri)
    };
    entries
        .into_iter()
        .filter_map(|e| {
            let row = Row {
                uri: playable(&e.uri)?,
                uid: e.uid,
                added: e.added,
            };
            seen.insert((row.uri.clone(), row.uid.clone()))
                .then_some(row)
        })
        .collect()
}

fn plain_rows(uris: Vec<String>) -> Vec<Row> {
    rows(uris.into_iter().map(|uri| ListEntry {
        uri,
        ..ListEntry::default()
    }))
}

/// "85 songs, 2 episodes, 35 not playable here".
fn counted(rows: &[Row], others: usize) -> String {
    let episodes = rows
        .iter()
        .filter(|row| of_kind(&row.uri, MusicKind::Episode).is_some())
        .count();
    let songs = rows.len() - episodes;
    let mut parts = Vec::new();
    if songs > 0 || episodes == 0 {
        parts.push(song_count(songs));
    }
    if episodes > 0 {
        parts.push(episode_count(episodes));
    }
    // Files of a computer, mostly.
    if others > 0 {
        parts.push(format!("{others} not playable here"));
    }
    parts.join(", ")
}

fn episode_count(n: usize) -> String {
    match n {
        1 => "1 episode".into(),
        n => format!("{n} episodes"),
    }
}

/// Reads what is in a list.
pub(super) async fn read(reading: &Reading<'_>, uri: &str) -> ServiceResult<Rows> {
    let mut rows = match parse_spotify_uri(uri) {
        None => liked(reading).await?,
        Some((MusicKind::Album, _)) => album(reading, uri).await?,
        Some((MusicKind::Show, _)) => show(reading, uri).await?,
        Some(_) => playlist(reading, uri).await?,
    };
    rows.head.uri = uri.into();
    if rows.head.play_uri.is_none() && !rows.rows.is_empty() {
        rows.head.play_uri = Some(uri.into());
    }
    rows.head.total = u32::try_from(rows.rows.len()).ok();
    Ok(rows)
}

async fn liked(reading: &Reading<'_>) -> ServiceResult<Rows> {
    let Reading { from, clock, .. } = reading;
    let saved = clock.need(from.saved()).await;
    let mut uris = match &saved {
        Ok(saved) => super::songs(&saved.uris),
        Err(_) => Vec::new(),
    };
    let mut more = saved.as_ref().is_ok_and(|saved| !saved.whole);
    if uris.is_empty() {
        match clock.need(from.context(MusicPage::LIKED)).await {
            Ok(context) => {
                uris = super::songs(&context.tracks);
                more = context.more;
            }
            // Nobody has to like a song.
            Err(_) if saved.is_ok_and(|saved| saved.whole) => {}
            Err(e) => return Err(e),
        }
    }
    let count = song_count(uris.len());
    let rows = plain_rows(uris);
    Ok(Rows {
        head: MusicPage {
            title: LIKED_TITLE.into(),
            subtitle: Some(if more {
                format!("The first {count}")
            } else {
                count
            }),
            image_url: Some(LIKED_COVER.into()),
            // They come the last one first already.
            sorts: vec![MusicSort::Own, MusicSort::Title, MusicSort::Artist],
            ..MusicPage::default()
        },
        rows,
    })
}

async fn playlist(reading: &Reading<'_>, uri: &str) -> ServiceResult<Rows> {
    let Reading { pages, from, clock } = reading;
    let (list, library) = tokio::join!(
        clock.need(from.list(uri)),
        clock.ask(SIGN_TIME, pages.owned(*from)),
    );
    let list = list?;
    let is_other = |e: &&ListEntry| {
        !matches!(
            plain_uri(&e.uri),
            Some((MusicKind::Track | MusicKind::Episode, _))
        )
    };
    let others = list.entries.iter().filter(is_other).count();
    let dated = list.entries.iter().any(|e| e.added > 0);
    let rows = rows(list.entries);
    let count = counted(&rows, others);
    let count = match (list.cut, list.by_spotify) {
        (true, _) => format!("The first {count}"),
        (false, true) => format!("Spotify • {count}"),
        (false, false) => count,
    };
    let mut sorts = vec![MusicSort::Own, MusicSort::Title, MusicSort::Artist];
    sorts.extend(dated.then_some(MusicSort::Added));
    Ok(Rows {
        head: MusicPage {
            subtitle: Some(count),
            image_url: list.image,
            title: known(&list.name).unwrap_or_else(|| "Playlist".into()),
            play_uri: Some(uri.into()),
            // One's own list is in the library for as long as it exists.
            saved: library
                .filter(|_| !list.own)
                .filter(|l| l.whole || l.iter().any(|l| l.uri == uri))
                .map(|l| l.iter().any(|l| l.uri == uri)),
            editable: list.own,
            sorts,
            ..MusicPage::default()
        },
        rows,
    })
}

async fn album(reading: &Reading<'_>, uri: &str) -> ServiceResult<Rows> {
    let Reading { from, clock, .. } = reading;
    let asked = [uri.to_string()];
    let (album, saved) = tokio::join!(
        clock.need(from.albums(&asked)),
        clock.ask(SIGN_TIME, from.saved()),
    );
    let album = album?.into_iter().next().ok_or_else(gone)?;
    let parts: Vec<String> = names(&album.artists)
        .into_iter()
        .chain(year(&album))
        .collect();
    let artist_uri = first_artist(&album.artists);
    Ok(Rows {
        head: MusicPage {
            title: album.title,
            subtitle: (!parts.is_empty()).then(|| parts.join(" • ")),
            image_url: album.image,
            play_uri: Some(uri.into()),
            radio: true,
            artist_uri,
            saved: saved.and_then(|saved| {
                let there = saved.uris.iter().any(|u| u == uri);
                (there || saved.whole).then_some(there)
            }),
            ..MusicPage::default()
        },
        rows: plain_rows(album.tracks),
    })
}

async fn show(reading: &Reading<'_>, uri: &str) -> ServiceResult<Rows> {
    let Reading { from, clock, .. } = reading;
    let asked = [uri.to_string()];
    let (show, followed) = tokio::join!(
        clock.need(from.shows(&asked)),
        clock.ask(SIGN_TIME, from.podcasts()),
    );
    let show = show?.into_iter().next().ok_or_else(gone)?;
    let ShowRecord {
        name,
        publisher,
        image,
        episodes,
        ..
    } = show;
    let mut rows = plain_rows(episodes);
    // The newest first, whichever way round Spotify names them.
    if let [first, .., last] = rows.as_slice() {
        let ends = [first.uri.clone(), last.uri.clone()];
        let found = clock.ask(SIGN_TIME, from.episodes(&ends)).await;
        let of = |uri: &String| {
            let mut found = found.iter().flat_map(|found| found.iter());
            found.find(|e| e.uri == *uri).map(|e| e.released)
        };
        if of(&ends[0]) < of(&ends[1]) && of(&ends[0]).is_some() {
            rows.reverse();
        }
    }
    Ok(Rows {
        head: MusicPage {
            title: name,
            subtitle: known(&publisher).or_else(|| Some(episode_count(rows.len()))),
            image_url: image,
            play_uri: Some(uri.into()),
            saved: followed.map(|all| all.iter().any(|u| u == uri)),
            ..MusicPage::default()
        },
        rows,
    })
}

impl Reading<'_> {
    /// What is known of these, asked for where it is missing. What Spotify did not send is a
    /// gap; what it has no record of is there as [`Known::lost`].
    async fn names(&self, uris: &[String]) -> HashMap<String, Known> {
        let mut known = self.pages.named(uris);
        let missing = |kind| -> Vec<String> {
            let mut seen = HashSet::new();
            let missing = uris.iter().filter(|u| !known.contains_key(*u));
            missing
                .filter(|u| of_kind(u, kind).is_some() && seen.insert(*u))
                .cloned()
                .collect()
        };
        let (songs, episodes) = (missing(MusicKind::Track), missing(MusicKind::Episode));
        if songs.is_empty() && episodes.is_empty() {
            return known;
        }
        let account = self.from.account();
        let (tracks, spoken) = tokio::join!(
            self.records(songs, |uris| async move {
                let found = self.from.tracks(&uris).await?;
                let whole = found.whole;
                Ok((
                    found.into_iter().filter_map(Known::of_track).collect(),
                    whole,
                ))
            }),
            self.records(episodes, |uris| async move {
                let found = self.from.episodes(&uris).await?;
                let whole = found.whole;
                let found = found.iter().filter_map(episode_item);
                Ok((found.map(Known::plain).collect(), whole))
            }),
        );
        let found: Vec<Known> = tracks.into_iter().chain(spoken).collect();
        self.pages.learn(&account, found.clone());
        known.extend(found.into_iter().map(|k| (k.item.uri.clone(), k)));
        known
    }

    async fn records<F>(&self, uris: Vec<String>, ask: impl FnOnce(Vec<String>) -> F) -> Vec<Known>
    where
        F: Future<Output = ServiceResult<(Vec<Known>, bool)>>,
    {
        if uris.is_empty() {
            return Vec::new();
        }
        let (mut found, whole) = self.clock.want(ask(uris.clone())).await;
        if whole {
            // One answer without any record is rather a fault than the end of all songs.
            let there: HashSet<String> = found.iter().map(|k| k.item.uri.clone()).collect();
            if there.is_empty() && uris.len() > 1 {
                self.clock.gap();
            } else {
                let lost = uris.iter().filter(|uri| !there.contains(*uri));
                found.extend(lost.map(|uri| Known::lost(uri)));
            }
        } else {
            self.clock.gap();
        }
        found
    }

    /// The names of all songs of a list, in steps: what came stays for the next time. No
    /// other list can need the room for them as long as the answer is held.
    async fn all_names(&self, rows: &Rows) -> ServiceResult<tokio::sync::MutexGuard<'_, ()>> {
        let one = self
            .clock
            .need(async { Ok(self.pages.naming.lock().await) })
            .await?;
        let uris: Vec<String> = rows.rows.iter().map(|row| row.uri.clone()).collect();
        self.pages.needs(&self.from.account(), &uris);
        for step in uris.chunks(STEP) {
            if self.clock.is_over() {
                self.clock.gap();
                break;
            }
            self.names(step).await;
        }
        Ok(one)
    }
}

/// The rows in an order, only those with some words. A song without a known name is last.
pub(super) fn sorted(
    list: &Rows,
    sort: MusicSort,
    find: &str,
    names: &HashMap<String, Known>,
) -> Vec<Row> {
    let words = fold(find);
    let fits = |row: &&Row| {
        words.is_empty()
            || names.get(&row.uri).is_some_and(|known| {
                let by = known.item.subtitle.as_deref().unwrap_or_default();
                let text = format!("{} {by} {}", known.item.title, known.album);
                has_words(&fold(&text), &words)
            })
    };
    let mut rows: Vec<Row> = list.rows.iter().filter(fits).cloned().collect();
    let key = |row: &Row, by_artist: bool| {
        let Some(known) = names.get(&row.uri) else {
            return (true, String::new(), String::new());
        };
        let title = fold(&known.item.title);
        let title = title.strip_prefix("the ").unwrap_or(&title).to_string();
        let artist = known.item.subtitle.as_deref().filter(|_| by_artist);
        let artist = fold(artist.unwrap_or_default());
        let artist = artist.strip_prefix("the ").unwrap_or(&artist).to_string();
        (false, artist, title)
    };
    match sort {
        MusicSort::Own => {}
        MusicSort::Title => rows.sort_by_cached_key(|row| key(row, false)),
        MusicSort::Artist => rows.sort_by_cached_key(|row| key(row, true)),
        MusicSort::Added => rows.sort_by_key(|row| std::cmp::Reverse(row.added)),
    }
    rows
}

/// One answer: a part of a list with the names of its songs.
pub(super) async fn part(
    reading: &Reading<'_>,
    list: &Rows,
    request: &PageRequest,
) -> ServiceResult<MusicPage> {
    let is_album = of_kind(&list.head.uri, MusicKind::Album).is_some();
    let is_show = of_kind(&list.head.uri, MusicKind::Show).is_some();
    let (sort, find) = (request.sort, request.find.as_str());
    if (!sort.is_own() || !find.is_empty()) && !list.head.sorts.contains(&sort) {
        return Err(ServiceError::invalid("This list has no other order"));
    }
    let by_name = !fold(find).is_empty() || matches!(sort, MusicSort::Title | MusicSort::Artist);
    let rows = {
        let _known = match by_name {
            true => Some(reading.all_names(list).await?),
            false => None,
        };
        reading.pages.sorted(list, sort, find)
    };
    let from = request.from as usize;
    let shown: Vec<&Row> = rows.iter().skip(from).take(MusicPage::PART).collect();
    let uris: Vec<String> = shown.iter().map(|row| row.uri.clone()).collect();
    let known = reading.names(&uris).await;
    let there = shown.iter().filter_map(|row| {
        let known = known.get(&row.uri)?;
        let mut item = known.item.clone();
        item.uid.clone_from(&row.uid);
        if is_album {
            item.number = Some(known.number).filter(|n| *n > 0);
            item.image_url = item.image_url.or_else(|| list.head.image_url.clone());
        }
        Some((known.disc, item))
    });
    let songs: Vec<(u32, MusicItem)> = there.collect();
    let failed = !uris.is_empty() && songs.is_empty();
    if failed || (from > 0 && songs.len() < uris.len()) {
        return Err(ServiceError::unavailable("Spotify did not send the songs"));
    }
    let discs = is_album && songs.iter().any(|(disc, _)| *disc > 1);
    let mut sections: Vec<MusicSection> = Vec::new();
    for (disc, item) in songs {
        let title = match () {
            () if is_show => "Episodes".to_string(),
            () if discs => format!("Disc {}", disc.max(1)),
            () => String::new(),
        };
        match sections.last_mut().filter(|s| s.title == title) {
            Some(section) => section.items.push(item),
            None => sections.push(MusicSection {
                title,
                items: vec![item],
                ..MusicSection::default()
            }),
        }
    }
    let mut page = MusicPage {
        from: request.from,
        sort,
        sections,
        ..list.head.clone()
    };
    if !find.is_empty() {
        page.total = u32::try_from(rows.len()).ok();
    }
    if page.image_url.is_none() {
        let mut items = page.sections.iter().flat_map(|s| &s.items);
        page.image_url = items.find_map(|item| item.image_url.clone());
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::super::fake::{FakeCatalog, uri};
    use super::super::{ListRecord, Pages};
    use super::*;

    fn songs_of(n: usize) -> Vec<String> {
        (0..n).map(|i| uri("track", &format!("{i:03}"))).collect()
    }

    fn part(uri: &str, from: u32) -> PageRequest {
        PageRequest {
            from,
            ..PageRequest::of(uri)
        }
    }

    fn titles(page: &MusicPage) -> Vec<&str> {
        let items = page.sections.iter().flat_map(|s| &s.items);
        items.map(|i| i.title.as_str()).collect()
    }

    #[tokio::test]
    async fn a_long_list_comes_in_parts_to_its_end() {
        let mut songs = songs_of(450);
        songs.insert(1, songs[0].clone());
        let from = FakeCatalog {
            songs,
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        for list in [MusicPage::LIKED.to_string(), uri("playlist", "p")] {
            let first = pages.browse(&from, &list).await.unwrap();
            assert_eq!(first.play_uri.as_ref(), Some(&list));
            assert_eq!((first.total, first.from), (Some(450), 0));
            assert_eq!(first.subtitle.as_deref(), Some("450 songs"));
            assert!(first.image_url.is_some());
            assert_eq!(titles(&first).len(), MusicPage::PART);
            let second = pages.page(&from, &part(&list, 200)).await.unwrap();
            let last = pages.page(&from, &part(&list, 400)).await.unwrap();
            assert_eq!((second.from, last.from), (200, 400));
            let mut all: Vec<_> = first.sections[0].items.clone();
            all.extend(second.sections[0].items.clone());
            all.extend(last.sections[0].items.clone());
            let all: Vec<_> = all.into_iter().map(|i| i.uri).collect();
            assert_eq!(all, songs_of(450), "each once, in their order");
            // The player gets all of them, not only those that were seen.
            assert_eq!(pages.songs(&list).len(), 450);
            let over = pages.page(&from, &part(&list, 450)).await.unwrap();
            assert!(over.sections.is_empty() && over.total == Some(450));
        }
        // The names were asked for once.
        assert_eq!(from.asked.lock().unwrap().len(), 450);
    }

    #[tokio::test]
    async fn a_list_is_searched_and_put_in_order() {
        let from = FakeCatalog {
            songs: songs_of(250),
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let list = uri("playlist", "p");
        let find = |words: &str| PageRequest {
            find: words.into(),
            ..PageRequest::of(list.as_str())
        };
        // A song far behind the first part.
        let found = pages.page(&from, &find("song 49")).await.unwrap();
        assert_eq!(titles(&found), ["Song 49", "Song 49", "Song 49"]);
        assert_eq!(found.total, Some(3));
        let by_album = pages.page(&from, &find("wildflowers tom")).await.unwrap();
        assert_eq!(by_album.total, Some(250));
        assert!(
            pages
                .page(&from, &find("zzz"))
                .await
                .unwrap()
                .sections
                .is_empty()
        );
        let sorted = PageRequest {
            sort: MusicSort::Title,
            ..PageRequest::of(list.as_str())
        };
        let page = pages.page(&from, &sorted).await.unwrap();
        assert_eq!(page.sort, MusicSort::Title);
        assert!(page.sorts.contains(&MusicSort::Artist));
        assert_eq!(titles(&page)[..3], ["Song 00", "Song 00", "Song 00"]);
        // What plays next is what one sees.
        let order = pages.ordered(&list, MusicSort::Title).unwrap();
        assert_eq!(order.len(), 250);
        let seen: Vec<_> = page.sections[0].items.iter().map(|i| &i.uri).collect();
        assert!(order.iter().zip(seen).all(|(a, b)| a == b));
        assert!(pages.ordered("spotify:other", MusicSort::Title).is_none());
        let album = PageRequest {
            uri: uri("album", "a"),
            ..sorted
        };
        assert!(pages.page(&from, &album).await.is_err());
    }

    #[tokio::test]
    async fn a_very_long_list_is_searched_to_its_end() {
        let mut from = FakeCatalog {
            songs: songs_of(5000),
            ..FakeCatalog::default()
        };
        let pages = Pages::default();
        let find = |list: &str| PageRequest {
            find: "song".into(),
            ..PageRequest::of(list)
        };
        // The names of another list are there already.
        let first = pages.page(&from, &find(&uri("playlist", "a"))).await;
        assert_eq!(first.unwrap().total, Some(5000));
        // Longer than what is kept of all others together.
        from.songs = (0..10_900)
            .map(|i| uri("track", &format!("n{i:05}")))
            .collect();
        let list = uri("playlist", "b");
        for _ in 0..2 {
            let found = pages.page(&from, &find(&list)).await.unwrap();
            assert_eq!((found.total, found.incomplete), (Some(10_900), false));
        }
        // Another page meanwhile takes nothing away, and the list plays as it is shown.
        let other = from.songs.split_off(10_000);
        from.songs = other.iter().map(|uri| format!("{uri}x")).collect();
        pages.browse(&from, &uri("playlist", "c")).await.unwrap();
        let order = pages.ordered(&list, MusicSort::Title).unwrap();
        assert_eq!(order.len(), 10_900);
    }

    #[tokio::test]
    async fn the_owner_sees_the_marks_and_the_last_added_first() {
        let list = uri("playlist", "mine");
        let entry = |n: usize, uid: &str| ListEntry {
            uri: uri("track", &format!("{n:03}")),
            uid: Some(uid.into()),
            added: 1000 + n as i64,
        };
        let from = FakeCatalog {
            lists: vec![ListRecord {
                uri: list.clone(),
                name: "Mine".into(),
                own: true,
                ..ListRecord::default()
            }],
            ..FakeCatalog::default()
        };
        *from.entries.lock().unwrap() = vec![
            entry(1, "a"),
            entry(1, "b"),
            entry(3, "c"),
            ListEntry {
                uri: "spotify:local:a:b:c:1".into(),
                ..ListEntry::default()
            },
            ListEntry {
                uri: uri("episode", "1"),
                ..ListEntry::default()
            },
        ];
        let pages = Pages::default();
        let page = pages.browse(&from, &list).await.unwrap();
        assert!(page.editable && page.saved.is_none());
        // Nobody wonders where the files of the computer are.
        assert_eq!(
            page.subtitle.as_deref(),
            Some("3 songs, 1 episode, 1 not playable here")
        );
        let marks = page.sections[0].items.iter();
        let marks: Vec<_> = marks.map(|i| i.uid.as_deref()).collect();
        assert_eq!(marks, [Some("a"), Some("b"), Some("c"), None]);
        let newest = PageRequest {
            sort: MusicSort::Added,
            ..PageRequest::of(list.as_str())
        };
        let page = pages.page(&from, &newest).await.unwrap();
        assert_eq!(page.sections[0].items[0].uid.as_deref(), Some("c"));
    }

    #[tokio::test]
    async fn a_podcast_has_its_newest_episode_first() {
        for oldest_first in [true, false] {
            let from = FakeCatalog {
                oldest_first,
                ..FakeCatalog::default()
            };
            let page = Pages::default().browse(&from, &uri("show", "talk")).await;
            let page = page.unwrap();
            assert_eq!(page.title, "Made Up Talk");
            assert_eq!(page.subtitle.as_deref(), Some("Somebody"));
            assert_eq!(page.sections[0].title, "Episodes");
            let first = &page.sections[0].items[0];
            assert_eq!(first.title, "Talk 4");
            assert_eq!(first.released.as_deref(), Some("2026-01-05"));
            assert_eq!(first.kind, MusicKind::Episode);
            assert!(page.saved == Some(true) && !page.radio && page.sorts.is_empty());
        }
    }

    #[tokio::test]
    async fn a_page_with_gaps_says_so_and_is_not_kept() {
        let from = FakeCatalog {
            songs: songs_of(10),
            ..FakeCatalog::default()
        };
        from.half.store(true, Ordering::SeqCst);
        let pages = Pages::default();
        let page = pages.browse(&from, MusicPage::LIKED).await.unwrap();
        assert!(page.incomplete && titles(&page).len() == 5);
        assert_eq!(page.total, Some(10));
        assert!(pages.kept("", MusicPage::LIKED).is_none());
        from.half.store(false, Ordering::SeqCst);
        let page = pages.browse(&from, MusicPage::LIKED).await.unwrap();
        assert!(!page.incomplete && titles(&page).len() == 10);
        // Without any answer there is no page, and not an empty one.
        let other = Pages::default();
        from.down.store(true, Ordering::SeqCst);
        for uri in [
            MusicPage::LIKED,
            MusicPage::HOME,
            MusicPage::LIBRARY,
            MusicPage::RECENTS,
        ] {
            assert!(other.browse(&from, uri).await.is_err(), "{uri}");
        }
    }

    #[tokio::test]
    async fn a_song_that_spotify_lost_keeps_its_place() {
        let from = FakeCatalog {
            songs: songs_of(3),
            lost: vec![uri("track", "001")],
            ..FakeCatalog::default()
        };
        let page = Pages::default().browse(&from, MusicPage::LIKED).await;
        let page = page.unwrap();
        let gone: Vec<_> = page.sections[0].items.iter().map(|i| i.gone).collect();
        assert_eq!(gone, [false, true, false]);
        assert!(!page.incomplete);
    }

    #[tokio::test]
    async fn the_discs_of_an_album_are_told_apart() {
        let from = FakeCatalog {
            songs: songs_of(6),
            discs: true,
            ..FakeCatalog::default()
        };
        let page = Pages::default().browse(&from, &uri("album", "aa")).await;
        let page = page.unwrap();
        assert_eq!(page.subtitle.as_deref(), Some("Tom \u{2022} 1990"));
        assert_eq!(page.artist_uri, Some(uri("artist", "Tom")));
        let shown: Vec<_> = page
            .sections
            .iter()
            .map(|s| (s.title.as_str(), s.items[0].number, s.items.len()))
            .collect();
        assert_eq!(shown, [("Disc 1", Some(1), 3), ("Disc 2", Some(1), 3)]);
        assert_eq!(day((2026, 2, 3)).as_deref(), Some("2026-02-03"));
        assert_eq!(day((2026, 0, 0)), None);
    }
}
