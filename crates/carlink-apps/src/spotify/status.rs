//! What the screen may offer, and what Spotify turned out not to allow.
//!
//! ASSUMED: nobody has tried these on the real service with this player. So all of them are
//! offered at first, and the first clear refusal takes one away: it is said once, and the
//! control is gone until somebody signs in anew. No connection, no answer in time or too many
//! requests are no refusal.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use carlink_core::apps::{MusicKind, SignInState};
use carlink_core::event::CoreEvent;
use carlink_core::music::MusicStatus;
use carlink_core::{ServiceError, ServiceResult, Shutdown};
use tokio::sync::broadcast::error::RecvError;

use super::SpotifyPlayer;

/// What can go into the library.
const SAVES: [MusicKind; 5] = [
    MusicKind::Track,
    MusicKind::Album,
    MusicKind::Artist,
    MusicKind::Playlist,
    MusicKind::Show,
];

/// Something that Spotify may refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Ability {
    Save(MusicKind),
    AddToPlaylist,
    RemoveFromPlaylist,
    NewPlaylist,
    Lyrics,
}

impl Ability {
    /// Why the control goes away.
    fn refused(self) -> &'static str {
        match self {
            Self::Save(MusicKind::Track) => "Spotify does not let this player like songs",
            Self::Save(MusicKind::Album) => "Spotify does not let this player save albums",
            Self::Save(MusicKind::Artist) => "Spotify does not let this player follow artists",
            Self::Save(MusicKind::Playlist) => "Spotify does not let this player follow playlists",
            Self::Save(_) => "Spotify does not let this player follow podcasts",
            Self::AddToPlaylist => "Spotify does not let this player add to playlists",
            Self::RemoveFromPlaylist => "Spotify does not let this player change playlists",
            Self::NewPlaylist => "Spotify does not let this player make playlists",
            Self::Lyrics => "Spotify does not give this player the words of songs",
        }
    }
}

#[derive(Default)]
pub(super) struct Abilities {
    /// The account that was refused something, and what.
    refused: Mutex<(String, HashSet<Ability>)>,
    library_rev: AtomicU64,
}

impl Abilities {
    fn lock(&self) -> std::sync::MutexGuard<'_, (String, HashSet<Ability>)> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn has(&self, ability: Ability) -> bool {
        !self.lock().1.contains(&ability)
    }

    /// Whose abilities these are; `true` when another account gets back what the last one
    /// was refused.
    fn of(&self, account: &str) -> bool {
        let mut refused = self.lock();
        if refused.0 == account {
            return false;
        }
        refused.0 = account.into();
        !std::mem::take(&mut refused.1).is_empty()
    }

    fn all_again(&self) -> bool {
        !std::mem::take(&mut self.lock().1).is_empty()
    }
}

/// Gives back what was refused as soon as somebody signs in, also into the same account.
pub(super) async fn follow_sign_ins(player: Arc<SpotifyPlayer>, mut stop: Shutdown) {
    let mut events = player.events.subscribe();
    let mut before = SignInState::SignedIn;
    loop {
        let event = tokio::select! {
            _ = stop.wait() => return,
            event = events.recv() => event,
        };
        match event {
            Ok(CoreEvent::Spotify(status)) => {
                let now = status.connect_device;
                if now == SignInState::SignedIn && before != now && player.abilities.all_again() {
                    player.tell_status();
                }
                before = now;
            }
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

impl SpotifyPlayer {
    /// The part of the status that is about the library and the catalogue.
    pub(super) fn library_status(&self, status: &mut MusicStatus) {
        let can = &self.abilities;
        status.library_rev = can.library_rev.load(Ordering::SeqCst);
        if self.local.get().is_none() {
            // Another device plays, and only the Web API knows it.
            status.can.save = vec![MusicKind::Track];
            return;
        }
        let saves = SAVES.into_iter();
        status.can.save = saves.filter(|kind| can.has(Ability::Save(*kind))).collect();
        status.can.add_to_playlist = can.has(Ability::AddToPlaylist);
        status.can.remove_from_playlist = can.has(Ability::RemoveFromPlaylist);
        status.can.lyrics = can.has(Ability::Lyrics);
        status.can.radio = true;
    }

    pub(super) fn tell_status(&self) {
        use carlink_core::services::MusicPlayer;
        self.events
            .publish(CoreEvent::MusicStatus(self.music_status()));
    }

    /// Another account starts with everything again.
    pub(super) fn abilities_of(&self, account: &str) {
        if self.abilities.of(account) {
            self.tell_status();
        }
    }

    /// The library or a playlist is another one now: pages that show it are asked for again.
    pub(super) fn library_changed(&self) {
        self.pages.library_changed();
        self.abilities.library_rev.fetch_add(1, Ordering::SeqCst);
        self.tell_status();
    }

    /// Puts a refusal into words, and takes away what was refused.
    pub(super) fn tried<T>(&self, ability: Ability, result: ServiceResult<T>) -> ServiceResult<T> {
        let Err(ServiceError::NotSupported(_)) = result else {
            return result;
        };
        if self.abilities.lock().1.insert(ability) {
            tracing::info!(?ability, "Spotify does not allow this");
            self.tell_status();
        }
        Err(ServiceError::not_supported(ability.refused()))
    }
}
