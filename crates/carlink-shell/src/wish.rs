//! What was just tapped on the player and is not true yet. The player shows it at
//! once: the answer of a service in the internet may take seconds, and a second tap
//! must take the first one back, not repeat it.

use carlink_core::apps::{NowPlaying, RepeatMode, SeekTo};
use carlink_core::ipc::MusicCommand;
use carlink_core::music::{MusicDevice, SleepLeft, SleepTimer, SoundSettings};

/// How long a wish is shown when nothing is heard of it, ms. Then the truth is back.
pub(crate) const HOLD_MS: u64 = 4_000;
/// The same for a place in the song, ms.
const PLACE_MS: u64 = 1_500;
/// A report within this of the wanted place is the answer to it, ms.
const NEAR_MS: u64 = 3_000;

/// A place in the song and when it was right, ms.
#[derive(Debug, Clone, Copy, PartialEq)]
struct At {
    ms: u64,
    unix_ms: u64,
}

/// The wishes, each with the time when it was made, ms.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Wishes {
    playing: Option<(bool, u64)>,
    liked: Option<(bool, u64)>,
    shuffle: Option<(bool, u64)>,
    repeat: Option<(RepeatMode, u64)>,
    speed: Option<(u16, u64)>,
    place: Option<(At, u64)>,
}

/// Where the song is at a time.
pub(crate) fn position(now: &NowPlaying, unix_ms: u64) -> Option<u64> {
    let base = now.position_ms?;
    if !now.playing || now.updated_unix_ms == 0 {
        return Some(base);
    }
    let since = unix_ms.saturating_sub(now.updated_unix_ms);
    let all = base.saturating_add(now.played_on(since));
    Some(now.duration_ms.map_or(all, |end| all.min(end)))
}

fn same_song(a: &NowPlaying, b: &NowPlaying) -> bool {
    a.source == b.source && a.uri == b.uri && a.title == b.title
}

impl Wishes {
    fn is_empty(&self) -> bool {
        self.playing.is_none()
            && self.liked.is_none()
            && self.shuffle.is_none()
            && self.repeat.is_none()
            && self.speed.is_none()
            && self.place.is_none()
    }

    /// Takes in a command. `true` when it is a wish that shows on the player.
    pub(crate) fn note(
        &mut self,
        command: &MusicCommand,
        shown: &NowPlaying,
        now_ms: u64,
        unix_ms: u64,
    ) -> bool {
        match command {
            MusicCommand::Pause | MusicCommand::Resume => {
                let plays = matches!(command, MusicCommand::Resume);
                self.playing = Some((plays, now_ms));
            }
            MusicCommand::SetLiked { liked } => self.liked = Some((*liked, now_ms)),
            MusicCommand::SetShuffle { on } => self.shuffle = Some((*on, now_ms)),
            MusicCommand::SetRepeat { mode } => self.repeat = Some((*mode, now_ms)),
            MusicCommand::SetSpeed { percent } => self.speed = Some((*percent, now_ms)),
            MusicCommand::Seek { to } => {
                let from = match to {
                    SeekTo::Absolute { .. } => 0.0,
                    // Several steps add up: this is the place that is shown.
                    SeekTo::Relative { .. } => position(shown, unix_ms).unwrap_or(0) as f64,
                };
                let (SeekTo::Absolute { seconds } | SeekTo::Relative { seconds }) = to;
                let end = shown.duration_ms.unwrap_or(u64::MAX);
                let ms = ((from + seconds * 1_000.0).max(0.0) as u64).min(end);
                self.place = Some((At { ms, unix_ms }, now_ms));
            }
            _ => return false,
        }
        true
    }

    /// A command did not work. `true` when its wish was shown.
    pub(crate) fn failed(&mut self, command: &str) -> bool {
        match command {
            "music.pause" | "music.resume" => self.playing.take().is_some(),
            "music.set_liked" => self.liked.take().is_some(),
            "music.set_shuffle" => self.shuffle.take().is_some(),
            "music.set_repeat" => self.repeat.take().is_some(),
            "music.set_speed" => self.speed.take().is_some(),
            "music.seek" => self.place.take().is_some(),
            _ => false,
        }
    }

