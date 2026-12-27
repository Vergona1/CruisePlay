//! Asks whether the playing song is liked, and changes it.
//!
//! The library of the account tells it, through the player's own connection; without that
//! the Web API does, for a song on another device. [`crate::spotify_likes`] puts the answers
//! together. Nothing is given up while the song is there: a question without an answer is
//! asked again with growing pauses.

use tokio::sync::broadcast;

use super::status::Ability;
use super::*;
use crate::spotify_likes::{Verdict, Wish};

/// Longest wait for an answer about the song.
const LOOKUP: Duration = Duration::from_secs(8);
/// Longest wait for each step of a change.
const CHANGE: Duration = Duration::from_secs(10);
/// Longest look whether a song is liked already, before it is liked: saving it twice does
/// no harm, losing the tap does.
const BEFORE_LIKE: Duration = Duration::from_secs(4);

/// The library is looked at again this often: a like made on the phone is to be seen soon.
const AGAIN: Duration = Duration::from_secs(45);
/// The same while the music is paused.
const AGAIN_PAUSED: Duration = Duration::from_secs(5 * 60);
/// How often it is looked whether the player is connected. Asks nobody.
const CONNECTED: Duration = Duration::from_secs(2);

/// Recordings asked for at once, and the pause after them. One of them is the song that
/// plays: it has a record, so an answer without that one is not believed.
const FEW: usize = 50;
const PAUSE: Duration = Duration::from_secs(2);
/// The same while the player still loads the song: the music comes first.
const FEW_BESIDE: usize = 12;
/// And when there was no answer before.
const FEWEST: usize = 4;

/// Songs that come next whose records are asked for with the one that plays.
const NEXT: usize = 6;

const NOT_KNOWN_YET: &str = "Your liked songs are still being read, try again in a minute";

/// The song that a like is shown for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Current {
    uri: String,
    playing: bool,
    /// The player in this process has it.
    here: bool,
}

/// When to look again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    After(Duration),
    /// Something had no answer.
    Failed,
    /// The same, of the Web API: it counts the questions.
    WebFailed,
}

