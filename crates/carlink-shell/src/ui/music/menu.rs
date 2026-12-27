//! What can be done with a song, an episode or a page beyond playing it: a page of rows.
//! A row that would not work is not there.

use super::*;

/// What the menu is about.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Subject {
    /// What plays now.
    Playing,
    /// A song of a list.
    Song {
        item: Box<MusicItem>,
        /// The own playlist it stands in, from which it can be taken.
        list: Option<String>,
    },
    /// A whole page.
    Page { uri: String },
}

/// What a row does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Go {
    /// A command, and back to where it came from.
    Do(MusicCommand),
    /// The same without leaving: it can be tapped again.
    Switch(MusicCommand),
    /// The radio of something, and its name.
    Radio(String, String),
    /// Something begins to play.
    Start(MusicCommand),
    Page(String),
    Menu(Subject),
    AddTo(String),
    Choice(Choice),
    Lyrics,
}

/// A sign below the button of a page. Few of them have their word beside them.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sign {
    pub(super) icon: IconKind,
    pub(super) word: &'static str,
    /// The same where there is less room.
    pub(super) short: &'static str,
    pub(super) go: Go,
}

/// A row of the menu.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub(super) icon: IconKind,
    pub(super) label: &'static str,
    /// How it is set now.
    pub(super) value: String,
    pub(super) go: Go,
}

impl Entry {
    fn new(icon: IconKind, label: &'static str, go: Go) -> Self {
        let value = String::new();
        Self {
            icon,
            label,
            value,
            go,
        }
    }

    fn with(self, value: String) -> Self {
        Self { value, ..self }
    }

    /// The same as a sign on a page.
    pub(super) fn sign(self) -> Sign {
        let short = match self.icon {
            IconKind::PlaylistAdd => "Add",
            IconKind::Artist => "Artist",
            _ => self.label,
        };
        let (icon, word, go) = (self.icon, self.label, self.go);
        Sign {
            icon,
            word,
            short,
            go,
        }
    }

    /// It leads to a page of its own.
    fn leads(&self) -> bool {
        !matches!(
            self.go,
            Go::Do(_) | Go::Switch(_) | Go::Radio(..) | Go::Start(_)
        )
    }
}

impl ShellApp {
    /// What can be done now.
    pub(super) fn menu_entries(&self, of: &Subject, now_ms: u64) -> Vec<Entry> {
        match of {
            Subject::Playing => self.playing_entries(now_ms),
            Subject::Song { item, list } => self.song_entries(item, list.as_deref()),
            Subject::Page { uri } => self.page_entries(uri),
        }
    }

    fn playing_entries(&self, now_ms: u64) -> Vec<Entry> {
        let (can, sound) = (&self.state.music.can, self.state.music.sound);
        let Some(track) = self.song().filter(|_| !self.phone_plays()) else {
            return Vec::new();
        };
        let episode = track.is_episode();
        let mut all = Vec::new();
        if episode {
            if let Some(speed) = track.speed_pct.filter(|_| can.speed) {
                let entry = Entry::new(IconKind::Speed, "Speed", Go::Choice(Choice::Speed));
                all.push(entry.with(speed_word(speed)));
            }
            if let Some(uri) = track.album_uri.clone() {
                let go = Go::Page(uri);
                all.push(Entry::new(IconKind::Podcast, "Go to podcast", go));
            }
        } else if can.lyrics && track.uri.is_some() {
            all.push(Entry::new(IconKind::Lyrics, "Lyrics", Go::Lyrics));
        }
        if let Some(uri) = track.uri.clone() {
            all.extend(self.add_entry(uri.clone()));
            if can.radio && !episode {
                let go = Go::Radio(uri, format!("{} radio", track.title));
                all.push(Entry::new(IconKind::Radio, "Song radio", go));
            }
        }
        // The timer is for the player here.
        if can.sleep && track.device.is_none() {
            let left = self.state.sleep.left(now_ms);
            let value = left.map_or_else(|| "Off".to_owned(), |left| sleep_word(left, episode));
            let entry = Entry::new(IconKind::Moon, "Sleep timer", Go::Choice(Choice::Sleep));
            all.push(entry.with(value));
        }
        if can.devices {
            let there = track.device.clone();
            let value = there.unwrap_or_else(|| THIS_CAR.to_owned());
            let entry = Entry::new(IconKind::Devices, "Playing on", Go::Choice(Choice::Devices));
            all.push(entry.with(value));
        }
        if let Some(sound) = self.shown_sound(now_ms).filter(|_| sound.is_some()) {
            let entry = Entry::new(IconKind::Sound, "Sound", Go::Choice(Choice::Sound));
            all.push(entry.with(quality_word(sound.quality_kbps).to_owned()));
        }
        all
    }