    /// What the player shows of `told`, the last word of the daemon. `new` when that
    /// has just come: then the wishes that it fulfils are over.
    pub(crate) fn show(
        &mut self,
        told: &NowPlaying,
        shown: Option<&NowPlaying>,
        new: bool,
        now_ms: u64,
        unix_ms: u64,
    ) -> NowPlaying {
        fn keep<T: PartialEq + Copy>(
            wish: &mut Option<(T, u64)>,
            told: Option<T>,
            now_ms: u64,
        ) -> Option<T> {
            let (want, since) = (*wish)?;
            if told == Some(want) || now_ms.saturating_sub(since) >= HOLD_MS {
                *wish = None;
            }
            wish.map(|(want, _)| want)
        }
        if shown.is_some_and(|shown| !same_song(shown, told)) {
            *self = Self::default();
        }
        let mut now = told.clone();
        if let Some(plays) = keep(&mut self.playing, Some(told.playing), now_ms) {
            // It stands still, or goes on, from where it is.
            now.position_ms = position(told, unix_ms);
            (now.playing, now.updated_unix_ms) = (plays, unix_ms);
        }
        if let Some(liked) = keep(&mut self.liked, told.liked, now_ms) {
            now.liked = Some(liked);
        }
        if let Some(on) = keep(&mut self.shuffle, told.shuffle, now_ms) {
            now.shuffle = Some(on);
        }
        if let Some(mode) = keep(&mut self.repeat, told.repeat, now_ms) {
            now.repeat = Some(mode);
        }
        if let Some(percent) = keep(&mut self.speed, told.speed_pct, now_ms) {
            // From where it is it goes on at the other speed.
            now.position_ms = position(&now, unix_ms);
            (now.speed_pct, now.updated_unix_ms) = (Some(percent), unix_ms);
        }
        if let Some((at, since)) = self.place {
            let wanted = NowPlaying {
                position_ms: Some(at.ms),
                updated_unix_ms: at.unix_ms,
                ..now.clone()
            };
            let there = |now: &NowPlaying| position(now, unix_ms).unwrap_or(0);
            let near = new && there(told).abs_diff(there(&wanted)) < NEAR_MS;
            if near || now_ms.saturating_sub(since) >= PLACE_MS {
                self.place = None;
            } else {
                now = wanted;
            }
        }
        now
    }

    /// How long until a wish is over by itself, ms.
    pub(crate) fn wait(&self, now_ms: u64) -> Option<u64> {
        if self.is_empty() {
            return None;
        }
        let times = [
            self.playing.map(|w| w.1),
            self.liked.map(|w| w.1),
            self.shuffle.map(|w| w.1),
            self.repeat.map(|w| w.1),
            self.speed.map(|w| w.1),
        ];
        let ends = times.into_iter().flatten().map(|since| since + HOLD_MS);
        let place = self.place.map(|w| w.1 + PLACE_MS);
        let next = ends.chain(place).min()?;
        Some(next.saturating_sub(now_ms).max(1))
    }
}

/// What was just chosen for the sound of the music, until the settings say it too.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Sound {
    wishes: Vec<(String, serde_json::Value, u64)>,
}

impl Sound {
    const KEYS: &str = "apps.spotify.";

    /// A setting was tapped.
    pub(crate) fn choose(&mut self, key: &str, value: &serde_json::Value, now_ms: u64) {
        let Some(key) = key.strip_prefix(Self::KEYS) else {
            return;
        };
        self.wishes.retain(|(known, ..)| known != key);
        self.wishes.push((key.to_owned(), value.clone(), now_ms));
    }

