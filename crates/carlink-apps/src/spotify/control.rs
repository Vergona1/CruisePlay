//! What the screen can do with the player in this process beyond play and pause: what comes
//! next, another order, the sleep timer, the speed of podcasts and the other devices.
//!
//! The timer lives only in memory. It ends with the player, a restart of it and a power cut.
//!
//! ASSUMED: nobody has moved the music to another device with this player yet. It is offered
//! until Spotify clearly refuses it, and again after somebody else signed in.

use std::collections::HashMap;

use carlink_core::music::{
    DeviceKind, MusicDevice, MusicOrigin, MusicStatus, PageRequest, PlayOptions, SPEEDS, SleepLeft,
    SleepTimer, SoundSettings,
};
use tokio::time::Instant;

use super::*;
use crate::spotify_local::{LocalState, NextSong};
use crate::spotify_pages::TrackRecord;

/// The time that is left is told this often.
const TOLD_EVERY: Duration = Duration::from_secs(60);
/// Longest wait for the names of the songs that come next.
const NAMES: Duration = Duration::from_secs(4);
/// Longest wait for the name of a list that was started elsewhere.
const LIST_NAME: Duration = Duration::from_secs(8);
/// How long it is before each try to find that name, seconds.
const NAME_TRIES: [u64; 5] = [0, 5, 15, 60, 300];
/// Longest wait for all songs of a list in another order, and the most that are played.
const ORDER: Duration = Duration::from_secs(10);
const ORDER_MOST: usize = 10_000;

pub(super) const ELSEWHERE: &str = "The music plays on another device: do that there";
const NOT_NEXT: &str = "That song is not up next any more";
const NOT_QUEUED: &str = "That song is not in the queue any more";
const NO_MOVES: &str = "Spotify does not let this player move the music";

/// When the music stops by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sleep {
    At(Instant),
    EndOfItem,
}

/// Everything of this module that lasts.
#[derive(Debug, Default)]
pub(super) struct Control {
    sleep: Mutex<Option<Sleep>>,
    /// The account that may not move the music.
    stays: Mutex<Option<String>>,
    /// Something of this changed.
    news: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the screen shows of something that was started.
pub(super) fn started(now: NowPlaying) -> MusicItem {
    let uri = now.uri.unwrap_or_default();
    MusicItem {
        kind: parse_spotify_uri(&uri).map_or(MusicKind::Track, |(kind, _)| kind),
        uri,
        title: now.title,
        subtitle: now.artist,
        duration_ms: now.duration_ms,
        image_url: now.image_url,
        artist_uri: now.artist_uri,
        album_uri: now.album_uri,
        ..MusicItem::default()
    }
}

/// Publishes the status and the devices whenever they change, ends the sleep timer, and finds
/// the name of a list that was started elsewhere. Until shutdown.
pub(crate) async fn follow(player: Arc<SpotifyPlayer>, mut stop: Shutdown) {
    let Some(here) = player.local.get().cloned() else {
        return;
    };
    let mut state = here.state();
    let mut open = true;
    let mut status = None;
    let mut devices = Vec::new();
    let mut named = None;
    let mut naming = FuturesUnordered::new();
    loop {
        let list = {
            let now = state.borrow_and_update();
            if now.devices != devices {
                devices.clone_from(&now.devices);
                let devices = Arc::new(devices.clone());
                player.events.publish(CoreEvent::MusicDevices(devices));
            }
            now.context_uri.clone()
        };
        let next = player.sleep_goes_on(here.as_ref());
        let is = player.music_status();
        if status.as_ref() != Some(&is) {
            player.events.publish(CoreEvent::MusicStatus(is.clone()));
            status = Some(is);
        }
        if named != list {
            let title = here.now().and_then(|now| now.context_title);
            named.clone_from(&list);
            if let Some(list) = list.filter(|_| title.is_none()) {
                naming.push(player.name_list(here.as_ref(), list));
            }
        }
        tokio::select! {
            _ = stop.wait() => return,
            () = player.control.news.notified() => {}
            changed = state.changed(), if open => open = changed.is_ok(),
            () = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {}
            Some(()) = naming.next(), if !naming.is_empty() => {}
        }
    }
}

impl SpotifyPlayer {
    /// The player in this process, for what only that one can do.
    fn here(&self) -> ServiceResult<&dyn LocalPlayer> {
        let player = self.local.get().map(Arc::as_ref);
        player.ok_or_else(|| ServiceError::not_supported(ELSEWHERE))
    }