    fn song_entries(&self, item: &MusicItem, list: Option<&str>) -> Vec<Entry> {
        let can = &self.state.music.can;
        let uri = || item.uri.clone();
        let mut all = Vec::new();
        if !item.gone {
            let target = uri_target(&item.uri);
            let go = Go::Do(MusicCommand::Queue { target });
            all.push(Entry::new(IconKind::Plus, "Add to queue", go));
        }
        if can.saves(item.kind) {
            // What the page says now, and not when the menu was opened.
            let mut found = self.state.music_results.iter().rev();
            let found = found.find(|found| found.uri == item.uri);
            let told = self.state.pages.item(&item.uri).or(found);
            let told = told.unwrap_or(item);
            let saved = self.state.pages.saved(&item.uri, told.saved) == Some(true);
            let (uri, on) = (uri(), !saved);
            let label = if saved { "Liked" } else { "Like" };
            let go = Go::Switch(MusicCommand::SetSaved { uri, on });
            all.push(Entry::new(IconKind::Heart, label, go));
        }
        if !item.gone {
            all.extend(self.add_entry(uri()));
        }
        if let Some(uri) = item.artist_uri.clone() {
            let go = Go::Page(uri);
            all.push(Entry::new(IconKind::Artist, "Go to artist", go));
        }
        if let Some(uri) = item.album_uri.clone() {
            let (icon, label) = match item.kind {
                MusicKind::Episode => (IconKind::Podcast, "Go to podcast"),
                _ => (IconKind::Album, "Go to album"),
            };
            all.push(Entry::new(icon, label, Go::Page(uri)));
        }
        if can.radio && !item.gone && item.kind == MusicKind::Track {
            let go = Go::Radio(uri(), format!("{} radio", item.title));
            all.push(Entry::new(IconKind::Radio, "Song radio", go));
        }
        if let Some(playlist) = list.filter(|_| can.remove_from_playlist) {
            let go = Go::Do(MusicCommand::RemoveFromPlaylist {
                playlist: playlist.to_owned(),
                uri: uri(),
                uid: item.uid.clone(),
            });
            let label = "Remove from this playlist";
            all.push(Entry::new(IconKind::MinusRing, label, go));
        }
        all
    }

    /// A page has few of them. Its own one stands on it when it is alone.
    pub(super) fn page_entries(&self, uri: &str) -> Vec<Entry> {
        let mut all = Vec::new();
        let page = self.state.pages.any(uri);
        let artist = page.and_then(|page| page.artist_uri.clone());
        if let Some(artist) = artist.filter(|artist| artist != uri) {
            let go = Go::Page(artist);
            all.push(Entry::new(IconKind::Artist, "Go to artist", go));
        }
        if kind_of(uri) == Some(MusicKind::Album) {
            all.extend(self.add_entry(uri.to_owned()));
        }
        all
    }

    fn add_entry(&self, uri: String) -> Option<Entry> {
        let can = self.state.music.can.add_to_playlist;
        can.then(|| Entry::new(IconKind::PlaylistAdd, "Add to playlist", Go::AddTo(uri)))
    }

    /// Draws the menu.
    pub(super) fn draw_menu(
        &mut self,
        pen: &Pen<'_>,
        a: &mut Vec<UiAction>,
        of: &Subject,
        now_ms: u64,
    ) {
        let entries = self.menu_entries(of, now_ms);
        let (title, below, face) = self.subject(of);
        self.draw_page_bar(pen, Some(&title), a, now_ms);
        let card = self.draw_choice_panel(pen, &face, &below, now_ms);
        rows::card(pen, card.left(), card.top(), card.width(), {
            settings::ROW * entries.len() as f32
        });
        for (i, entry) in entries.iter().enumerate() {
            let row = Row::of(card, settings::ROW, i, entries.len());
            let end = if entry.leads() {
                End::Leads(&entry.value)
            } else {
                End::Nothing
            };
            let line = Line {
                icon: Some(entry.icon),
                label: entry.label,
                below: None,
                end,
            };
            if line.draw(pen, row, ("menu", entry.label)) {
                self.follow(a, &entry.go, &title, now_ms);
            }
        }
    }

    /// Name, second line and picture of what the menu is about.
    fn subject(&self, of: &Subject) -> (String, String, Side) {
        let words = |text: Option<&String>| text.cloned().unwrap_or_default();
        match of {
            Subject::Playing => {
                let title = self.song().map(|t| t.title.clone()).unwrap_or_default();
                let (below, face) = self.song_card();
                (title, below, face)
            }
            Subject::Song { item, .. } => {
                let face = Side {
                    url: words(item.image_url.as_ref()),
                    kind: item.kind,
                    uri: item.uri.clone(),
                };
                (item.title.clone(), words(item.subtitle.as_ref()), face)
            }
            Subject::Page { uri } => {
                let page = self.state.pages.any(uri).cloned().unwrap_or_default();
                let face = Side {
                    url: words(page.image_url.as_ref()),
                    kind: kind_of(uri).unwrap_or(MusicKind::Album),
                    uri: uri.clone(),
                };
                (page.title.clone(), words(page.subtitle.as_ref()), face)
            }
        }
    }

    /// Does what stands on a row or on a sign.
    pub(super) fn follow(&mut self, a: &mut Vec<UiAction>, go: &Go, title: &str, now_ms: u64) {
        match go.clone() {
            Go::Switch(command) => a.push(send(command)),
            Go::Do(command) => {
                a.push(send(command));
                self.music.back();
            }
            Go::Radio(uri, name) => {
                a.push(send(MusicCommand::Radio { uri }));
                if matches!(self.music.spot(), Spot::Menu(_)) {
                    self.music.back();
                }
                self.show_starting(&name, now_ms);
            }
            Go::Start(command) => {
                a.push(send(command));
                self.show_starting(title, now_ms);
            }
            Go::Menu(subject) => self.music.push(Spot::Menu(subject)),
            Go::Page(uri) => self.open_music_page(&uri),
            Go::AddTo(uri) => {
                self.open_music_page(MusicPage::ADD_TO);
                if let Some(Spot::Page(place)) = self.music.spots.last_mut() {
                    place.adds = Some(uri);
                }
            }
            Go::Choice(choice) => self.open_choice(choice),
            Go::Lyrics => self.music.push(Spot::Lyrics(Scroll::default())),
        }
    }
}