    /// The settings came: what they say too is no wish any more.
    pub(crate) fn tell(&mut self, told: Option<SoundSettings>) {
        let changes = |key: &str, value: &serde_json::Value| {
            told.is_some_and(|mut sound| {
                set(&mut sound, key, value);
                Some(sound) != told
            })
        };
        self.wishes.retain(|(key, value, _)| changes(key, value));
    }

    /// One could not be set.
    pub(crate) fn failed(&mut self) {
        self.wishes.clear();
    }

    /// `told` with what was just chosen.
    pub(crate) fn shown(&self, told: Option<SoundSettings>, now_ms: u64) -> Option<SoundSettings> {
        let mut sound = told?;
        for (key, value, at) in &self.wishes {
            if now_ms.saturating_sub(*at) < HOLD_MS {
                set(&mut sound, key, value);
            }
        }
        Some(sound)
    }
}

fn set(sound: &mut SoundSettings, key: &str, value: &serde_json::Value) {
    match (key, value.as_u64(), value.as_bool()) {
        ("bitrate_kbps", Some(kbps), _) => {
            sound.quality_kbps = u32::try_from(kbps).unwrap_or(sound.quality_kbps);
        }
        ("same_loudness", _, Some(on)) => sound.same_loudness = on,
        ("similar_songs", _, Some(on)) => sound.similar_songs = Some(on),
        _ => {}
    }
}

/// The sleep timer: what is left of it, as it was told or just chosen.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Sleep {
    told: Option<SleepLeft>,
    told_ms: u64,
    /// What was chosen here last. The daemon only tells what is left.
    chosen: Option<SleepTimer>,
    wish: Option<(Option<SleepTimer>, u64)>,
}

impl Sleep {
    /// The driver chose this; `None` turns it off.
    pub(crate) fn choose(&mut self, timer: Option<SleepTimer>, now_ms: u64) {
        self.wish = Some((timer, now_ms));
        self.chosen = timer;
    }

    /// The daemon told what is left.
    pub(crate) fn tell(&mut self, left: Option<SleepLeft>, now_ms: u64) {
        (self.told, self.told_ms) = (left, now_ms);
        if self
            .wish
            .is_some_and(|(timer, _)| timer.is_some() == left.is_some())
        {
            self.wish = None;
        }
        if left.is_none() && self.wish.is_none() {
            self.chosen = None;
        }
    }

    /// The command did not work.
    pub(crate) fn failed(&mut self) {
        (self.wish, self.chosen) = (None, None);
    }

    /// What is left of it now.
    pub(crate) fn left(&self, now_ms: u64) -> Option<SleepLeft> {
        let since = |at: u64| (now_ms.saturating_sub(at) / 1_000) as u32;
        let wish = self.wish;
        match wish.filter(|(_, at)| now_ms.saturating_sub(*at) < HOLD_MS) {
            Some((timer, at)) => timer.map(|timer| match timer {
                SleepTimer::After { minutes } => SleepLeft::After {
                    seconds: (u32::from(minutes) * 60).saturating_sub(since(at)),
                },
                SleepTimer::EndOfItem => SleepLeft::EndOfItem,
            }),
            None => self.told.map(|left| match left {
                SleepLeft::After { seconds } => SleepLeft::After {
                    seconds: seconds.saturating_sub(since(self.told_ms)),
                },
                SleepLeft::EndOfItem => left,
            }),
        }
    }

    /// Which choice holds: `Some(None)` is off. `None` when a timer runs that was not
    /// chosen here.
    pub(crate) fn chosen(&self, now_ms: u64) -> Option<Option<SleepTimer>> {
        match (self.left(now_ms), self.chosen) {
            (None, _) => Some(None),
            (Some(SleepLeft::EndOfItem), _) => Some(Some(SleepTimer::EndOfItem)),
            (Some(SleepLeft::After { seconds }), Some(SleepTimer::After { minutes }))
                if seconds <= u32::from(minutes) * 60 =>
            {
                Some(self.chosen)
            }
            _ => None,
        }
    }
}

