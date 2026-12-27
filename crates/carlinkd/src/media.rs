//! Play, pause and skip from the car's buttons, whoever is playing.

use std::sync::Arc;

use carlink_core::{
    AppId, MusicPlayer, SeekTo, ServiceError, ServiceResult, ShellEvent, VideoPlayer,
};

use crate::hub::{Hub, Snapshot};

/// The player the car's buttons act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Music,
    Video,
}

/// The player in front; with neither in front, the one that plays. The phone
/// counts as music and comes first: it stopped the others.
pub fn owner(state: &Snapshot) -> Owner {
    match state.front() {
        _ if state.phone.is_some() => Owner::Music,
        AppId::YouTube if state.video.open => Owner::Video,
        AppId::Spotify => Owner::Music,
        // A muted preview does not take the buttons from the music.
        _ if state.video.open && (state.video.is_heard() || state.now.is_none()) => Owner::Video,
        _ => Owner::Music,
    }
}

fn is_playing(state: &Snapshot) -> bool {
    match owner(state) {
        Owner::Video => state.video.playing,
        // What nobody here can pause is no reason to ask for a pause: Play brings it here.
        Owner::Music => (state.now.as_ref()).is_some_and(|n| n.playing && !n.out_of_reach),
    }
}

fn button_failure(owner: Owner, command: &str, error: ServiceError) -> ShellEvent {
    let player = match owner {
        Owner::Music => "music",
        Owner::Video => "video",
    };
    crate::ipc::failure(&format!("{player}.{command}"), error)
}

/// Both players.
#[derive(Clone)]
pub struct Media {
    pub hub: Arc<Hub>,
    pub music: Arc<dyn MusicPlayer>,
    pub video: Arc<dyn VideoPlayer>,
}

impl Media {
    fn owner(&self) -> Owner {
        self.hub.read(owner)
    }

    /// Tells the driver why a button of the car did nothing, as after a tap.
    pub fn tell_failure(&self, command: &str, error: ServiceError) {
        self.hub.show(button_failure(self.owner(), command, error));
    }

    /// Whether the player that the buttons are for plays.
    pub fn plays(&self) -> bool {
        self.hub.read(is_playing)
    }

    pub async fn toggle(&self) -> ServiceResult<()> {
        if self.plays() {
            self.pause().await
        } else {
            self.resume().await
        }
    }

    pub async fn pause(&self) -> ServiceResult<()> {
        match self.owner() {
            Owner::Music => self.music.pause().await,
            Owner::Video => self.video.pause().await,
        }
    }

    pub async fn resume(&self) -> ServiceResult<()> {
        match self.owner() {
            Owner::Music => self.music.resume().await,
            Owner::Video => self.video.resume().await,
        }
    }

    pub async fn next(&self) -> ServiceResult<()> {
        match self.owner() {
            Owner::Music => self.music.next().await,
            Owner::Video => self.video.next().await,
        }
    }

    pub async fn previous(&self) -> ServiceResult<()> {
        match self.owner() {
            Owner::Music => self.music.previous().await,
            Owner::Video => self.video.previous().await,
        }
    }

    pub async fn seek(&self, to: SeekTo) -> ServiceResult<()> {
        match self.owner() {
            Owner::Music => self.music.seek(to).await,
            Owner::Video => self.video.seek(to).await,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use carlink_core::VideoStatus;

    fn track() -> carlink_core::NowPlaying {
        let json = serde_json::json!({"source": "spotify", "title": "Here", "playing": true});
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn the_phone_hides_the_song_of_the_player_here_and_gives_it_back() {
        let hub = Hub::new(20);
        let title = || hub.read(|s| s.now.as_ref().map(|n| n.title.clone()));
        let mut phone = track();
        phone.title = "Phone".into();
        hub.phone(Some(phone));
        hub.on_core(carlink_core::CoreEvent::NowPlaying(Some(track().into())));
        assert_eq!(title().as_deref(), Some("Phone"));
        hub.phone(None);
        assert_eq!(title().as_deref(), Some("Here"));
    }

    fn state(front: AppId, open: bool, playing: bool) -> Snapshot {
        Snapshot {
            foreground: Some(front),
            video: VideoStatus {
                open,
                playing,
                ..VideoStatus::default()
            },
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_button_that_did_nothing_says_why() {
        let error = || ServiceError::unavailable("Spotify is not connected");
        let ShellEvent::CommandFailed { command, error } =
            button_failure(Owner::Music, "next", error())
        else {
            panic!("not a failure");
        };
        assert_eq!(command, "music.next");
        let words = "Could not control the music: Spotify is not connected";
        assert_eq!(error.message(), words);
    }

    #[test]
    fn a_speaker_at_home_does_not_turn_play_into_pause() {
        let mut speaker = state(AppId::Waze, false, false);
        speaker.now = Some(carlink_core::NowPlaying {
            device: Some("Made-up speaker".into()),
            out_of_reach: true,
            ..track()
        });
        assert!(!is_playing(&speaker));
        // With the second sign-in it can be paused from here.
        speaker.now.as_mut().unwrap().out_of_reach = false;
        assert!(is_playing(&speaker));
    }

    #[test]
    fn the_player_in_front_wins_then_the_one_that_plays() {
        assert_eq!(owner(&state(AppId::YouTube, true, false)), Owner::Video);
        assert_eq!(owner(&state(AppId::Spotify, true, true)), Owner::Music);
        assert_eq!(owner(&state(AppId::Waze, true, true)), Owner::Video);
        assert_eq!(owner(&state(AppId::Waze, false, false)), Owner::Music);
        // Beside a muted preview the buttons stay with the music.
        let mut preview = state(AppId::Waze, true, true);
        preview.video.muted = true;
        preview.now = Some(track());
        assert_eq!(owner(&preview), Owner::Music);
        let hub = Hub::new(20);
        hub.show(carlink_core::ShellEvent::Foreground {
            app: AppId::YouTube,
        });
        hub.phone(Some(carlink_core::NowPlaying {
            source: carlink_core::MediaSource::Phone,
            ..track()
        }));
        assert_eq!(hub.read(owner), Owner::Music);
    }
}