impl Next {
    fn wait(self, tries: u32) -> Duration {
        let doubled = |first: u64, most: u64| {
            Duration::from_secs((first << tries.saturating_sub(1).min(8)).min(most))
        };
        match self {
            Self::After(wait) => wait,
            Self::Failed => doubled(2, 30),
            Self::WebFailed => doubled(15, 240),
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

fn is_song(uri: &str) -> bool {
    matches!(parse_spotify_uri(uri), Some((MusicKind::Track, _)))
}

/// Keeps the sign of the playing song true until shutdown.
pub(crate) async fn follow(
    player: Arc<SpotifyPlayer>,
    mut news: broadcast::Receiver<CoreEvent>,
    mut stop: Shutdown,
) {
    if !player.cfg.enabled {
        return;
    }
    let mut tries = 0;
    loop {
        let song = player.current();
        let next = tokio::select! {
            _ = stop.wait() => return,
            next = player.look(song.as_ref(), tries) => next,
            () = player.is_other(&mut news, &song) => {
                tries = 0;
                continue;
            }
        };
        tries = match next {
            Next::After(_) => 0,
            Next::Failed | Next::WebFailed => tries + 1,
        };
        tokio::select! {
            _ = stop.wait() => return,
            () = tokio::time::sleep(next.wait(tries)) => {}
            () = player.is_other(&mut news, &song) => tries = 0,
            () = player.like_doubt.notified() => tries = 0,
        }
    }
}

impl SpotifyPlayer {
    fn current(&self) -> Option<Current> {
        let here = self.local.get().and_then(|player| player.now());
        let (now, here) = match here {
            Some(now) => (now, true),
            None => (self.there().clone()?, false),
        };
        Some(Current {
            uri: now.uri.filter(|uri| is_song(uri))?,
            playing: now.playing,
            here,
        })
    }

    /// Resolves when another song is there, it goes on, or the internet is back.
    async fn is_other(&self, news: &mut broadcast::Receiver<CoreEvent>, song: &Option<Current>) {
        loop {
            match news.recv().await {
                Ok(CoreEvent::InternetBack) => return,
                Ok(CoreEvent::NowPlaying(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    if self.current() != *song {
                        return;
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
            }
        }
    }

    /// Asks for what is not known of the song, shows it, and learns a few of the liked
    /// songs beside it.
    async fn look(&self, song: Option<&Current>, tries: u32) -> Next {
        let Some(song) = song else {
            return Next::After(AGAIN);
        };
        let again = Next::After(if song.playing { AGAIN } else { AGAIN_PAUSED });
        let Some(catalog) = self.catalog() else {
            if song.here || !self.web_usable().await {
                return Next::After(CONNECTED);
            }
            return match in_time(LOOKUP, self.ask_web(&song.uri)).await {
                Ok(()) => again,
                Err(_) => Next::WebFailed,
            };
        };
        self.likes.of(&catalog.account()).await;
        if let Some(record) = self.likes.record(&song.uri) {
            self.tell_record(&record);
        }
        self.show_like();
        let (library, record) = tokio::join!(
            // All of it is several pages. The next look goes on after those that came.
            self.read_library(catalog.as_ref(), LOOKUP * (1 + tries.min(3))),
            self.read_records(catalog.as_ref(), song),
        );
        if library.is_err() || record.is_err() {
            return Next::Failed;
        }
        // A slow connection brings fewer in time.
        let few = (self.few(song) >> tries.min(3)).max(FEWEST);
        let missing = self.likes.missing(few - 1);
        if !missing.is_empty() {
            let mut asked = missing.clone();
            if !missing.contains(&song.uri) {
                asked.push(song.uri.clone());
            }
            let Ok(mut found) = in_time(LOOKUP * 2, catalog.recordings(&asked)).await else {
                return Next::Failed;
            };
            let sure = found.iter().any(|record| record.uri == song.uri);
            if !sure && found.is_empty() {
                return Next::Failed;
            }
            found.retain(|record| missing.contains(&record.uri));
            self.likes.found(&missing, &found, sure);
            self.show_like();
        }
        self.likes.write().await;
        if missing.is_empty() {
            return again;
        }
        if self.likes.missing(1).is_empty() {
            let (liked, known) = self.likes.counts();
            tracing::info!(liked, known, "the recordings of the liked songs are known");
        }
        Next::After(PAUSE)
    }

    /// How many recordings can be asked for beside the music.
    fn few(&self, song: &Current) -> usize {
        let Some(player) = self.local.get().filter(|_| song.here) else {
            return FEW;
        };
        // Without a song the player loads one that was not loaded ahead: somebody waits.
        match player.stock().playing {
            Some(song) if song.whole => FEW,
            _ => FEW_BESIDE,
        }
    }

    async fn read_library(&self, catalog: &dyn Catalog, limit: Duration) -> ServiceResult<()> {
        let read = async {
            loop {
                let asked = self.likes.changes();
                let saved = catalog.saved().await?;
                // Otherwise a change came in between, and this is from before it.
                if let Some(news) = self.likes.library(&saved, asked) {
                    return Ok(news);
                }
            }
        };
        if in_time(limit, read).await? {
            self.library_changed();
        }
        self.show_like();
        Ok(())
    }

    /// Reads the library for the signs of a page, when nothing of it is known yet.
    pub(super) async fn learn_likes(&self, catalog: &dyn Catalog, limit: Duration) {
        self.likes.of(&catalog.account()).await;
        let _ = self.read_library(catalog, limit).await;
    }

    async fn read_record(
        &self,
        catalog: &dyn Catalog,
        uri: &str,
        limit: Duration,
    ) -> ServiceResult<()> {
        if self.likes.record(uri).is_none() {
            let asked = [uri.to_string()];
            let found = in_time(limit, catalog.tracks(&asked)).await?;
            found.iter().for_each(|record| self.likes.learn(record));
        }
        Ok(())
    }

    /// The records of the song and of those that come next: their sign is right from
    /// the first moment then.
    async fn read_records(&self, catalog: &dyn Catalog, song: &Current) -> ServiceResult<()> {
        let mut wanted = vec![song.uri.clone()];
        if let Some(player) = self.local.get().filter(|_| song.here) {
            let ahead = player.stock().ahead.into_iter().map(|next| next.uri);
            wanted.extend(ahead.filter(|uri| is_song(uri)).take(NEXT));
        }
        wanted.retain(|uri| self.likes.record(uri).is_none());
        if wanted.is_empty() {
            return Ok(());
        }
        for record in in_time(LOOKUP, catalog.tracks(&wanted)).await? {
            self.likes.learn(&record);
            self.tell_record(&record);
        }
        self.show_like();
        match self.likes.record(&song.uri) {
            Some(_) => Ok(()),
            None => Err(ServiceError::not_found("no record of the song")),
        }
    }

    fn tell_record(&self, record: &crate::spotify_pages::TrackRecord) {
        if let Some(player) = self.local.get() {
            player.learned(record);
        }
    }

    /// Asks the Web API about one song.
    async fn ask_web(&self, uri: &str) -> ServiceResult<()> {
        let asked = [("uris", uri.to_string())];
        let path = "/me/library/contains";
        let answer = self.api(reqwest::Method::GET, path, &asked, None).await?;
        let liked = answer
            .as_ref()
            .and_then(|answer| answer.get(0))
            .and_then(Value::as_bool)
            .ok_or_else(|| ServiceError::backend("Spotify did not tell about the song"))?;
        self.likes.told(uri, liked);
        self.show_like();
        Ok(())
    }

    /// Shows what is known about the song now.
    fn show_like(&self) {
        let Some(song) = self.current() else {
            return;
        };
        // Held to the end: an older sign must not come after a newer one.
        let mut last = self.like_told.lock().unwrap_or_else(|p| p.into_inner());
        let (shown, verdict) = (self.likes.shown(&song.uri), self.likes.verdict(&song.uri));
        if song.here {
            if let Some(player) = self.local.get() {
                player.liked(&song.uri, shown);
            }
        } else {
            let news = {
                let mut there = self.there();
                let same = |now: &&mut NowPlaying| now.uri.as_ref() == Some(&song.uri);
                there.as_mut().filter(same).and_then(|now| {
                    let news = now.liked != shown;
                    now.liked = shown;
                    news.then(|| now.clone())
                })
            };
            if news.is_some() {
                self.publish_now(news);
            }
        }
        if verdict == Verdict::Unknown {
            return;
        }
        let told = Some((song.uri, verdict));
        if *last != told {
            *last = told;
            // Neither the song nor its URI: the log may be shown to somebody.
            let (liked, known) = self.likes.counts();
            tracing::info!(found = verdict.in_words(), liked, known, "like of the song");
        }
    }

    /// Likes the song that plays, or takes that back. It shows at once; the old sign is
    /// back when Spotify refuses.
    pub(super) async fn like(&self, liked: bool) -> ServiceResult<()> {
        let local = self.local().await;
        if self.catalog().is_none() {
            self.need_web_api().await?;
        }
        let uri = match local {
            // A song of another device goes into the same library.
            Some(player) => {
                let now = player.now().or_else(|| self.there().clone());
                now.ok_or_else(|| ServiceError::unavailable("Nothing is playing"))?
                    .uri
            }
            None => {
                if self.there().is_none() {
                    let seen = self.now_playing_json().await?;
                    self.see(seen)
                        .ok_or_else(|| ServiceError::not_found("nothing is playing"))?;
                }
                self.there().as_ref().and_then(|now| now.uri.clone())
            }
        };
        let uri = uri
            .filter(|uri| is_song(uri))
            .ok_or_else(|| ServiceError::not_found("the current item cannot be saved"))?;
        self.save(&uri, liked).await
    }

    /// Likes any song, or takes that back.
    pub(super) async fn like_song(&self, uri: &str, liked: bool) -> ServiceResult<()> {
        let catalog = self.catalog();
        match &catalog {
            Some(catalog) => self.abilities_of(&catalog.account()),
            None => self.need_web_api().await?,
        }
        let wish = self.likes.wish(uri, liked);
        self.show_like();
        let done = {
            // One after the other, and only the last tap of several.
            let _turn = self.like_turn.lock().await;
            let done = self.change_like(&wish, uri, liked, catalog.as_deref());
            self.tried(Ability::Save(MusicKind::Track), done.await)
        };
        drop(wish);
        self.show_like();
        if done.is_err() {
            // The change may have come through all the same.
            self.like_doubt.notify_one();
        }
        done
    }

    async fn change_like(
        &self,
        wish: &Wish<'_>,
        uri: &str,
        liked: bool,
        catalog: Option<&dyn Catalog>,
    ) -> ServiceResult<()> {
        if wish.is_over() {
            return Ok(());
        }
        let mut known = Ok(());
        if let Some(catalog) = catalog {
            self.likes.of(&catalog.account()).await;
            let limit = if liked { BEFORE_LIKE } else { CHANGE };
            let (library, record) = tokio::join!(
                self.read_library(catalog, limit),
                self.read_record(catalog, uri, limit),
            );
            known = library.and(record);
        }
        let there = self.likes.matches(uri);
        let change = match (liked, there.is_empty()) {
            // Another release is enough: a second one would be there twice.
            (true, false) => Vec::new(),
            (true, true) => vec![uri.to_string()],
            // What is really in the library, not what plays.
            (false, false) => there,
            (false, true) if catalog.is_none() => vec![uri.to_string()],
            (false, true) if known.is_err() => return known,
            (false, true) if self.likes.verdict(uri) == Verdict::Unknown => {
                return Err(ServiceError::unavailable(NOT_KNOWN_YET));
            }
            (false, true) => Vec::new(),
        };
        for song in &change {
            match catalog {
                Some(catalog) => in_time(CHANGE, catalog.save(song, liked)).await?,
                None => {
                    // The library endpoint (UNCONFIRMED for 2026: see README).
                    let method = match liked {
                        true => reqwest::Method::PUT,
                        false => reqwest::Method::DELETE,
                    };
                    let asked = [("uris", song.clone())];
                    in_time(CHANGE, self.api(method, "/me/library", &asked, None)).await?;
                }
            }
            self.likes.told(song, liked);
        }
        if !change.is_empty() {
            self.library_changed();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