    fn state_here(&self) -> ServiceResult<LocalState> {
        Ok(self.here()?.state().borrow().clone())
    }

    /// The part of the status that is about playing.
    pub(super) fn player_status(&self, status: &mut MusicStatus) {
        let Ok(state) = self.state_here() else {
            return;
        };
        status.can.up_next = true;
        status.can.edit_queue = true;
        status.can.speed = true;
        status.can.sleep = true;
        status.can.devices = !self.stays_here();
        status.next_rev = state.next_rev;
        status.online = Some(state.online);
        status.sound = state.sound.map(|sound| SoundSettings {
            similar_songs: sound.similar_songs.or(state.account_similar),
            ..sound
        });
        status.sleep = lock(&self.control.sleep).map(|sleep| match sleep {
            Sleep::EndOfItem => SleepLeft::EndOfItem,
            Sleep::At(at) => {
                let left = at.saturating_duration_since(Instant::now());
                let seconds = left.as_secs_f64().round() as u32;
                SleepLeft::After { seconds }
            }
        });
    }

    // ---- What comes next ----

    fn queued(state: &LocalState, uid: &str) -> bool {
        let is = |song: &NextSong| song.uid.as_deref() == Some(uid);
        let mut queue = state.next.iter().filter(|s| s.origin == MusicOrigin::Queue);
        queue.any(is)
    }

    pub(super) fn go_to(&self, uri: &str, uid: Option<&str>) -> ServiceResult<()> {
        let is = |song: &NextSong| song.uri == uri && (uid.is_none() || song.uid.as_deref() == uid);
        if !self.state_here()?.next.iter().any(is) {
            return Err(ServiceError::not_found(NOT_NEXT));
        }
        self.here()?.send(LocalCommand::SkipTo {
            uri: uri.into(),
            uid: uid.map(String::from),
        })
    }

    pub(super) fn take_from_queue(&self, uid: &str) -> ServiceResult<()> {
        if !Self::queued(&self.state_here()?, uid) {
            return Err(ServiceError::not_found(NOT_QUEUED));
        }
        self.here()?.send(LocalCommand::RemoveQueued(uid.into()))
    }

    pub(super) fn move_in_queue(&self, uid: &str, before: Option<&str>) -> ServiceResult<()> {
        let state = self.state_here()?;
        if before == Some(uid) {
            return Ok(());
        }
        if ![Some(uid), before]
            .into_iter()
            .flatten()
            .all(|uid| Self::queued(&state, uid))
        {
            return Err(ServiceError::not_found(NOT_QUEUED));
        }
        self.here()?.send(LocalCommand::MoveQueued {
            uid: uid.into(),
            before: before.map(String::from),
        })
    }

    pub(super) fn empty_queue(&self) -> ServiceResult<()> {
        self.here()?.send(LocalCommand::ClearQueue)
    }

    /// The page of what comes next, as the player has it.
    pub(super) async fn queue_page(&self) -> ServiceResult<MusicPage> {
        let state = self.state_here()?;
        let list = self.here()?.now().and_then(|now| now.context_title);
        let (records, whole) = self.records_of(&state.next).await;
        let stock = self.here()?.stock();
        let item = |song: &NextSong| {
            let kind = parse_spotify_uri(&song.uri).map_or(MusicKind::Track, |(kind, _)| kind);
            let record = records.get(&song.uri);
            let loaded = stock.ahead.iter().find(|loaded| loaded.uri == song.uri);
            let title = record
                .map(|record| record.title.clone())
                .or_else(|| loaded.map(|loaded| loaded.title.clone()))
                .filter(|title| !title.is_empty());
            let artists = record.map_or(&[][..], |record| &record.artists);
            let names: Vec<_> = artists.iter().map(|a| a.name.as_str()).collect();
            let album = record.and_then(|record| record.album.as_ref());
            let known = |uri: &String| Some(uri.clone()).filter(|uri| !uri.is_empty());
            MusicItem {
                kind,
                uri: song.uri.clone(),
                uid: song.uid.clone(),
                title: title.unwrap_or_else(|| match kind {
                    MusicKind::Episode => "Episode".into(),
                    _ => "Song".into(),
                }),
                subtitle: (!names.is_empty()).then(|| names.join(", ")),
                duration_ms: record.and_then(|record| record.duration_ms),
                image_url: album.and_then(|album| album.image.clone()),
                artist_uri: artists.first().and_then(|artist| known(&artist.uri)),
                album_uri: album.and_then(|album| known(&album.uri)),
                saved: self.likes.shown(&song.uri),
                ..MusicItem::default()
            }
        };
        let section = |origin, title: String| {
            let songs = state.next.iter().filter(|song| song.origin == origin);
            carlink_core::apps::MusicSection {
                title,
                items: songs.map(item).collect(),
                origin: Some(origin),
            }
        };
        let next_from = match &list {
            Some(list) => format!("Next from {list}"),
            None => "Next".into(),
        };
        let mut sections = vec![
            section(MusicOrigin::Queue, "Your queue".into()),
            section(MusicOrigin::List, next_from),
            section(MusicOrigin::Similar, "Similar songs".into()),
        ];
        sections.retain(|section| !section.items.is_empty());
        Ok(MusicPage {
            uri: MusicPage::QUEUE.into(),
            title: "Up next".into(),
            subtitle: list,
            sections,
            incomplete: !whole,
            ..MusicPage::default()
        })
    }

