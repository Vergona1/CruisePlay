//! The music pages by name, for pictures and tests of the demo.

use super::*;
use crate::screen::Screen;

/// An own playlist of the demo, and one of somebody else.
const OWN: &str = "spotify:playlist:demo";
const FOUND: &str = "spotify:playlist:found";

impl ShellApp {
    /// Opens a page of the demo by its name. `false` when there is none of it.
    pub(crate) fn show_music_page(&mut self, name: &str) -> bool {
        self.open(Screen::NowPlaying);
        if self.music.spots.is_empty() {
            self.start_music();
        }
        let tell = |app: &mut Self, command| app.send(ShellCommand::Music(command));
        let episode = |app: &mut Self| {
            // Its page knows the day.
            let show = PageKey::of("spotify:show:demo");
            app.ask_page(show.request());
            app.send(ShellCommand::Music(MusicCommand::Play {
                target: uri_target("spotify:episode:demo1"),
                options: PlayOptions::default(),
            }));
        };
        match name.trim_start_matches("music-") {
            "player" => {
                let shuffle = MusicCommand::SetShuffle { on: true };
                tell(self, shuffle);
                let timer = Some(SleepTimer::After { minutes: 30 });
                tell(self, MusicCommand::SetSleep { timer });
                tell(self, MusicCommand::Resume);
            }
            "player-one" => {
                let mode = RepeatMode::One;
                tell(self, MusicCommand::SetRepeat { mode });
            }
            "player-episode" => episode(self),
            "player-elsewhere" => {
                let device = "demo2".to_owned();
                tell(self, MusicCommand::PlayOn { device });
            }
            "more" => self.music.push(Spot::Menu(Subject::Playing)),
            "more-episode" => {
                episode(self);
                self.music.push(Spot::Menu(Subject::Playing));
            }
            "more-song" => {
                let item = MusicItem {
                    uri: "spotify:track:demo2".into(),
                    title: "Morning Radio".into(),
                    subtitle: Some("Sample Band".into()),
                    image_url: Some("demo:2".into()),
                    artist_uri: Some("spotify:artist:demo".into()),
                    album_uri: Some("spotify:album:demo".into()),
                    uid: Some("demo2".into()),
                    saved: Some(true),
                    ..MusicItem::default()
                };
                // Its page knows whether it is liked.
                self.ask_page(PageKey::of(OWN).request());
                self.open_song_menu(&item, Some(OWN.into()));
            }
            "home" | "home-phone" => self.open_music_page(MusicPage::HOME),
            "liked" => self.open_music_page(MusicPage::LIKED),
            "artist" => self.open_music_page("spotify:artist:demo"),
            "album" => self.open_music_page("spotify:album:demo"),
            "playlist" => self.open_music_page(OWN),
            "podcast" => self.open_music_page("spotify:show:demo"),
            "queue" => self.open_music_page(MusicPage::QUEUE),
            "queue-cleared" => {
                tell(self, MusicCommand::ClearQueue);
                let (songs, now_ms) = (vec!["spotify:track:demo5".into()], self.now_ms());
                self.state.queue_cleared(songs, now_ms);
                self.open_music_page(MusicPage::QUEUE);
            }
            "recents" => self.open_music_page(MusicPage::RECENTS),
            "add-to" => self.follow(
                &mut Vec::new(),
                &Go::AddTo("spotify:track:demo0".into()),
                "",
                0,
            ),
            "list" | "sort" => {
                self.show_place(FOUND, |place| place.sort = MusicSort::Title);
                if name.ends_with("sort") {
                    self.open_choice(Choice::Sort);
                }
            }
            "list-find" => {
                self.show_place(FOUND, |place| {
                    (place.text, place.find) = ("ro".into(), "ro".into());
                });
                self.open_find();
            }
            "library" => self.show_place(MusicPage::LIBRARY, |place| {
                place.sort = MusicSort::Added;
            }),
            "library-kind" => self.show_place(MusicPage::LIBRARY, |place| {
                place.sort = MusicSort::Added;
                place.kind = Some("Playlists".into());
            }),
            "search" => self.open_music_search(),
            "results" => {
                self.open_music_search();
                self.music_query = "a".into();
                let (request_id, query) = (self.request_id(), "a".into());
                tell(self, MusicCommand::Search { request_id, query });
                self.show_music_results();
            }
            "speed" => {
                episode(self);
                self.open_choice(Choice::Speed);
            }
            "sleep" => {
                let timer = Some(SleepTimer::After { minutes: 30 });
                tell(self, MusicCommand::SetSleep { timer });
                self.open_choice(Choice::Sleep);
            }
            "lyrics" => self.music.push(Spot::Lyrics(Scroll::default())),
            "devices" => self.open_choice(Choice::Devices),
            "sound" => {
                let (key, value) = ("apps.spotify.bitrate_kbps".to_owned(), 160.into());
                self.send(ShellCommand::SetSetting { key, value });
                self.open_choice(Choice::Sound);
            }
            _ => return false,
        }
        true
    }

    fn show_place(&mut self, uri: &str, set: impl FnOnce(&mut Place)) {
        let mut place = Place::of(uri);
        set(&mut place);
        self.music.push(Spot::Page(place));
        self.ask_page_again(false);
    }
}