/// The devices of the account, with the one that was just chosen as the active one.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Devices {
    told: Option<Vec<MusicDevice>>,
    /// The id of the device that was chosen, and when.
    wish: Option<(String, u64)>,
}

impl Devices {
    /// The daemon told them.
    pub(crate) fn tell(&mut self, items: Vec<MusicDevice>) {
        let there = |id: &str| items.iter().any(|d| d.active && d.id == id);
        if self.wish.as_ref().is_some_and(|(id, _)| there(id)) {
            self.wish = None;
        }
        self.told = Some(items);
    }

    /// The music shall go to this one.
    pub(crate) fn choose(&mut self, id: &str, now_ms: u64) {
        self.wish = Some((id.to_owned(), now_ms));
    }

    /// The music shall come here.
    pub(crate) fn choose_here(&mut self, now_ms: u64) {
        let here = self.told.iter().flatten().find(|d| d.here);
        self.wish = here.map(|d| (d.id.clone(), now_ms));
    }

    /// The command did not work.
    pub(crate) fn failed(&mut self) {
        self.wish = None;
    }

    /// The devices to show; `None` before the first answer.
    pub(crate) fn shown(&self, now_ms: u64) -> Option<Vec<MusicDevice>> {
        /// Moving the music takes its time.
        const MOVE_MS: u64 = 2 * HOLD_MS;
        let mut items = self.told.clone()?;
        let wish = self.wish.as_ref();
        if let Some((id, _)) = wish.filter(|(_, at)| now_ms.saturating_sub(*at) < MOVE_MS) {
            items.iter_mut().for_each(|d| d.active = d.id == *id);
        }
        Some(items)
    }

    #[cfg(test)]
    pub(crate) fn rename_all(&mut self, name: &str) {
        for device in self.told.iter_mut().flatten() {
            device.name = name.to_owned();
        }
    }

    /// Forgets the list: the daemon that told it is gone.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::apps::MediaSource;

    fn song() -> NowPlaying {
        serde_json::from_value(serde_json::json!({
            "source": MediaSource::Spotify, "title": "A", "uri": "spotify:track:a",
            "duration_ms": 200_000, "position_ms": 50_000, "playing": true,
            "updated_unix_ms": 1_000_000, "liked": false, "shuffle": false, "repeat": "off",
        }))
        .expect("a song")
    }

    const UNIX: u64 = 1_010_000;

    #[test]
    fn a_setting_of_the_sound_shows_at_once_and_ends_with_the_truth() {
        let told = Some(SoundSettings {
            quality_kbps: 160,
            same_loudness: false,
            similar_songs: None,
        });
        let mut sound = Sound::default();
        sound.choose("shell.theme", &serde_json::json!("night"), 0);
        sound.choose("apps.spotify.bitrate_kbps", &serde_json::json!(320), 0);
        sound.choose("apps.spotify.similar_songs", &serde_json::json!(false), 10);
        let shown = sound.shown(told, 100).unwrap();
        assert_eq!(
            (shown.quality_kbps, shown.similar_songs),
            (320, Some(false))
        );
        assert!(!shown.same_loudness);
        assert_eq!(sound.shown(told, HOLD_MS + 10), told);
        // An answer to the first tap leaves the second one.
        let first = told.map(|told| SoundSettings {
            quality_kbps: 320,
            ..told
        });
        sound.tell(first);
        assert_eq!(sound.shown(told, 100).unwrap().quality_kbps, 160);
        assert_eq!(sound.shown(told, 100).unwrap().similar_songs, Some(false));
        sound.failed();
        assert_eq!(sound.shown(told, 100), told);
        assert_eq!(sound.shown(None, 100), None);
    }

