//! The library, playlists, pages and words of songs, asked through the player's own
//! connection.
//!
//! One rule for every change: `Ok` only once Spotify has it. After an error the pages are
//! asked for again, because the change may have come through all the same.

use super::notes::{Places, Searches};
use super::status::Ability;
use super::*;
use crate::spotify_pages::{Fit, ListChange, NEW_LIST};

/// Longest wait for a change.
const CHANGE: Duration = Duration::from_secs(12);
/// Longest wait for something that is only looked up.
const LOOKUP: Duration = Duration::from_secs(8);
/// How long a search waits for the library, and the name of a queued song.
const BESIDE: Duration = Duration::from_secs(3);
const NAME: Duration = Duration::from_secs(2);
/// How long a page waits to know which of its songs are liked.
const SIGNS: Duration = Duration::from_millis(1500);
/// What of the library is put before the results of a search.
const OWN_FIRST: usize = 4;

/// Everything of this module that lasts.
pub(super) struct Shelf {
    pub(super) searches: Searches,
    pub(super) places: Places,
    /// One change at a time, so that two taps cannot add a song twice.
    turn: AsyncMutex<()>,
}

impl Shelf {
    pub(super) fn new(cfg: &Config) -> Self {
        let dir = crate::spotify_device::state_dir(cfg);
        Self {
            searches: Searches::new(dir.join("searches.json")),
            places: Places::new(dir.join("episodes.json")),
            turn: AsyncMutex::default(),
        }
    }
}

async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = ServiceResult<T>>,
) -> ServiceResult<T> {
    let answer = tokio::time::timeout(limit, work).await;
    answer.unwrap_or_else(|_| Err(ServiceError::timeout("Spotify did not answer in time")))
}

fn kind_of(uri: &str) -> Option<MusicKind> {
    parse_spotify_uri(uri).map(|(kind, _)| kind)
}

impl SpotifyPlayer {
    /// The player's own connection, or why there is none.
    pub(super) async fn connection(&self) -> ServiceResult<Arc<dyn Catalog>> {
        match self.catalog() {
            Some(catalog) => {
                self.abilities_of(&catalog.account());
                Ok(catalog)
            }
            None => Err(self.not_connected().await),
        }
    }

    /// Nothing can be asked, in words for the owner.
    pub(super) async fn not_connected(&self) -> ServiceError {
        if self.connecting().await {
            return ServiceError::unavailable(CONNECTING);
        }
        self.offline()
    }

    /// The same for a player that is not about to connect.
    pub(super) fn offline(&self) -> ServiceError {
        match self.local.get().and_then(|player| player.no_premium()) {
            Some(why) => ServiceError::denied(why),
            None => ServiceError::unavailable(NOT_CONNECTED),
        }
    }

    /// The player is signed in and has no connection yet, but tries to get one.
    pub(super) async fn connecting(&self) -> bool {
        let Some(player) = self.local.get().filter(|p| p.no_premium().is_none()) else {
            return false;
        };
        let dir = crate::spotify_device::state_dir(&self.root);
        let signed_in = crate::spotify_device::credentials_file(&dir);
        !player.online() && tokio::fs::try_exists(signed_in).await.unwrap_or(false)
    }

    // ---- Pages ----

    /// A page from the player's own connection, else from the Web API.
    pub(super) async fn read_page(&self, request: &PageRequest) -> ServiceResult<MusicPage> {
        let uri = request.uri.as_str();
        if !pages::has_page(uri) {
            return Err(ServiceError::invalid("There is no page for this"));
        }
        if self.local.get().is_some_and(|p| p.no_premium().is_some()) {
            // Nothing on it could be played: the page says that.
            return Err(self.offline());
        }
        let Some(catalog) = self.catalog() else {
            if !self.web_usable().await {
                return Err(self.not_connected().await);
            }
            return self.read_web_page(request).await;
        };
        self.abilities_of(&catalog.account());
        let page = self.pages.page(catalog.as_ref(), request).await;
        let mut page = match page {
            Ok(page) => page,
            Err(e) => {
                let web = request.sort.is_own() && request.find.is_empty();
                if web && self.web_usable().await && matches!(e.kind(), "unavailable" | "timeout") {
                    return self.read_web_page(request).await.map_err(|_| e);
                }
                return Err(e);
            }
        };
        if uri == MusicPage::ADD_TO && self.abilities.has(Ability::NewPlaylist) {
            self.offer_new_list(&mut page);
        }
        let items = page.sections.iter().flat_map(|s| &s.items);
        if items.clone().any(|item| item.kind == MusicKind::Track) {
            if self.likes.is_empty() {
                self.learn_likes(catalog.as_ref(), SIGNS).await;
            }
            self.pages.sign(&mut page, &self.likes);
        }
        self.shelf.places.sign(&mut page);
        Ok(page)
    }

