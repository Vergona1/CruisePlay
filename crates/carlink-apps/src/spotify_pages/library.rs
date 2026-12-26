//! What the owner has and what was played: the library, the last things heard, and the
//! playlists that songs can be added to.

use std::time::Duration;

use carlink_core::ServiceResult;
use carlink_core::apps::{MusicItem, MusicKind, MusicPage, MusicSection};
use carlink_core::music::{MusicSort, PageRequest};

use super::own::{fold, has_words};
use super::{Reading, first, liked_item, list_item, named, of_kind, section, songs};

/// Artists, albums and podcasts whose names are read. Spotify is asked for 50 at a time.
const MAX_NAMED: usize = 1000;
/// The most that goes to the screen in one line, bytes: the line may have 256 KiB.
const MAX_BYTES: usize = 220 * 1024;
/// How long the page waits for the podcasts. Nobody knows whether this player is told them.
const PODCASTS: Duration = Duration::from_secs(4);

/// The library: the liked songs and playlists, artists, albums, podcasts.
pub(super) async fn page(reading: &Reading<'_>) -> ServiceResult<MusicPage> {
    let Reading { pages, from, clock } = reading;
    let artists = async {
        let uris = first(&clock.want(from.followed()).await, MAX_NAMED);
        named(*from, clock, &uris).await
    };
    let saved = async {
        let saved = clock.want(from.saved()).await.uris;
        let liked = songs(&saved).len();
        let albums = saved.iter().filter_map(|u| of_kind(u, MusicKind::Album));
        let albums: Vec<_> = albums.take(MAX_NAMED).collect();
        (liked, named(*from, clock, &albums).await)
    };
    let podcasts = async {
        // Without them the library is still a library.
        let uris = clock.ask(PODCASTS, from.podcasts()).await;
        named(*from, clock, &first(&uris.unwrap_or_default(), MAX_NAMED)).await
    };
    let (lists, artists, (liked, albums), podcasts) =
        tokio::join!(clock.found(pages.owned(*from)), artists, saved, podcasts);
    clock.check()?;
    let mut seen = std::collections::HashSet::new();
    let lists: Vec<_> = lists
        .into_iter()
        .filter(|l| !l.name.is_empty() && seen.insert(l.uri.clone()))
        .collect();
    let mut newest = lists.clone();
    newest.sort_by_key(|l| std::cmp::Reverse(l.added));
    let mut sorts = vec![MusicSort::Own, MusicSort::Title, MusicSort::Artist];
    if newest.first().is_some_and(|l| l.added > 0) {
        sorts.push(MusicSort::Added);
    }
    pages.playlists_added(newest.into_iter().map(|l| l.uri).collect());
    let lists = std::iter::once(liked_item((liked > 0).then_some(liked)))
        .chain(lists.into_iter().map(list_item))
        .collect();
    Ok(MusicPage {
        uri: MusicPage::LIBRARY.into(),
        title: "Your Library".into(),
        sections: [
            section("Playlists", lists),
            section("Artists", artists),
            section("Albums", albums),
            section("Podcasts", podcasts),
        ]
        .into_iter()
        .flatten()
        .collect(),
        sorts,
        ..MusicPage::default()
    })
}

/// The library in the order and with the words that are asked for. `newest` has the playlists
/// by the day they came; everything else already is in that order.
pub(super) fn arranged(mut page: MusicPage, request: &PageRequest, newest: &[String]) -> MusicPage {
    let words = fold(&request.find);
    if !words.is_empty() {
        let fits = |item: &MusicItem| {
            let by = item.subtitle.as_deref().unwrap_or_default();
            has_words(&fold(&format!("{} {by}", item.title)), &words)
        };
        for section in &mut page.sections {
            section.items.retain(fits);
        }
        page.sections.retain(|s| !s.items.is_empty());
        let found = page.sections.iter().map(|s| s.items.len()).sum::<usize>();
        page.total = u32::try_from(found).ok();
    }
    let title = |item: &MusicItem| {
        let title = fold(&item.title);
        title.strip_prefix("the ").unwrap_or(&title).to_string()
    };
    for section in &mut page.sections {
        // The liked songs stay the first of the playlists.
        let first = item_is_liked(section);
        let items = &mut section.items[usize::from(first)..];
        match request.sort {
            MusicSort::Own => {}
            MusicSort::Title => items.sort_by_cached_key(title),
            // The subtitle of an artist or a playlist is nobody's name.
            MusicSort::Artist => items.sort_by_cached_key(|item| {
                let by = item.subtitle.as_deref();
                let by = by.filter(|_| matches!(item.kind, MusicKind::Album | MusicKind::Show));
                (by.map(fold).unwrap_or_default(), title(item))
            }),
            MusicSort::Added => items.sort_by_key(|item| {
                let place = newest.iter().position(|uri| *uri == item.uri);
                place.unwrap_or(0)
            }),
        }
    }
    page.sort = request.sort;
    bounded(page)
}

fn item_is_liked(section: &MusicSection) -> bool {
    let first = section.items.first();
    first.is_some_and(|item| item.uri == MusicPage::LIKED)
}

/// Takes the last ones of the longest section away until the page fits into one line, and
/// says so. The search in the library still finds them.
fn bounded(mut page: MusicPage) -> MusicPage {
    let size = |page: &MusicPage| serde_json::to_vec(page).map_or(0, |line| line.len());
    let mut left = size(&page);
    let mut cut = false;
    while left > MAX_BYTES {
        let sections = page.sections.iter_mut();
        let Some(longest) = sections.max_by_key(|s| s.items.len()) else {
            break;
        };
        let keep = longest.items.len() * 9 / 10;
        longest.items.truncate(keep);
        cut = true;
        left = size(&page);
    }
    if cut {
        page.subtitle = Some("Not all of it is shown here. Search in it to find the rest".into());
    }
    page
}

/// Everything that was played last, as Spotify tells it. What the car heard itself is added
/// when the page is shown.
pub(super) async fn recents(reading: &Reading<'_>) -> ServiceResult<MusicPage> {
    let Reading { pages, from, clock } = reading;
    let played = clock.want(from.played()).await;
    let nameless = pages.nameless();
    let mut wanted = played.clone();
    wanted.extend(nameless.iter().filter(|u| !played.contains(u)).cloned());
    let items = named(*from, clock, &wanted).await;
    pages.name(&items);
    if !pages.heard_something() {
        clock.check()?;
    }
    let told = items.into_iter().filter(|i| played.contains(&i.uri));
    Ok(MusicPage {
        uri: MusicPage::RECENTS.into(),
        title: "Recents".into(),
        sections: section("", told.collect()).into_iter().collect(),
        ..MusicPage::default()
    })
}

/// The playlists of the owner.
pub(super) async fn add_to(reading: &Reading<'_>) -> ServiceResult<MusicPage> {
    let Reading { pages, from, clock } = reading;
    let lists = clock.need(pages.owned(*from)).await?;
    if !lists.whole {
        clock.gap();
    }
    let own = lists.into_iter().filter(|l| l.own && !l.name.is_empty());
    let own = own.map(list_item).collect();
    Ok(MusicPage {
        uri: MusicPage::ADD_TO.into(),
        title: "Add to playlist".into(),
        sections: section("", own).into_iter().collect(),
        ..MusicPage::default()
    })
}