    #[test]
    fn a_wish_shows_until_the_player_has_it_or_time_is_up() {
        let told = song();
        let mut wishes = Wishes::default();
        assert!(wishes.note(&MusicCommand::SetLiked { liked: true }, &told, 0, UNIX));
        let show = |wishes: &mut Wishes, told: &NowPlaying, now| {
            wishes.show(told, Some(told), true, now, UNIX).liked
        };
        // Other news says nothing of it.
        assert_eq!(show(&mut wishes, &told, 500), Some(true));
        assert_eq!(wishes.wait(500), Some(3_500));
        // A second tap takes it back, and is a wish itself.
        wishes.note(&MusicCommand::SetLiked { liked: false }, &told, 600, UNIX);
        assert_eq!(show(&mut wishes, &told, 700), Some(false));
        wishes.note(&MusicCommand::SetLiked { liked: true }, &told, 800, UNIX);
        assert_eq!(show(&mut wishes, &told, 4_700), Some(true));
        assert_eq!(show(&mut wishes, &told, 4_800), Some(false), "it failed");
        assert_eq!(wishes.wait(4_800), None);
        // Fulfilled: what comes after it counts.
        wishes.note(&MusicCommand::SetLiked { liked: true }, &told, 5_000, UNIX);
        let liked = NowPlaying {
            liked: Some(true),
            ..song()
        };
        assert_eq!(show(&mut wishes, &liked, 5_100), Some(true));
        assert_eq!(show(&mut wishes, &told, 5_200), Some(false));
    }

    #[test]
    fn a_new_song_has_no_wishes_of_the_last_one() {
        let told = song();
        let mut wishes = Wishes::default();
        wishes.note(&MusicCommand::SetLiked { liked: true }, &told, 0, UNIX);
        let next = NowPlaying {
            title: "B".into(),
            uri: Some("spotify:track:b".into()),
            ..song()
        };
        let shown = wishes.show(&next, Some(&told), true, 100, UNIX);
        assert_eq!(shown, next);
    }

    #[test]
    fn a_paused_song_stands_where_it_was() {
        let told = song();
        let mut wishes = Wishes::default();
        wishes.note(&MusicCommand::Pause, &told, 0, UNIX);
        let shown = wishes.show(&told, Some(&told), false, 0, UNIX);
        assert!(!shown.playing);
        assert_eq!(position(&shown, UNIX + 9_000), Some(60_000));
    }

    #[test]
    fn the_chosen_place_stays_until_the_player_is_there() {
        let told = song();
        let mut wishes = Wishes::default();
        let to = SeekTo::Absolute { seconds: 150.0 };
        wishes.note(&MusicCommand::Seek { to }, &told, 0, UNIX);
        // An old report does not pull the knob back.
        let shown = wishes.show(&told, Some(&told), true, 400, UNIX + 400);
        assert_eq!(position(&shown, UNIX + 400), Some(150_400));
        let there = NowPlaying {
            position_ms: Some(149_800),
            updated_unix_ms: UNIX + 500,
            ..song()
        };
        let shown = wishes.show(&there, Some(&shown), true, 700, UNIX + 700);
        assert_eq!(shown, there);
        // And not for ever.
        wishes.note(&MusicCommand::Seek { to }, &told, 1_000, UNIX);
        assert_eq!(wishes.wait(1_000), Some(PLACE_MS));
        assert_eq!(wishes.show(&told, None, false, 2_500, UNIX), told);
    }

    #[test]
    fn steps_add_up_and_stay_in_the_song() {
        let step = |seconds| MusicCommand::Seek {
            to: SeekTo::Relative { seconds },
        };
        let told = song();
        let mut wishes = Wishes::default();
        assert!(wishes.note(&step(15.0), &told, 0, UNIX));
        let shown = wishes.show(&told, Some(&told), false, 0, UNIX);
        assert_eq!(position(&shown, UNIX), Some(75_000));
        wishes.note(&step(15.0), &shown, 100, UNIX);
        let shown = wishes.show(&told, Some(&shown), false, 100, UNIX);
        assert_eq!(position(&shown, UNIX), Some(90_000));
        wishes.note(&step(-500.0), &shown, 200, UNIX);
        let shown = wishes.show(&told, Some(&shown), false, 200, UNIX);
        assert_eq!(position(&shown, UNIX), Some(0));
        wishes.note(&step(900.0), &shown, 300, UNIX);
        let shown = wishes.show(&told, Some(&shown), false, 300, UNIX);
        assert_eq!(position(&shown, UNIX), Some(200_000));
    }