    async fn read_web_page(&self, request: &PageRequest) -> ServiceResult<MusicPage> {
        let uri = request.uri.as_str();
        if !request.sort.is_own() || !request.find.is_empty() {
            return Err(self.offline());
        }
        // The pages of the player's own connection are fuller: they are not replaced.
        let keeps = self.catalog().is_none();
        if request.from == 0
            && !request.fresh
            && keeps
            && let Some(page) = self.pages.kept(WEB_ACCOUNT, uri)
        {
            return Ok(page);
        }
        let read = self.web_page(uri, request.from);
        let (page, complete) = in_time(pages::PAGE_TIME, read).await?;
        if request.from > 0 || !keeps {
            return Ok(page);
        }
        Ok(self.pages.keep(WEB_ACCOUNT, page, complete))
    }

    /// The first tile of the playlists to add to.
    fn offer_new_list(&self, page: &mut MusicPage) {
        let tile = MusicItem {
            kind: MusicKind::Playlist,
            uri: NEW_LIST.into(),
            title: "New playlist".into(),
            ..MusicItem::default()
        };
        match page.sections.first_mut() {
            Some(section) => section.items.insert(0, tile),
            None => page.sections.push(carlink_core::apps::MusicSection {
                items: vec![tile],
                ..Default::default()
            }),
        }
    }

    // ---- Finding ----

    /// What of the library has this name.
    async fn owned(&self, query: &str, kinds: &[MusicKind]) -> Vec<(Fit, MusicItem)> {
        let Some(catalog) = self.catalog() else {
            return Vec::new();
        };
        let library = self.pages.library(catalog.as_ref(), BESIDE).await;
        library.map_or(Vec::new(), |library| pages::own(&library, query, kinds))
    }

    /// Finds songs and everything else. What the owner has comes first.
    pub(super) async fn find(
        &self,
        query: &str,
        kinds: &[MusicKind],
        limit: usize,
    ) -> ServiceResult<Vec<MusicItem>> {
        let Some(catalog) = self.catalog() else {
            self.need_web_api().await?;
            let mut found = self.search_kinds(query, kinds, limit).await?;
            pages::best_first(query, &mut found);
            return Ok(found);
        };
        let everywhere = async {
            if self.web_usable().await
                && let Ok(found) = in_time(LOOKUP, self.search_kinds(query, kinds, limit)).await
            {
                return Ok(found);
            }
            pages::search(catalog.as_ref(), query, kinds, limit).await
        };
        let (own, found) = tokio::join!(self.owned(query, kinds), everywhere);
        let own: Vec<_> = own.into_iter().take(OWN_FIRST.min(limit)).collect();
        let mut found = match found {
            Ok(found) => found,
            Err(e) if own.is_empty() => return Err(e),
            Err(_) => Vec::new(),
        };
        pages::best_first(query, &mut found);
        found.retain(|item| own.iter().all(|(_, mine)| mine.uri != item.uri));
        let mut all: Vec<_> = own.into_iter().map(|(_, item)| item).collect();
        all.extend(found);
        Ok(all)
    }