    /// What is known of these songs, and whether all of them were found. Without a connection
    /// that is what was looked up before.
    async fn records_of(&self, next: &[NextSong]) -> (HashMap<String, TrackRecord>, bool) {
        let is_song = |uri: &String| matches!(parse_spotify_uri(uri), Some((MusicKind::Track, _)));
        let mut missing: Vec<String> = next.iter().map(|song| song.uri.clone()).collect();
        missing.retain(is_song);
        missing.sort_unstable();
        missing.dedup();
        let mut records = HashMap::new();
        missing.retain(|uri| match self.likes.record(uri) {
            Some(record) => {
                records.insert(uri.clone(), record);
                false
            }
            None => true,
        });
        if missing.is_empty() {
            return (records, true);
        }
        let Some(catalog) = self.catalog() else {
            return (records, false);
        };
        let found = tokio::time::timeout(NAMES, catalog.recordings(&missing)).await;
        for record in found.ok().and_then(Result::ok).into_iter().flatten() {
            self.likes.learn(&record);
            records.insert(record.uri.clone(), record);
        }
        let whole = missing.iter().all(|uri| records.contains_key(uri));
        (records, whole)
    }

    // ---- Another order ----

    /// Plays something in random order or not, and in the order of the screen. One command:
    /// a list that cannot start changes nothing of what plays.
    pub(super) async fn play_ordered(
        &self,
        target: MusicTarget,
        options: PlayOptions,
    ) -> ServiceResult<MusicItem> {
        self.premium_again().await?;
        let player = self.local.get().map(Arc::as_ref);
        let Some(player) = player.filter(|p| p.online() || p.now().is_some()) else {
            if !options.sort.is_own() {
                return Err(self.offline());
            }
            // The Web API has two commands for it.
            let item = self.play(target).await?;
            if let Some(on) = options.shuffle {
                self.set_shuffle(on).await?;
            }
            return Ok(item);
        };
        let target = self.meant(target).await?;
        let (context, uri) = match self.local_command(&target).await? {
            LocalCommand::Play(list) if pages::can_shuffle(&list) => (list, None),
            LocalCommand::PlayIn { context, uri } => (context, Some(uri)),
            // A song has no order.
            command => return Ok(started(self.play_locally(player, command).await?)),
        };
        let order = match options.sort.is_own() {
            true => Vec::new(),
            false => self.in_order(&context, options.sort).await?,
        };
        let command = LocalCommand::PlayWith {
            context,
            uri,
            shuffle: options.shuffle,
            order,
        };
        Ok(started(self.play_locally(player, command).await?))
    }