    #[test]
    fn only_the_wish_of_the_command_that_failed_ends() {
        let told = NowPlaying {
            speed_pct: Some(100),
            ..song()
        };
        let mut wishes = Wishes::default();
        wishes.note(&MusicCommand::SetSpeed { percent: 150 }, &told, 0, UNIX);
        wishes.note(&MusicCommand::SetShuffle { on: true }, &told, 0, UNIX);
        let shown = wishes.show(&told, Some(&told), false, 0, UNIX);
        assert_eq!((shown.speed_pct, shown.shuffle), (Some(150), Some(true)));
        assert_eq!(position(&shown, UNIX), position(&told, UNIX));
        assert!(!wishes.failed("music.queue"));
        assert!(wishes.failed("music.set_shuffle"));
        let shown = wishes.show(&told, Some(&told), false, 100, UNIX);
        assert_eq!((shown.speed_pct, shown.shuffle), (Some(150), Some(false)));
        assert!(wishes.failed("music.set_speed"));
        let shown = wishes.show(&told, Some(&told), false, 200, UNIX);
        assert_eq!(shown.speed_pct, Some(100));
    }

    #[test]
    fn the_sleep_timer_counts_down_between_what_is_told() {
        let after = |seconds| Some(SleepLeft::After { seconds });
        let half = SleepTimer::After { minutes: 30 };
        let mut sleep = Sleep::default();
        assert_eq!((sleep.left(0), sleep.chosen(0)), (None, Some(None)));
        sleep.choose(Some(half), 1_000);
        assert_eq!(sleep.left(2_000), after(1_799));
        assert_eq!(sleep.chosen(2_000), Some(Some(half)));
        // Nothing was heard of it.
        assert_eq!(sleep.left(1_000 + HOLD_MS), None);
        sleep.choose(Some(half), 10_000);
        sleep.tell(after(1_800), 10_100);
        assert_eq!(sleep.left(70_100), after(1_740));
        assert_eq!(sleep.chosen(70_100), Some(Some(half)));
        sleep.choose(None, 80_000);
        assert_eq!(sleep.left(80_000), None);
        sleep.failed();
        assert!(sleep.left(80_000).is_some());
        assert_eq!(
            sleep.chosen(80_000),
            None,
            "it runs, but which one is not known"
        );
        sleep.tell(Some(SleepLeft::EndOfItem), 90_000);
        assert_eq!(sleep.chosen(90_000), Some(Some(SleepTimer::EndOfItem)));
        sleep.tell(None, 95_000);
        assert_eq!(sleep.left(95_000), None);
    }

    #[test]
    fn a_chosen_device_shows_until_the_list_says_otherwise() {
        let device = |id: &str, active| MusicDevice {
            id: id.into(),
            active,
            here: id == "car",
            ..MusicDevice::default()
        };
        let active = |devices: &Devices, now| {
            let items = devices.shown(now).unwrap_or_default();
            items.into_iter().find(|d| d.active).map(|d| d.id)
        };
        let mut devices = Devices::default();
        assert_eq!(devices.shown(0), None);
        devices.tell(vec![device("car", true), device("kitchen", false)]);
        devices.choose("kitchen", 0);
        assert_eq!(active(&devices, 100).as_deref(), Some("kitchen"));
        assert_eq!(active(&devices, 60_000).as_deref(), Some("car"));
        devices.failed();
        assert_eq!(active(&devices, 100).as_deref(), Some("car"));
        devices.tell(vec![device("car", false), device("kitchen", true)]);
        devices.choose_here(200);
        assert_eq!(active(&devices, 300).as_deref(), Some("car"));
    }
}