    /// Turns the words of a wish into what is meant, as far as that can be found. Only words
    /// that are for songs are left as they are: the player starts the songs for them.
    pub(super) async fn meant(&self, target: MusicTarget) -> ServiceResult<MusicTarget> {
        let MusicTarget::Search { query, kind } = &target else {
            return Ok(target);
        };
        if query.trim().is_empty() {
            return Err(ServiceError::invalid("empty search"));
        }
        let uri = |uri: String| Ok(MusicTarget::Uri { uri });
        let list = matches!(
            kind,
            Some(MusicKind::Playlist | MusicKind::Show | MusicKind::Episode)
        );
        if !matches!(kind, Some(MusicKind::Track | MusicKind::Episode)) {
            // Without a kind only a full name counts, and an album is rather its song.
            let of = match kind {
                Some(kind) => vec![*kind],
                None => vec![MusicKind::Playlist, MusicKind::Show, MusicKind::Artist],
            };
            let own = self.owned(query, &of).await.into_iter().next();
            if let Some((_, item)) = own.filter(|(fit, _)| list || *fit == Fit::Exact) {
                return uri(item.uri);
            }
        }
        if self.web_usable().await {
            let kinds: Vec<_> = kind.iter().copied().collect();
            let found = in_time(LOOKUP, self.search_kinds(query, &kinds, 1)).await;
            if let Some(first) = found.ok().and_then(|found| found.into_iter().next()) {
                return uri(first.uri);
            }
        }
        if let Some(kind @ (MusicKind::Album | MusicKind::Artist)) = kind
            && let Some(catalog) = self.catalog()
            && let Ok(found) = pages::search(catalog.as_ref(), query, &[*kind], 1).await
            && let Some(first) = found.into_iter().next()
        {
            return uri(first.uri);
        }
        match kind {
            Some(MusicKind::Playlist) => Err(ServiceError::not_found(
                "I found no playlist of that name in your library",
            )),
            Some(MusicKind::Show) => Err(ServiceError::not_found(
                "I found no podcast of that name in your library",
            )),
            Some(MusicKind::Episode) => Err(ServiceError::not_found(
                "I found no episode of that name. Name the podcast instead",
            )),
            _ => Ok(target),
        }
    }

    /// The place where a podcast or an episode goes on. `None` for everything else, and for
    /// what starts at its beginning.
    pub(super) async fn goes_on(&self, target: &MusicTarget) -> Option<LocalCommand> {
        let places = &self.shelf.places;
        let (context, uri) = match target {
            MusicTarget::Uri { uri } => match kind_of(uri)? {
                MusicKind::Episode => (None, uri.clone()),
                MusicKind::Show => {
                    let mut episodes = self.pages.songs(uri);
                    if episodes.is_empty() {
                        let catalog = self.catalog()?;
                        let page = PageRequest::of(uri.as_str());
                        let read = self.pages.page(catalog.as_ref(), &page);
                        in_time(LOOKUP, read).await.ok()?;
                        episodes = self.pages.songs(uri);
                    }
                    let last = places.last_of(&episodes);
                    // The newest one is what somebody wants who heard none of them.
                    let next = last.or_else(|| episodes.into_iter().next())?;
                    (Some(uri.clone()), next)
                }
                _ => return None,
            },
            MusicTarget::InContext { context, uri } => match kind_of(uri)? {
                MusicKind::Episode => (Some(context.clone()), uri.clone()),
                _ => return None,
            },
            MusicTarget::Search { .. } => return None,
        };
        match (places.of(&uri), context) {
            (Some(at), context) => Some(LocalCommand::PlayFrom {
                context,
                uri,
                position_ms: u32::try_from(at).unwrap_or(0),
            }),
            (None, Some(context)) => Some(LocalCommand::PlayIn { context, uri }),
            (None, None) => None,
        }
    }