    /// The songs of a list as the screen shows them in this order.
    async fn in_order(
        &self,
        list: &str,
        sort: carlink_core::music::MusicSort,
    ) -> ServiceResult<Vec<String>> {
        if let Some(songs) = self.pages.ordered(list, sort).filter(|s| !s.is_empty()) {
            return Ok(songs);
        }
        let read = async {
            let mut songs: Vec<String> = Vec::new();
            loop {
                let request = PageRequest {
                    from: u32::try_from(songs.len()).unwrap_or(u32::MAX),
                    sort,
                    ..PageRequest::of(list)
                };
                let page = self.page(&request).await?;
                if page.incomplete {
                    // Its songs would be missing without a word.
                    return Err(ServiceError::unavailable(
                        "Spotify did not give the whole list",
                    ));
                }
                let before = songs.len();
                let items = page.sections.into_iter().flat_map(|section| section.items);
                let is_song =
                    |i: &MusicItem| matches!(i.kind, MusicKind::Track | MusicKind::Episode);
                songs.extend(items.filter(is_song).map(|item| item.uri));
                let all = page.total.map_or(0, |total| total as usize).min(ORDER_MOST);
                if songs.len() == before || songs.len() >= all {
                    return Ok(songs);
                }
            }
        };
        let songs = tokio::time::timeout(ORDER, read).await;
        let songs = songs
            .unwrap_or_else(|_| Err(ServiceError::timeout("Spotify did not answer in time")))?;
        if songs.is_empty() {
            return Err(ServiceError::not_found("There are no songs in this list"));
        }
        Ok(songs)
    }

    // ---- The other devices ----

    fn stays_here(&self) -> bool {
        let mut stays = lock(&self.control.stays);
        if let Some(catalog) = self.catalog() {
            // Somebody else may be allowed to.
            stays.take_if(|account| *account != catalog.account());
        }
        stays.is_some()
    }

    pub(super) fn known_devices(&self) -> ServiceResult<Vec<MusicDevice>> {
        let mut devices = self.state_here()?.devices;
        if self.stays_here() {
            return Err(ServiceError::not_supported(NO_MOVES));
        }
        if !self.here()?.online() {
            return Err(self.offline());
        }
        devices.sort_by_key(|device| !device.here);
        Ok(devices)
    }

    pub(super) async fn move_to(&self, id: &str) -> ServiceResult<()> {
        let devices = self.known_devices()?;
        let device = devices.iter().find(|device| device.id == id);
        let device = device
            .ok_or_else(|| ServiceError::not_found("That device cannot be reached any more"))?;
        if device.here {
            return self.bring_here().await;
        }
        if device.active {
            return Ok(());
        }
        let moved = self.here()?.hand_to(id).await;
        let Err(ServiceError::NotSupported(_)) = moved else {
            return moved;
        };
        let account = self.catalog().map(|catalog| catalog.account());
        *lock(&self.control.stays) = Some(account.unwrap_or_default());
        self.events
            .publish(CoreEvent::MusicStatus(self.music_status()));
        Err(ServiceError::not_supported(NO_MOVES))
    }

    pub(super) async fn bring_here(&self) -> ServiceResult<()> {
        self.premium_again().await?;
        let player = self.here()?;
        if !player.online() && player.now().is_none() {
            return Err(self.offline());
        }
        local::take_over(player).await
    }

    /// What another device plays, as far as the connection of the player here tells. Not the
    /// phone: its music comes here by itself.
    pub(super) async fn other_device(&self, player: &dyn LocalPlayer) -> Option<NowPlaying> {
        let there = player.elsewhere().filter(|there| there.playing)?;
        let devices = player.state().borrow().devices.clone();
        let device = devices.into_iter().find(|device| device.active)?;
        if device.here || device.kind == DeviceKind::Phone {
            return None;
        }
        let song = NextSong {
            uri: there.uri.clone(),
            uid: None,
            origin: MusicOrigin::List,
        };
        let (mut records, whole) = self.records_of(&[song]).await;
        let record = match records.remove(&there.uri) {
            Some(record) => record,
            // Asked again with the next look, which is not soon.
            None if !whole => return None,
            None => TrackRecord {
                title: "Episode".into(),
                ..TrackRecord::default()
            },
        };
        let names: Vec<_> = record.artists.iter().map(|a| a.name.as_str()).collect();
        let album = record.album.unwrap_or_default();
        Some(NowPlaying {
            source: MediaSource::Spotify,
            title: record.title,
            artist: (!names.is_empty()).then(|| names.join(", ")),
            album: Some(album.title).filter(|title| !title.is_empty()),
            image_url: album.image,
            duration_ms: record.duration_ms,
            liked: self.likes.shown(&there.uri),
            uri: Some(there.uri),
            context_uri: there.context_uri.filter(|list| pages::is_list(list)),
            playing: true,
            device: Some(device.name),
            out_of_reach: true,
            ..NowPlaying::default()
        })
    }