    /// Queues a song or an episode on the player here; returns it with its name when that is
    /// known. `None`: the player here cannot do it.
    pub(super) async fn queue_here(
        &self,
        target: &MusicTarget,
    ) -> ServiceResult<Option<MusicItem>> {
        let Some(player) = self.local().await else {
            return Ok(None);
        };
        self.loaded(player)?;
        let song = match target {
            MusicTarget::Search {
                query,
                kind: None | Some(MusicKind::Track),
            } => {
                let found = self.find(query, &[MusicKind::Track], 1).await?;
                let first = found.into_iter().next();
                first.ok_or_else(|| ServiceError::not_found("Spotify found no such song"))?
            }
            MusicTarget::Uri { uri } | MusicTarget::InContext { uri, .. } => {
                let kind = parse_spotify_uri(uri)
                    .map(|(kind, _)| kind)
                    .ok_or_else(|| ServiceError::invalid("not a Spotify URI"))?;
                if !matches!(kind, MusicKind::Track | MusicKind::Episode) {
                    return Err(ServiceError::invalid(ONLY_SONGS));
                }
                MusicItem {
                    kind,
                    uri: uri.clone(),
                    ..MusicItem::default()
                }
            }
            MusicTarget::Search { .. } => return Err(ServiceError::invalid(ONLY_SONGS)),
        };
        // The player itself has the queue, also without the internet.
        player.send(LocalCommand::Queue(song.uri.clone()))?;
        if !song.title.is_empty() {
            return Ok(Some(song));
        }
        let named = self.pages.song(&song.uri).filter(|s| !s.title.is_empty());
        let named = match (named, self.catalog()) {
            (None, Some(catalog)) => pages::item(catalog.as_ref(), &song.uri, NAME).await,
            (named, _) => named,
        };
        Ok(Some(named.unwrap_or(song)))
    }

    // ---- Changes ----

    fn tell_saved(&self, uri: &str, saved: Option<bool>) {
        self.events.publish(CoreEvent::MusicSaved {
            uri: uri.into(),
            saved,
        });
    }

    /// Likes a song, saves an album, follows an artist, a playlist or a podcast.
    pub(super) async fn save(&self, uri: &str, on: bool) -> ServiceResult<()> {
        let kind = kind_of(uri).ok_or_else(|| ServiceError::invalid("This cannot be saved"))?;
        if kind == MusicKind::Track {
            let done = self.like_song(uri, on).await;
            self.tell_saved(uri, self.likes.shown(uri));
            return done;
        }
        if kind == MusicKind::Episode {
            return Err(ServiceError::invalid("Episodes cannot be saved here"));
        }
        let catalog = self.connection().await?;
        let _turn = self.shelf.turn.lock().await;
        if kind == MusicKind::Playlist {
            let lists = in_time(LOOKUP, self.pages.owned(catalog.as_ref())).await?;
            let there = lists.iter().find(|list| list.uri == uri);
            if there.is_some_and(|list| list.own) && !on {
                return Err(ServiceError::invalid(
                    "This playlist is yours: delete it in the Spotify app",
                ));
            }
            // Twice in the library would be seen twice.
            if there.is_some() && on {
                self.pages.saved(uri, true);
                self.tell_saved(uri, Some(true));
                return Ok(());
            }
        }
        let done = in_time(CHANGE, catalog.save(uri, on)).await;
        let done = self.tried(Ability::Save(kind), done);
        self.library_changed();
        match &done {
            Ok(()) => {
                self.pages.saved(uri, on);
                self.tell_saved(uri, Some(on));
            }
            // Nothing changed.
            Err(ServiceError::NotSupported(_)) => self.tell_saved(uri, Some(!on)),
            Err(_) => {
                // The page asks for the truth when it is opened again.
                self.pages.list_changed(uri);
                self.tell_saved(uri, None);
            }
        }
        done
    }

    /// The songs to add for something.
    async fn songs_of(&self, catalog: &dyn Catalog, uri: &str) -> ServiceResult<Vec<String>> {
        match kind_of(uri) {
            Some(MusicKind::Track | MusicKind::Episode) => Ok(vec![uri.to_string()]),
            Some(MusicKind::Album) => {
                let asked = [uri.to_string()];
                let album = in_time(LOOKUP, catalog.albums(&asked)).await?;
                let songs = album.into_iter().next().map(|album| album.tracks);
                let songs = songs.filter(|songs| !songs.is_empty());
                songs.ok_or_else(|| ServiceError::not_found("Spotify does not have that any more"))
            }
            _ => Err(ServiceError::invalid(
                "Only songs, episodes and albums can be added",
            )),
        }
    }

    /// Adds to a playlist of the owner, or to a new one; returns its name.
    pub(super) async fn add_to(&self, playlist: &str, uri: &str) -> ServiceResult<String> {
        let catalog = self.connection().await?;
        let _turn = self.shelf.turn.lock().await;
        let songs = self.songs_of(catalog.as_ref(), uri).await?;
        let (playlist, name, songs) = if playlist == NEW_LIST {
            let name = self.new_name(catalog.as_ref()).await?;
            let made = in_time(CHANGE, catalog.create_list(&name)).await;
            let made = self.tried(Ability::NewPlaylist, made);
            self.library_changed();
            (made?, name, songs)
        } else {
            let list = in_time(LOOKUP, catalog.list(playlist)).await?;
            if !list.own {
                return Err(ServiceError::denied("This playlist is not yours"));
            }
            let there: std::collections::HashSet<String> = list.uris().into_iter().collect();
            let missing: Vec<_> = songs.into_iter().filter(|s| !there.contains(s)).collect();
            if missing.is_empty() {
                return Err(ServiceError::invalid("It is already in this playlist"));
            }
            (playlist.to_string(), list.name, missing)
        };
        let change = ListChange::Add(songs);
        self.change_list(catalog.as_ref(), &playlist, &change, Ability::AddToPlaylist)
            .await?;
        Ok(name)
    }

    /// Takes one line out of a playlist of the owner; returns its name.
    pub(super) async fn take_out(
        &self,
        playlist: &str,
        uri: &str,
        uid: Option<&str>,
    ) -> ServiceResult<String> {
        let catalog = self.connection().await?;
        if kind_of(playlist) != Some(MusicKind::Playlist) {
            return Err(ServiceError::invalid("This is no playlist"));
        }
        let _turn = self.shelf.turn.lock().await;
        let lists = in_time(LOOKUP, self.pages.owned(catalog.as_ref())).await?;
        let list = lists.into_iter().find(|l| l.uri == playlist && l.own);
        let list = list.ok_or_else(|| ServiceError::denied("This playlist is not yours"))?;
        let change = ListChange::Remove {
            uri: uri.into(),
            uid: uid.map(String::from),
        };
        let ability = Ability::RemoveFromPlaylist;
        self.change_list(catalog.as_ref(), playlist, &change, ability)
            .await?;
        Ok(list.name)
    }

    async fn change_list(
        &self,
        catalog: &dyn Catalog,
        playlist: &str,
        change: &ListChange,
        ability: Ability,
    ) -> ServiceResult<()> {
        let done = in_time(CHANGE, catalog.change_list(playlist, change)).await;
        let done = self.tried(ability, done);
        self.pages.list_changed(playlist);
        self.library_changed();
        done
    }

    /// A name that no playlist of the owner has.
    async fn new_name(&self, catalog: &dyn Catalog) -> ServiceResult<String> {
        let lists = in_time(LOOKUP, self.pages.owned(catalog)).await?;
        let name = |n: usize| format!("My playlist {n}");
        let free = |n: &usize| lists.iter().all(|list| list.name != name(*n));
        Ok(name((1..).find(free).unwrap_or(1)))
    }

    /// The words of a song. Nobody keeps them.
    pub(super) async fn words(&self, uri: &str) -> ServiceResult<Lyrics> {
        let none = || ServiceError::not_found("There are no words for this song");
        if kind_of(uri) != Some(MusicKind::Track) {
            return Err(none());
        }
        let catalog = self.connection().await?;
        let answer = in_time(LOOKUP, catalog.lyrics(uri)).await;
        match self.tried(Ability::Lyrics, answer) {
            Ok(answer) => pages::read_lyrics(&answer, uri).ok_or_else(none),
            Err(ServiceError::NotFound(_)) => Err(none()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests;