    // ---- Sleep and speed ----

    pub(super) fn sleep_after(&self, timer: Option<SleepTimer>) -> ServiceResult<()> {
        let player = self.here()?;
        let sleep = match timer {
            None => None,
            Some(SleepTimer::After { minutes }) => {
                if !(1..=SleepTimer::MAX_MINUTES).contains(&minutes) {
                    return Err(ServiceError::invalid("That is no time for the sleep timer"));
                }
                let after = Duration::from_secs(u64::from(minutes) * 60);
                Some(Sleep::At(Instant::now() + after))
            }
            Some(SleepTimer::EndOfItem) => Some(Sleep::EndOfItem),
        };
        if sleep.is_some() {
            self.loaded(player)?;
        }
        let ends = sleep == Some(Sleep::EndOfItem);
        if ends || player.state().borrow().stops_after_song {
            player.send(LocalCommand::StopAfterSong(ends))?;
        }
        *lock(&self.control.sleep) = sleep;
        self.control.news.notify_one();
        Ok(())
    }

    /// The timer goes with the player that it belongs to.
    pub(super) fn sleep_is_over(&self) {
        *lock(&self.control.sleep) = None;
        self.control.news.notify_one();
    }

    /// Ends the timer when it is time, and says when to look again.
    fn sleep_goes_on(&self, player: &dyn LocalPlayer) -> Option<Instant> {
        let ended = !player.state().borrow().stops_after_song;
        let now = Instant::now();
        let mut sleep = lock(&self.control.sleep);
        match *sleep {
            Some(Sleep::At(at)) if at > now => {
                // Whole minutes are left each time.
                let left = at - now;
                let into = left.as_millis() % TOLD_EVERY.as_millis();
                let into = match into {
                    0 => TOLD_EVERY,
                    into => Duration::from_millis(into as u64),
                };
                return Some(now + into.min(left));
            }
            Some(Sleep::At(_)) => {
                *sleep = None;
                drop(sleep);
                // First, or the phone goes on in place of the music here. Also when a call has
                // paused the music: it does not go on after that.
                self.wishes.sleep();
                // Without internet the music may be silent now and go on later.
                let plays = player.now().is_some_and(|now| now.playing)
                    || player.is_starting()
                    || player.stock().dry;
                if plays && let Err(e) = player.send(LocalCommand::Pause) {
                    tracing::warn!(kind = e.kind(), "the sleep timer could not stop the music");
                }
                tracing::info!("the sleep timer is over");
            }
            Some(Sleep::EndOfItem) if ended => *sleep = None,
            _ => {}
        }
        None
    }

    pub(super) fn play_faster(&self, percent: u16) -> ServiceResult<()> {
        if !SPEEDS.contains(&percent) {
            return Err(ServiceError::invalid("The player does not have this speed"));
        }
        self.here()?.set_speed(percent);
        Ok(())
    }

    // ---- The name of a list ----

    /// Names the list that plays, as long as it does.
    async fn name_list(&self, player: &dyn LocalPlayer, uri: String) {
        for wait in NAME_TRIES {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            if player.state().borrow().context_uri.as_ref() != Some(&uri) {
                return;
            }
            if let Some(title) = self.name_of(&uri).await {
                let songs = Vec::new();
                return player.playing_list(Some(PlayedList { uri, title, songs }));
            }
        }
    }

    async fn name_of(&self, uri: &str) -> Option<String> {
        if uri == MusicPage::LIKED {
            return Some("Liked Songs".into());
        }
        let known = |title: &String| !title.is_empty();
        if let Some((title, _)) = self.pages.list(uri).filter(|(title, _)| known(title)) {
            return Some(title);
        }
        let asked = tokio::time::timeout(LIST_NAME, self.ask_name(uri)).await;
        asked.ok().flatten().filter(known)
    }

    async fn ask_name(&self, uri: &str) -> Option<String> {
        let catalog = self.catalog()?;
        let asked = [uri.to_string()];
        match parse_spotify_uri(uri)?.0 {
            MusicKind::Playlist => catalog.list(uri).await.ok().map(|list| list.name),
            MusicKind::Album => {
                let found = catalog.albums(&asked).await.ok()?;
                found.into_iter().next().map(|album| album.title)
            }
            MusicKind::Artist => {
                let found = catalog.artists(&asked).await.ok()?;
                found.into_iter().next().map(|artist| artist.name)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
