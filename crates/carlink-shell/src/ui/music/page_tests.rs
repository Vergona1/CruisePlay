//! Every control of the music pages: it is there only with its ability, one tap is one
//! command, it shows the tap at once, and what the daemon says after it.

use carlink_core::ipc::MusicCommand;
use carlink_core::music::{
    MusicAbilities, MusicOrigin, MusicSort, PageRequest, PlayOptions, SleepLeft, SleepTimer,
};
use carlink_core::{
    MusicPage, MusicTarget, SeekTo, ServiceError, ShellCommand, ShellEvent, ToastLevel,
};
use egui::{Event, Rect, pos2, vec2};

use super::frame_tests::{Stage, WIDTHS, button};
use super::*;
use crate::sizes;

/// A page of the demo, with nothing sent yet and the clock standing still.
fn page(width: u32, name: &'static str) -> Stage {
    let mut stage = Stage::new(width, |_| {});
    assert!(stage.app.show_music_page(name), "{name}");
    settle(&mut stage);
    let now = stage.app.now_ms();
    stage.app.set_clock(now);
    stage.app.sent.clear();
    stage
}

fn settle(stage: &mut Stage) {
    for _ in 0..4 {
        stage.draw(vec![]);
    }
    stage.app.guard = crate::ui::guard::Guard::default();
}

fn later(stage: &mut Stage, ms: u64) {
    let now = stage.app.now_ms();
    stage.app.set_clock(now + ms);
    settle(stage);
}

fn tap(stage: &mut Stage, what: &str) {
    let at = stage.target(what).center();
    stage.tap(at);
}

/// The music commands since the last look, without questions for pictures.
fn sent(stage: &mut Stage) -> Vec<MusicCommand> {
    let music = |command| match command {
        ShellCommand::Music(MusicCommand::Picture { .. }) => None,
        ShellCommand::Music(command) => Some(command),
        _ => None,
    };
    stage.app.sent.drain(..).filter_map(music).collect()
}

fn asked(commands: &[MusicCommand]) -> Vec<PageRequest> {
    let pages = commands.iter().filter_map(|command| match command {
        MusicCommand::Browse { page, .. } => Some(page.clone()),
        _ => None,
    });
    pages.collect()
}

fn fails(stage: &mut Stage, command: &str) {
    stage.app.show_event(ShellEvent::CommandFailed {
        command: command.into(),
        error: ServiceError::unavailable("no internet"),
    });
}

fn can(stage: &mut Stage, set: impl FnOnce(&mut MusicAbilities)) {
    set(&mut stage.app.state.music.can);
}

fn toast(stage: &Stage) -> Option<String> {
    stage.app.state.toasts.back().map(|t| t.text.clone())
}

fn track(n: usize) -> String {
    format!("spotify:track:demo{n}")
}

#[test]
fn a_row_of_a_menu_is_there_only_when_it_works() {
    type Off = fn(&mut MusicAbilities);
    let rows: [(&str, &str, Off); 13] = [
        ("more", "Lyrics", |can| can.lyrics = false),
        ("more", "Add to playlist", |can| can.add_to_playlist = false),
        ("more", "Song radio", |can| can.radio = false),
        ("more", "Sleep timer", |can| can.sleep = false),
        ("more", "Playing on", |can| can.devices = false),
        ("more-episode", "Speed", |can| can.speed = false),
        ("more-episode", "Add to playlist", |can| {
            can.add_to_playlist = false;
        }),
        ("more-episode", "Sleep timer", |can| can.sleep = false),
        ("more-episode", "Playing on", |can| can.devices = false),
        ("more-song", "Liked", |can| can.save.clear()),
        ("more-song", "Add to playlist", |can| {
            can.add_to_playlist = false;
        }),
        ("more-song", "Song radio", |can| can.radio = false),
        ("more-song", "Remove from this playlist", |can| {
            can.remove_from_playlist = false;
        }),
    ];
    for (name, label, off) in rows {
        let mut stage = page(1334, name);
        assert!(stage.says(label), "{name}: {label}");
        assert!(stage.has(&format!("(\"menu\", {label:?})")));
        can(&mut stage, off);
        assert!(!stage.says(label), "{name}: {label}");
    }
    // Nothing of a song on an episode, and the other way round.
    let mut stage = page(1920, "more-episode");
    assert!(!stage.says("Lyrics") && !stage.says("Song radio"));
    assert!(stage.says("Go to podcast"));
    let mut stage = page(1920, "more");
    assert!(!stage.says("Speed") && !stage.says("Go to podcast"));
    stage.app.state.music.sound = None;
    assert!(!stage.says("Sound"));
}

#[test]
fn a_player_that_can_do_nothing_more_has_no_more() {
    for width in WIDTHS {
        let mut stage = page(width, "player");
        assert!(stage.has("more-page") && stage.has("sleep-pill"));
        stage.app.state.music = Default::default();
        stage.app.state.sleep = Default::default();
        settle(&mut stage);
        assert!(!stage.has("more-page") && !stage.has("sleep-pill"));
        // The list that plays is still one tap away.
        tap(&mut stage, "queue-page");
        assert_eq!(stage.app.music.place().1, MusicPage::LIKED);
    }
}

#[test]
fn a_row_of_the_menu_of_a_song_does_what_it_says() {
    let uri = track(2);
    let own = "spotify:playlist:demo";
    for width in WIDTHS {
        let target = MusicTarget::Uri { uri: uri.clone() };
        for (label, command) in [
            ("Add to queue", MusicCommand::Queue { target }),
            ("Song radio", MusicCommand::Radio { uri: uri.clone() }),
            (
                "Remove from this playlist",
                MusicCommand::RemoveFromPlaylist {
                    playlist: own.into(),
                    uri: uri.clone(),
                    uid: Some("demo2".into()),
                },
            ),
        ] {
            let mut stage = page(width, "more-song");
            tap(&mut stage, label);
            assert_eq!(sent(&mut stage), [command], "{label}");
            assert!(
                !stage.has("\"menu\""),
                "the menu is done: {:?}",
                stage.app.music.spots
            );
        }
        for (label, there) in [
            ("Go to artist", "spotify:artist:demo"),
            ("Go to album", "spotify:album:demo"),
            ("Add to playlist", MusicPage::ADD_TO),
        ] {
            let mut stage = page(width, "more-song");
            tap(&mut stage, label);
            assert_eq!(stage.app.music.place().1, there);
            assert_eq!(asked(&sent(&mut stage))[0].uri, there);
        }
        return_of_a_like(width, &uri);
    }

    fn return_of_a_like(width: u32, uri: &str) {
        let mut stage = page(width, "more-song");
        for on in [false, true] {
            let label = if on { "\"Like\"" } else { "\"Liked\"" };
            tap(&mut stage, label);
            let uri = uri.to_owned();
            assert_eq!(sent(&mut stage), [MusicCommand::SetSaved { uri, on }]);
        }
        // Without the service it falls back, and says why.
        tap(&mut stage, "\"Liked\"");
        assert!(stage.says("Like"));
        fails(&mut stage, "music.set_saved");
        assert!(toast(&stage).is_some());
    }
}

#[test]
fn the_menu_of_the_player_leads_to_its_pages() {
    for (name, label, title) in [
        ("more", "Lyrics", "Lyrics"),
        ("more", "Add to playlist", "Add to playlist"),
        ("more", "Sleep timer", "Sleep timer"),
        ("more", "Playing on", "Playing on"),
        ("more", "Sound", "Sound"),
        ("more-episode", "Speed", "Speed"),
        ("more-episode", "Go to podcast", "Demo podcast"),
    ] {
        let mut stage = page(1334, name);
        tap(&mut stage, &format!("(\"menu\", {label:?})"));
        settle(&mut stage);
        assert!(stage.says(title), "{label}");
        assert!(!stage.has("\"menu\""));
        assert!(stage.app.music.back());
        assert!(stage.has("\"menu\""), "back to the menu");
    }
    let mut stage = page(1920, "more");
    tap(&mut stage, "Song radio");
    let radio = MusicCommand::Radio { uri: track(0) };
    assert_eq!(sent(&mut stage), [radio]);
    assert!(stage.app.player_shown());
    assert!(
        !stage.has("\"menu\""),
        "the player is there only once: {:?}",
        stage.app.music.spots
    );
}

#[test]
fn the_round_buttons_of_the_player_open_the_menu_and_what_comes_next() {
    for width in WIDTHS {
        let mut stage = page(width, "player");
        let more = stage.target("more-page");
        assert!(more.center().distance(pos2(width as f32 - 215.0, 64.0)) < 0.6);
        tap(&mut stage, "more-page");
        assert!(stage.has("\"menu\""));
        stage.app.music.back();
        tap(&mut stage, "queue-page");
        settle(&mut stage);
        assert!(stage.says("Up next") && stage.says("Your queue"));
        assert_eq!(asked(&sent(&mut stage))[0].uri, MusicPage::QUEUE);
    }
}

#[test]
fn an_episode_has_steps_and_its_speed_and_nothing_of_a_song() {
    for width in WIDTHS {
        let mut stage = page(width, "player-episode");
        for sign in ["Heart", "Shuffle", "Repeat"] {
            assert!(!stage.has(sign), "{sign}");
        }
        assert!(stage.says("Dec 12") || stage.says("Dec 12, 2026"));
        for (what, seconds) in [("\"previous\"", -15.0), ("\"next\"", 15.0)] {
            let before = stage.app.state.now_position_ms(crate::app::unix_ms());
            tap(&mut stage, what);
            let to = SeekTo::Relative { seconds };
            assert_eq!(sent(&mut stage), [MusicCommand::Seek { to }]);
            let after = stage.app.state.now_position_ms(crate::app::unix_ms());
            let moved = after.unwrap() as f64 - before.unwrap() as f64;
            assert!((moved - seconds * 1_000.0).abs() < 4_000.0, "{moved}");
        }
        for (icon, command) in [
            ("Rewind", MusicCommand::Previous),
            ("Forward", MusicCommand::Next),
        ] {
            let mut stage = page(width, "player-episode");
            tap(&mut stage, &format!("(\"lower\", {icon}"));
            assert_eq!(sent(&mut stage), [command]);
        }
        assert!(stage.says("1.2×"));
        tap(&mut stage, "(\"lower\", Speed");
        assert!(stage.says("Speed"));
        // Without the ability it is gone.
        stage.app.music.back();
        can(&mut stage, |can| can.speed = false);
        assert!(!stage.says("1.2×"));
    }
}

#[test]
fn the_speed_is_chosen_and_falls_back_when_it_does_not_work() {
    let mut stage = page(1334, "speed");
    let now = |stage: &Stage| stage.app.song().and_then(|t| t.speed_pct);
    assert_eq!(now(&stage), Some(120));
    // What holds already is no command.
    assert!(!stage.has("(\"choice\", 2)"));
    let command = MusicCommand::SetSpeed { percent: 150 };
    stage.app.state.wish(&command, stage.app.now_ms());
    assert_eq!(now(&stage), Some(150), "at once");
    fails(&mut stage, "music.set_speed");
    assert_eq!(now(&stage), Some(120));
    tap(&mut stage, "(\"choice\", 5)");
    assert_eq!(sent(&mut stage), [MusicCommand::SetSpeed { percent: 200 }]);
    assert_eq!(now(&stage), Some(200));
}

#[test]
fn a_sleep_timer_is_set_shown_and_turned_off() {
    for width in WIDTHS {
        let mut stage = page(width, "player");
        assert!(stage.says("30 min"));
        tap(&mut stage, "sleep-pill");
        assert!(stage.says("Sleep timer"));
        let after = |minutes| Some(SleepTimer::After { minutes });
        for (row, timer, pill) in [
            (1, after(15), Some("15 min")),
            (4, after(60), Some("60 min")),
            (5, Some(SleepTimer::EndOfItem), Some("End of song")),
            (0, None, None),
        ] {
            tap(&mut stage, &format!("(\"choice\", {row})"));
            assert_eq!(sent(&mut stage), [MusicCommand::SetSleep { timer }]);
            stage.app.music.back();
            assert_eq!(stage.has("sleep-pill"), pill.is_some(), "{row}");
            if let Some(pill) = pill {
                assert!(stage.says(pill), "{pill}: {:?}", said(&mut stage));
            }
            stage.app.open_choice(Choice::Sleep);
            settle(&mut stage);
        }
    }
    // The daemon has the last word.
    let mut stage = page(1334, "player");
    let status = carlink_core::music::MusicStatus {
        sleep: Some(SleepLeft::After { seconds: 61 }),
        ..stage.app.state.music.clone()
    };
    stage.app.show_event(ShellEvent::MusicStatus(status));
    assert!(stage.says("2 min"), "{:?}", said(&mut stage));
}

fn said(stage: &mut Stage) -> Vec<String> {
    stage.words().into_iter().map(|w| w.text).collect()
}

#[test]
fn music_on_another_device_is_brought_here_with_one_tap() {
    for width in WIDTHS {
        let mut stage = page(width, "player-elsewhere");
        assert!(stage.says("On Kitchen"), "it pauses there");
        assert!(!stage.has("\"lower\""), "they are for the car");
        // Nothing here reaches the speaker.
        for name in ["previous", "\"play\"", "\"next\"", "seek-bar"] {
            assert!(!stage.has(name), "{name}");
        }
        // Nor is it known what comes next there: its list opens.
        tap(&mut stage, "queue-page");
        assert!(stage.says("Liked Songs") && !stage.says("Up next"));
        stage.app.music.back();
        settle(&mut stage);
        sent(&mut stage);
        tap(&mut stage, "play-here");
        assert_eq!(sent(&mut stage), [MusicCommand::TakeOver]);
        settle(&mut stage);
        assert!(!stage.has("play-here") && stage.has("\"lower\""));

        // It does not work: the button is back.
        let mut stage = page(width, "player-elsewhere");
        let track = stage.app.state.now_playing.clone();
        tap(&mut stage, "play-here");
        stage.app.show_event(ShellEvent::NowPlaying { now: track });
        fails(&mut stage, "music.take_over");
        settle(&mut stage);
        assert!(stage.has("play-here") && toast(&stage).is_some());
    }
}

#[test]
fn buttons_for_another_device_are_there_when_they_work() {
    for width in WIDTHS {
        let mut stage = page(width, "player-elsewhere");
        // The second sign-in reaches the speaker.
        let mut near = stage.app.state.now_playing.clone().expect("a song");
        near.out_of_reach = false;
        let now = Some(near);
        stage.app.show_event(ShellEvent::NowPlaying { now });
        settle(&mut stage);
        assert!(stage.has("seek-bar") && stage.has("play-here"));
        tap(&mut stage, "\"next\"");
        assert_eq!(sent(&mut stage), [MusicCommand::Next]);

        // The same for the small player in the bar of a page.
        for (reached, name) in [(false, "player-elsewhere"), (true, "player")] {
            let mut stage = page(width, name);
            stage.app.open_music_page(MusicPage::HOME);
            settle(&mut stage);
            assert_eq!(stage.has("\"mini-play\""), reached);
            tap(&mut stage, "mini-player");
            assert_eq!(stage.has("play-here"), !reached);
        }
    }
}

#[test]
fn the_devices_are_asked_for_and_the_music_goes_to_one() {
    for width in WIDTHS {
        let mut stage = page(width, "more");
        tap(&mut stage, "Playing on");
        assert_eq!(sent(&mut stage), [MusicCommand::Devices]);
        assert!(stage.says("This car") && !stage.says("Playing here"));
        stage.app.send(ShellCommand::Music(MusicCommand::Resume));
        assert!(stage.says("Playing here"));
        sent(&mut stage);
        assert!(!stage.has("(\"device\", 0)"), "it plays here already");
        tap(&mut stage, "(\"device\", 2)");
        let device = "demo2".to_owned();
        let commands = sent(&mut stage);
        assert_eq!(commands[0], MusicCommand::PlayOn { device });
        assert!(stage.says("Playing there") && !stage.says("Playing here"));
        tap(&mut stage, "(\"device\", 0)");
        assert_eq!(sent(&mut stage)[0], MusicCommand::TakeOver);
        assert!(stage.says("Playing here"));
    }
    // No answer: a sentence, then a button.
    let mut stage = page(1334, "devices");
    stage.app.state.music_devices.clear();
    let now = stage.app.now_ms();
    stage.app.music.devices_asked = Some((None, now));
    later(&mut stage, 3_000);
    assert!(stage.says("Looking for your devices."));
    later(&mut stage, 20_000);
    tap(&mut stage, "Try again");
    assert_eq!(sent(&mut stage), [MusicCommand::Devices]);
    settle(&mut stage);
    // None at all.
    stage.app.state.music_devices.tell(Vec::new());
    assert!(stage.says("No device was found."));
    // One that could not take the music.
    let mut stage = page(1334, "devices");
    stage.app.send(ShellCommand::Music(MusicCommand::Resume));
    let now = stage.app.now_ms();
    stage.app.state.music_devices.choose("demo2", now);
    assert!(stage.says("Playing there"));
    fails(&mut stage, "music.play_on");
    assert!(stage.says("Playing here"));
}

#[test]
fn the_sound_is_a_setting_that_shows_at_once() {
    for width in WIDTHS {
        let mut stage = page(width, "sound");
        assert!(stage.says("The quality counts from the next song on"));
        let set = |stage: &mut Stage, what: &str| {
            stage.app.sent.clear();
            tap(stage, what);
            let mut sent = stage.app.sent.drain(..);
            let found = sent.find_map(|command| match command {
                ShellCommand::SetSetting { key, value } => Some((key, value)),
                _ => None,
            });
            found.expect("a setting")
        };
        let (key, value) = set(&mut stage, "(\"quality\", 320)");
        assert_eq!(
            (key.as_str(), value),
            ("apps.spotify.bitrate_kbps", 320.into())
        );
        assert!(!stage.says("The quality counts from the next song on"));
        let (key, value) = set(&mut stage, "Same loudness");
        assert_eq!(
            (key.as_str(), value),
            ("apps.spotify.same_loudness", true.into())
        );
        let (key, value) = set(&mut stage, "Similar songs");
        assert_eq!(
            (key.as_str(), value),
            ("apps.spotify.similar_songs", false.into())
        );
        let now = stage.app.now_ms();
        let shown = stage.app.shown_sound(now).expect("a sound");
        assert_eq!(shown.quality_kbps, 320);
        assert!(shown.same_loudness && shown.similar_songs == Some(false));
    }
}

#[test]
fn similar_songs_are_what_the_account_says_until_somebody_chooses() {
    let mut stage = page(1334, "sound");
    let tell = |stage: &mut Stage, says: Option<bool>| {
        let settings = stage.app.state.settings.as_mut().expect("the settings");
        if let Some(sound) = &mut settings.spotify_sound {
            sound.similar_songs = None;
        }
        let mut status = stage.app.state.music.clone();
        status.sound.as_mut().expect("a sound").similar_songs = says;
        stage.app.show_event(ShellEvent::MusicStatus(status));
        settle(stage);
    };
    tell(&mut stage, None);
    assert!(!stage.says("Similar songs when a list ends"));
    assert!(stage.says("Same loudness for all songs"));
    // The first tap changes what is so.
    for says in [false, true] {
        tell(&mut stage, Some(says));
        stage.app.sent.clear();
        tap(&mut stage, "Similar songs");
        let wanted = ShellCommand::SetSetting {
            key: "apps.spotify.similar_songs".into(),
            value: (!says).into(),
        };
        assert!(stage.app.sent.contains(&wanted), "{says}");
        stage.app.state.sound.failed();
    }
}

#[test]
fn the_songs_of_the_queue_are_removed_moved_and_cleared() {
    for width in WIDTHS {
        let mut stage = page(width, "queue");
        assert!(stage.says("Your queue") && stage.says("Next from Liked Songs"));
        // Moved with its grip: the first one below the second.
        let grip = stage.target("(\"grip\", (0, 0))").center();
        stage.draw(vec![Event::PointerMoved(grip), button(grip, true)]);
        for step in 1..=6 {
            let at = grip + vec2(0.0, 20.0 * step as f32);
            stage.draw(vec![Event::PointerMoved(at)]);
        }
        assert_eq!(sent(&mut stage), [], "not before it is let go");
        let at = grip + vec2(0.0, 120.0);
        stage.draw(vec![button(at, false), Event::PointerGone]);
        let (uid, before) = ("queued1".to_owned(), None);
        let moved = MusicCommand::MoveQueued { uid, before };
        assert_eq!(sent(&mut stage)[0], moved);
        settle(&mut stage);
        let first = |stage: &mut Stage| {
            let queue = stage.app.state.pages.any(MusicPage::QUEUE).cloned();
            queue.expect("a queue").sections[0].items[0].clone()
        };
        assert_eq!(first(&mut stage).uid.as_deref(), Some("queued2"));

        // A song of the queue plays when it is tapped.
        let uri = first(&mut stage).uri;
        sent(&mut stage);
        tap(&mut stage, "(\"song\", (0, 0))");
        let uid = Some("queued2".to_owned());
        assert_eq!(sent(&mut stage)[0], MusicCommand::SkipTo { uri, uid });

        let mut stage = page(width, "queue");
        tap(&mut stage, "(\"remove\", (0, 0))");
        let uid = "queued1".to_owned();
        assert_eq!(sent(&mut stage)[0], MusicCommand::RemoveQueued { uid });
        settle(&mut stage);
        // One alone has no place to go to.
        assert!(!stage.has("\"grip\"") && stage.has("(\"remove\", (0, 0))"));
        sent(&mut stage);
        tap(&mut stage, "heading-clear");
        assert_eq!(sent(&mut stage)[0], MusicCommand::ClearQueue);
        settle(&mut stage);
        assert!(!stage.says("Your queue") && !stage.has("heading-clear"));
        assert!(stage.says("Next from Liked Songs"));
    }
}

/// Takes a song of the queue by its grip and moves it by `y`.
fn hold_song(stage: &mut Stage, row: usize, y: f32) -> Pos2 {
    let grip = stage.target(&format!("(\"grip\", (0, {row}))")).center();
    stage.draw(vec![Event::PointerMoved(grip), button(grip, true)]);
    let at = grip + vec2(0.0, y);
    stage.draw(vec![Event::PointerMoved(at)]);
    assert!(stage.app.music.drag.is_some());
    at
}

/// Nothing is held any more, and the list moves under a finger.
fn list_is_free(stage: &mut Stage) {
    settle(stage);
    assert_eq!(stage.app.music.drag, None);
    stage.app.music.scroll().expect("a list").y = 0.0;
    // Above the notes that songs were added.
    let from = pos2(1_000.0, 600.0);
    stage.draw(vec![Event::PointerMoved(from), button(from, true)]);
    for step in 1..=5 {
        let at = from - vec2(0.0, 50.0 * step as f32);
        stage.draw(vec![Event::PointerMoved(at)]);
    }
    assert!(
        stage.app.music.rolled() > 100.0,
        "{}",
        stage.app.music.rolled()
    );
    let at = from - vec2(0.0, 250.0);
    stage.draw(vec![button(at, false), Event::PointerGone]);
}

fn moves(stage: &mut Stage) -> Vec<MusicCommand> {
    let mut commands = sent(stage);
    commands.retain(|command| matches!(command, MusicCommand::MoveQueued { .. }));
    commands
}

#[test]
fn a_song_held_at_the_lower_end_stays_in_sight_and_lands_last() {
    for width in WIDTHS {
        for more in [0, 8] {
            let mut stage = page(width, "queue");
            for n in 0..more {
                let target = uri_target(&track(20 + n));
                let command = MusicCommand::Queue { target };
                stage.app.send(ShellCommand::Music(command));
            }
            settle(&mut stage);
            sent(&mut stage);
            let grip = stage.target("(\"grip\", (0, 0))").center();
            let at = hold_song(&mut stage, 0, 860.0 - grip.y);
            for _ in 0..90 {
                stage.draw(vec![]);
            }
            let rolled = stage.app.music.rolled();
            assert_eq!(rolled > 100.0, more > 0, "{rolled}");
            assert!(stage.has(&format!("(\"grip\", (0, {}))", more + 1)));
            stage.draw(vec![button(at, false), Event::PointerGone]);
            let (uid, before) = ("queued1".to_owned(), None);
            let last = MusicCommand::MoveQueued { uid, before };
            assert_eq!(moves(&mut stage), [last]);
            list_is_free(&mut stage);
        }
    }
}

#[test]
fn a_held_song_that_goes_away_holds_nothing_and_no_other_song_takes_its_place() {
    let queue = PageRequest::of(MusicPage::QUEUE);
    for width in WIDTHS {
        // It begins to play, or was taken out: the next one is below the finger now.
        for row in [0, 1] {
            let mut stage = page(width, "queue");
            let target = uri_target(&track(20));
            let command = MusicCommand::Queue { target };
            stage.app.send(ShellCommand::Music(command));
            settle(&mut stage);
            sent(&mut stage);
            let at = hold_song(&mut stage, row, 30.0);
            answer(&mut stage, &queue, |page| {
                page.sections[0].items.remove(row);
            });
            for _ in 0..3 {
                stage.draw(vec![]);
            }
            stage.draw(vec![button(at, false), Event::PointerGone]);
            assert_eq!(moves(&mut stage), []);
            list_is_free(&mut stage);
        }
        // The song before it began to play: the finger still has the same song.
        let mut stage = page(width, "queue");
        let target = uri_target(&track(20));
        let command = MusicCommand::Queue { target };
        stage.app.send(ShellCommand::Music(command));
        settle(&mut stage);
        sent(&mut stage);
        let at = hold_song(&mut stage, 1, 0.0);
        answer(&mut stage, &queue, |page| {
            page.sections[0].items.remove(0);
        });
        for _ in 0..3 {
            stage.draw(vec![]);
        }
        stage.draw(vec![button(at, false), Event::PointerGone]);
        let (uid, before) = ("queued2".to_owned(), None);
        let after_the_other = MusicCommand::MoveQueued { uid, before };
        assert_eq!(moves(&mut stage), [after_the_other]);
        list_is_free(&mut stage);
    }
}

#[test]
fn a_song_let_go_on_another_page_is_not_moved() {
    let mut stage = page(1334, "queue");
    let at = hold_song(&mut stage, 0, 120.0);
    stage.app.music.push(Spot::Player);
    settle(&mut stage);
    stage.draw(vec![button(at, false), Event::PointerGone]);
    assert_eq!(stage.app.music.drag, None);
    assert!(stage.app.music.back());
    settle(&mut stage);
    assert_eq!(moves(&mut stage), []);
    list_is_free(&mut stage);
}

#[test]
fn a_cleared_queue_comes_back_with_one_tap() {
    let songs = |stage: &Stage| -> Vec<String> {
        let queue = stage
            .app
            .state
            .pages
            .any(MusicPage::QUEUE)
            .expect("a queue");
        let own = |s: &&MusicSection| s.origin == Some(MusicOrigin::Queue);
        let own = queue.sections.iter().find(own).map(|s| s.items.iter());
        own.into_iter().flatten().map(|i| i.uri.clone()).collect()
    };
    for width in WIDTHS {
        let mut stage = page(width, "queue");
        // A finger that lands low on the small player does not reach "Clear".
        let low = stage.target("mini-play").bottom();
        assert!(stage.target("heading-clear").top() - low >= sizes::TOUCH_GAP);

        let before = songs(&stage);
        assert_eq!(before.len(), 2);
        tap(&mut stage, "heading-clear");
        settle(&mut stage);
        assert!(songs(&stage).is_empty() && stage.says("Queue cleared"));
        sent(&mut stage);
        later(&mut stage, 7_000);
        tap(&mut stage, "\"Undo\"");
        let uris = before.clone();
        assert_eq!(sent(&mut stage)[0], MusicCommand::QueueAgain { uris });
        settle(&mut stage);
        assert_eq!(songs(&stage), before);
        assert!(stage.says("Your queue") && !stage.says("Queue cleared"));

        // It goes by itself, and at once when nothing was cleared.
        for failed in [false, true] {
            tap(&mut stage, "heading-clear");
            assert!(stage.has("\"Undo\""));
            if failed {
                fails(&mut stage, "music.clear_queue");
            } else {
                later(&mut stage, 8_001);
            }
            assert!(!stage.has("\"Undo\"") && !stage.says("Queue cleared"));
            stage
                .app
                .send(ShellCommand::Music(MusicCommand::QueueAgain {
                    uris: before.clone(),
                }));
            settle(&mut stage);
        }
    }
}

#[test]
fn a_queue_that_cannot_be_changed_has_no_signs_for_it() {
    let mut stage = page(1920, "queue");
    can(&mut stage, |can| can.edit_queue = false);
    for sign in ["\"grip\"", "\"remove\"", "heading-clear"] {
        assert!(!stage.has(sign), "{sign}");
    }
    assert!(stage.has("(\"more\", (0, 0))"));
    tap(&mut stage, "(\"more\", (1, 0))");
    assert!(stage.says("Long Drive Home") && stage.has("\"menu\""));
}

#[test]
fn up_next_asks_again_when_it_changes_and_says_when_there_is_nothing() {
    let mut stage = page(1334, "queue");
    let mut status = stage.app.state.music.clone();
    status.next_rev += 1;
    stage
        .app
        .show_event(ShellEvent::MusicStatus(status.clone()));
    settle(&mut stage);
    let pages = asked(&sent(&mut stage));
    assert_eq!(pages.len(), 1, "once");
    assert_eq!(pages[0].uri, MusicPage::QUEUE);
    // The library is another one.
    status.library_rev += 1;
    stage.app.show_event(ShellEvent::MusicStatus(status));
    settle(&mut stage);
    assert_eq!(sent(&mut stage), []);
    tap(&mut stage, "Open list");
    assert_eq!(stage.app.music.place().1, MusicPage::LIKED);

    let mut stage = page(1334, "queue");
    answer(&mut stage, &PageRequest::of(MusicPage::QUEUE), |page| {
        page.sections.clear();
    });
    assert!(stage.says("Nothing is queued. Add songs with the plus."));
}

#[test]
fn a_page_that_changed_below_another_one_is_asked_for_when_one_comes_back() {
    let back = |stage: &mut Stage| {
        assert!(stage.app.music.back());
        settle(stage);
        asked(&sent(stage))
    };
    for width in WIDTHS {
        // The song that was tapped plays now and does not come next any more.
        let mut stage = page(width, "queue");
        tap(&mut stage, "(\"song\", (0, 0))");
        settle(&mut stage);
        assert_eq!(asked(&sent(&mut stage)), [], "nobody sees the list");
        let pages = back(&mut stage);
        assert_eq!(pages.len(), 1, "once: {pages:?}");
        assert_eq!(pages[0].uri, MusicPage::QUEUE);
        let queue = stage.app.state.pages.any(MusicPage::QUEUE).cloned();
        let first = queue.expect("a queue").sections[0].items[0].uid.clone();
        assert_eq!(first.as_deref(), Some("queued2"));

        // The library changed from a menu; with nothing new nobody asks.
        for (name, uri) in [
            ("liked", MusicPage::LIKED),
            ("library", MusicPage::LIBRARY),
            ("playlist", "spotify:playlist:demo"),
        ] {
            let mut stage = page(width, name);
            for changes in [false, true] {
                stage.app.music.push(Spot::Menu(Subject::Playing));
                let mut status = stage.app.state.music.clone();
                status.library_rev += u64::from(changes);
                stage.app.show_event(ShellEvent::MusicStatus(status));
                settle(&mut stage);
                let pages = back(&mut stage);
                let uris: Vec<_> = pages.iter().map(|page| page.uri.as_str()).collect();
                assert_eq!(uris, if changes { vec![uri] } else { vec![] }, "{name}");
            }
        }
    }
}

#[test]
fn a_list_that_changed_during_a_search_in_it_is_asked_for_after_it() {
    let mut stage = page(1334, "liked");
    for changes in [false, true] {
        let Some(Spot::Page(place)) = stage.app.music.spots.last_mut() else {
            panic!("no page");
        };
        (place.text, place.find) = ("ro".into(), "ro".into());
        let mut status = stage.app.state.music.clone();
        status.library_rev += u64::from(changes);
        stage.app.ask_page_again(false);
        stage.app.show_event(ShellEvent::MusicStatus(status));
        settle(&mut stage);
        let pages = asked(&sent(&mut stage));
        assert!(pages.iter().all(|page| page.find == "ro"), "{pages:?}");
        assert_eq!(pages.len(), 1 + usize::from(changes));
        assert!(stage.app.music.back());
        settle(&mut stage);
        let pages = asked(&sent(&mut stage));
        assert_eq!(pages.len(), usize::from(changes), "{pages:?}");
        assert!(pages.iter().all(|page| page.find.is_empty()));
    }
}

/// Answers a question of the shell with a changed page of the demo.
fn answer(stage: &mut Stage, request: &PageRequest, change: impl FnOnce(&mut MusicPage)) {
    let key = PageKey {
        uri: request.uri.clone(),
        sort: request.sort,
        find: request.find.clone(),
    };
    let known = stage.app.state.pages.get(&key).cloned();
    let mut page = match known {
        Some(Ok(page)) => (*page).clone(),
        _ => MusicPage {
            uri: request.uri.clone(),
            ..MusicPage::default()
        },
    };
    change(&mut page);
    let (id, now) = (9_999, stage.app.now_ms());
    stage.app.state.pages.expect(id, request, now);
    stage.app.show_event(ShellEvent::MusicPage {
        request_id: id,
        result: Ok(Box::new(page)),
    });
}

#[test]
fn a_page_is_saved_and_taken_back_and_says_so() {
    for width in WIDTHS {
        for (name, uri) in [
            ("album", "spotify:album:demo"),
            ("list", "spotify:playlist:found"),
            ("podcast", "spotify:show:demo"),
            ("artist", "spotify:artist:demo"),
        ] {
            let mut stage = page(width, name);
            let was = stage.app.state.pages.any(uri).and_then(|p| p.saved);
            let on = was != Some(true);
            tap(&mut stage, "page-save");
            let uri = uri.to_owned();
            assert_eq!(sent(&mut stage), [MusicCommand::SetSaved { uri, on }]);
            settle(&mut stage);
            let words = match on {
                true => "Saved to your library",
                false => "Removed from your library",
            };
            assert_eq!(toast(&stage).as_deref(), Some(words), "{name}");
        }
        // The own ones cannot be saved, and what Spotify refuses goes away.
        for name in ["liked", "playlist"] {
            assert!(!page(width, name).has("page-save"), "{name}");
        }
        let mut stage = page(width, "album");
        can(&mut stage, |can| {
            can.save.retain(|k| *k != MusicKind::Album);
        });
        assert!(!stage.has("page-save"));
    }
    // Nothing heard: the truth is back.
    let mut stage = page(1334, "album");
    let uri = "spotify:album:demo";
    let command = MusicCommand::SetSaved {
        uri: uri.into(),
        on: false,
    };
    let now = stage.app.now_ms();
    stage.app.state.wish(&command, now);
    assert_eq!(stage.app.state.pages.saved(uri, Some(true)), Some(false));
    later(&mut stage, 5_000);
    assert_eq!(stage.app.state.pages.saved(uri, Some(true)), Some(true));
}

#[test]
fn a_list_is_mixed_with_one_command_and_plays_in_the_order_on_the_screen() {
    let list = "spotify:playlist:found";
    let play = |target, options| MusicCommand::Play { target, options };
    let whole = || uri_target(list);
    let mut stage = page(1920, "list");
    tap(&mut stage, "(\"page\", Shuffle)");
    let mixed = PlayOptions {
        shuffle: Some(true),
        ..PlayOptions::default()
    };
    assert_eq!(sent(&mut stage), [play(whole(), mixed)]);

    let sorted = PlayOptions {
        sort: MusicSort::Title,
        ..PlayOptions::default()
    };
    let mut stage = page(1920, "list");
    tap(&mut stage, "\"Play\"");
    assert_eq!(sent(&mut stage), [play(whole(), sorted)]);
    let mut stage = page(1920, "list");
    tap(&mut stage, "(\"song\", (0, 1))");
    let target = MusicTarget::InContext {
        context: list.into(),
        uri: track(5),
    };
    assert_eq!(sent(&mut stage), [play(target, sorted)]);
    // A podcast is not mixed and has no radio.
    let mut stage = page(1920, "podcast");
    assert!(!stage.has("(\"page\","));
    let mut stage = page(1920, "album");
    for sign in ["Shuffle", "Radio", "More"] {
        assert!(stage.has(&format!("(\"page\", {sign})")), "{sign}");
    }
    can(&mut stage, |can| can.radio = false);
    assert!(!stage.has("(\"page\", Radio)"));
    tap(&mut stage, "(\"page\", More)");
    tap(&mut stage, "Go to artist");
    assert_eq!(stage.app.music.place().1, "spotify:artist:demo");
}

#[test]
fn a_song_is_queued_and_has_a_menu() {
    for width in WIDTHS {
        let mut stage = page(width, "playlist");
        let plus = stage.target("(\"queue\", (0, 0))");
        let dots = stage.target("(\"more\", (0, 0))");
        assert!((plus.width(), dots.width()) == (104.0, 104.0));
        tap(&mut stage, "(\"queue\", (0, 0))");
        let target = uri_target(&track(0));
        assert_eq!(sent(&mut stage), [MusicCommand::Queue { target }]);
        tap(&mut stage, "(\"more\", (0, 1))");
        assert!(stage.says("Remove from this playlist"));
        stage.app.music.back();
        // Nothing but the queue left: the plus says it.
        let page = stage.app.state.pages.any("spotify:playlist:demo");
        let mut item = page.expect("a page").sections[0].items[0].clone();
        (item.artist_uri, item.album_uri) = (None, None);
        stage.app.state.music.can = MusicAbilities::default();
        assert!(!stage.app.has_menu(&item, None));
    }
}

#[test]
fn a_song_that_is_not_offered_says_so_and_a_second_tap_tries_it() {
    let mut stage = page(1334, "album");
    let gone = "(\"song\", (0, 4))";
    assert!(!stage.has("(\"queue\", (0, 4))") && stage.has("(\"queue\", (0, 3))"));
    tap(&mut stage, gone);
    assert_eq!(sent(&mut stage), []);
    let words = "Spotify does not offer this song any more";
    assert_eq!(toast(&stage).as_deref(), Some(words));
    tap(&mut stage, gone);
    assert!(matches!(sent(&mut stage)[0], MusicCommand::Play { .. }));
}

#[test]
fn a_long_list_comes_in_parts_and_a_missing_one_can_be_asked_for() {
    let list = "spotify:collection";
    for width in WIDTHS {
        let mut stage = page(width, "liked");
        let end = |stage: &mut Stage| {
            stage.app.music.scroll().expect("a list").y = 190.0 * ROW;
            settle(stage);
        };
        end(&mut stage);
        let pages = asked(&sent(&mut stage));
        assert_eq!(pages.len(), 1, "{pages:?}");
        assert_eq!((pages[0].uri.as_str(), pages[0].from), (list, 200));
        stage.app.music.scroll().expect("a list").y = 1e6;
        settle(&mut stage);
        assert!(stage.says("Track 214"), "{:?}", said(&mut stage));

        // The second part fails.
        let mut stage = page(width, "liked");
        let now = stage.app.now_ms();
        let part = PageRequest {
            from: 200,
            ..PageRequest::of(list)
        };
        stage.app.state.pages.expect(9_999, &part, now);
        stage.app.show_event(ShellEvent::MusicPage {
            request_id: 9_999,
            result: Err(ServiceError::unavailable("no internet")),
        });
        stage.app.music.scroll().expect("a list").y = 1e6;
        settle(&mut stage);
        assert!(stage.says("The rest did not load"));
        assert_eq!(asked(&sent(&mut stage)), [], "not again and again");
        tap(&mut stage, "(\"foot\", \"Try again\")");
        settle(&mut stage);
        assert_eq!(asked(&sent(&mut stage))[0].from, 200);
        assert!(!stage.says("The rest did not load"));
    }
}

#[test]
fn a_page_with_gaps_says_so_and_is_asked_for_once_more() {
    let mut stage = page(1334, "album");
    let request = PageRequest::of("spotify:album:demo");
    // One that is whole stays when the new one has gaps.
    answer(&mut stage, &request, |page| page.incomplete = true);
    assert!(!stage.says("Not everything loaded"));
    let whole = stage.app.state.pages.any("spotify:album:demo").cloned();
    stage.app.state.pages.forget("spotify:album:demo");
    answer(&mut stage, &request, |page| {
        *page = whole.map(|page| (*page).clone()).expect("a page");
        page.incomplete = true;
    });
    sent(&mut stage);
    stage.app.music.scroll().expect("a list").y = 1e6;
    settle(&mut stage);
    assert!(stage.says("Not everything loaded"));
    assert_eq!(sent(&mut stage), []);
    later(&mut stage, 6_000);
    let pages = asked(&sent(&mut stage));
    assert!(pages.len() == 1 && pages[0].fresh, "{pages:?}");
}

#[test]
fn an_old_page_is_shown_at_its_place_while_the_new_one_comes() {
    let mut stage = page(1334, "playlist");
    let request = PageRequest::of("spotify:playlist:demo");
    stage.app.music.scroll().expect("a list").y = 300.0;
    settle(&mut stage);
    sent(&mut stage);
    answer(&mut stage, &request, |page| page.stale = true);
    settle(&mut stage);
    let pages = asked(&sent(&mut stage));
    assert!(pages.len() == 1 && pages[0].fresh, "{pages:?}");
    assert_eq!(stage.app.music.scroll().expect("a list").y, 300.0);
}

#[test]
fn a_list_is_searched_while_one_types_and_back_shows_all_of_it() {
    for width in WIDTHS {
        let mut stage = page(width, "list");
        tap(&mut stage, "find-field");
        assert!(stage.app.music.typing() && !stage.app.music.searches());
        for key in ["p", "o", "r"] {
            let keys = stage.words();
            let key = keys.iter().rfind(|w| w.text == key).expect("a key");
            stage.tap(key.place.center());
        }
        assert_eq!(sent(&mut stage), [], "not with every letter");
        later(&mut stage, 400);
        let pages = asked(&sent(&mut stage));
        assert_eq!(pages.len(), 1, "{pages:?}");
        assert_eq!((pages[0].find.as_str(), pages[0].from), ("por", 0));
        assert!(stage.says("Porch Light") && !stage.says("Gravel"));
        let keys = stage.words();
        let done = keys.iter().rfind(|w| w.text == "Done").expect("a key");
        stage.tap(done.place.center());
        assert!(!stage.app.music.typing());
        assert!(stage.says("por") && stage.says("Porch Light"));
        // One step back is the whole list, not another page.
        assert!(stage.app.music.back());
        settle(&mut stage);
        assert!(stage.says("Gravel") && stage.says("Find in this list"));
        assert_eq!(stage.app.music.place().1, "spotify:playlist:found");
    }
}

#[test]
fn a_list_has_an_order_that_is_kept_on_the_page() {
    for width in WIDTHS {
        let mut stage = page(width, "liked");
        tap(&mut stage, "page-sort");
        for word in ["Own order", "Title", "Artist", "Added last"] {
            assert!(stage.says(word), "{word}");
        }
        tap(&mut stage, "(\"choice\", 1)");
        let pages = asked(&sent(&mut stage));
        assert_eq!((pages[0].sort, pages[0].from), (MusicSort::Title, 0));
        settle(&mut stage);
        assert!(stage.says("Gravel"));
        // A short list needs none of it.
        assert!(!page(width, "album").has("page-sort"));
    }
}

#[test]
fn the_library_shows_one_kind_or_all_of_them() {
    for width in WIDTHS {
        let mut stage = page(width, "library");
        assert!(stage.has("\"card\""));
        tap(&mut stage, "(\"kind\", \"Podcasts\")");
        assert_eq!(sent(&mut stage), [], "it is there already");
        assert!(!stage.has("\"card\"") && stage.has("\"tile\""));
        assert!(stage.says("Demo Studio"));
        tap(&mut stage, "(\"kind\", \"Podcasts\")");
        assert!(stage.has("\"card\""));
        // A heading does the same as its chip.
        tap(&mut stage, "(\"heading\", \"Playlists\")");
        assert!(stage.says("214 songs") && !stage.has("\"heading\""));
        assert_eq!(stage.app.music.place().1, MusicPage::LIBRARY);
        // Only the kinds that are there.
        let request = PageRequest {
            sort: MusicSort::Added,
            ..PageRequest::of(MusicPage::LIBRARY)
        };
        answer(&mut stage, &request, |page| page.sections.truncate(2));
        assert!(stage.has("(\"kind\", \"Artists\")"));
        assert!(!stage.has("(\"kind\", \"Podcasts\")"));
    }
}

#[test]
fn what_was_played_last_is_a_page_of_its_own() {
    for width in WIDTHS {
        let mut stage = page(width, "home");
        tap(&mut stage, "(\"tab\", \"Recents\")");
        assert_eq!(asked(&sent(&mut stage))[0].uri, MusicPage::RECENTS);
        for word in ["Album", "Playlist", "Artist", "Podcast"] {
            assert!(stage.says(word), "{word}");
        }
        // The tab of the page one is on asks for what is new.
        tap(&mut stage, "(\"tab\", \"Recents\")");
        let pages = asked(&sent(&mut stage));
        assert!(pages.len() == 1 && pages[0].fresh);
    }
}

#[test]
fn a_last_search_is_searched_again_or_forgotten() {
    for width in WIDTHS {
        let mut stage = page(width, "search");
        assert!(stage.says("slow rivers") && stage.says("demo artist"));
        tap(&mut stage, "(\"search-forget\", 0)");
        let query = Some("slow rivers".to_owned());
        assert_eq!(sent(&mut stage), [MusicCommand::ForgetSearch { query }]);
        settle(&mut stage);
        assert!(!stage.says("slow rivers"));
        tap(&mut stage, "(\"search-again\", 0)");
        let commands = sent(&mut stage);
        let [MusicCommand::Search { query, .. }] = &commands[..] else {
            panic!("{commands:?}");
        };
        assert_eq!(query, "porch light");
        assert!(!stage.app.music.typing());
    }
    // A search that fails can be repeated.
    let mut stage = page(1334, "results");
    stage.app.state.music_results.clear();
    stage.app.state.expected.music = Some(9_999);
    fails(&mut stage, "music.search");
    tap(&mut stage, "Try again");
    assert!(matches!(sent(&mut stage)[0], MusicCommand::Search { .. }));
}

#[test]
fn a_song_goes_into_a_playlist_with_one_tap() {
    for width in WIDTHS {
        for (tile, playlist) in [(0, NEW_PLAYLIST), (1, "spotify:playlist:demo")] {
            let mut stage = page(width, "more");
            tap(&mut stage, "Add to playlist");
            sent(&mut stage);
            tap(&mut stage, &format!("(\"tile\", (0, {tile}))"));
            let (playlist, uri) = (playlist.to_owned(), track(0));
            let added = MusicCommand::AddToPlaylist { playlist, uri };
            assert_eq!(sent(&mut stage)[0], added);
            assert!(stage.has("\"menu\""), "back where it came from");
            assert!(toast(&stage).expect("a word").starts_with("Added to "));
        }
    }
}

#[test]
fn the_words_go_with_the_song_and_a_tap_goes_to_a_line() {
    for width in WIDTHS {
        let mut stage = page(width, "lyrics");
        let words = stage.words();
        let now = words
            .iter()
            .find(|w| w.colour == Color32::WHITE && w.text.starts_with("Line"));
        let now = now.expect("the line of now");
        assert!(
            (now.place.center().y - 426.0).abs() < 12.0,
            "{:?}",
            now.place
        );
        assert!(stage.says("Lyrics from the demo"));
        // White apart, no line is fainter than the second line has to be on every cover.
        let faint = |w: &&super::frame_tests::Words| {
            w.colour != Color32::WHITE && w.colour != PLAYER.text_dim
        };
        let faint: Vec<&str> = words
            .iter()
            .filter(faint)
            .map(|w| w.text.as_str())
            .collect();
        assert!(words.iter().any(|w| w.colour == PLAYER.text_dim));
        assert!(faint.is_empty(), "{faint:?}");
        // The next one with words.
        tap(&mut stage, "(\"line\", 4)");
        let to = SeekTo::Absolute { seconds: 44.0 };
        assert_eq!(sent(&mut stage), [MusicCommand::Seek { to }]);
        assert!(stage.app.player_shown(), "on the ground of the player");

        // The next song has other words, and those of this one are dropped.
        stage.app.send(ShellCommand::Music(MusicCommand::Next));
        settle(&mut stage);
        let asks =
            |c: &MusicCommand| matches!(c, MusicCommand::Lyrics { uri, .. } if *uri == track(5));
        assert_eq!(sent(&mut stage).iter().filter(|c| asks(c)).count(), 1);
        // Nothing is kept when the page is closed.
        stage.app.music.back();
        settle(&mut stage);
        let (lyrics, spots) = (&stage.app.state.lyrics, &stage.app.music.spots);
        assert!(lyrics.is_none(), "{spots:?}");
    }
}

#[test]
fn a_song_without_words_says_so_and_a_failure_can_be_repeated() {
    let mut stage = page(1334, "lyrics");
    let none = "There are no words for this song";
    let empty = Lyrics {
        uri: track(0),
        lines: Vec::new(),
        timed: false,
        provider: None,
    };
    stage.app.state.lyrics = Some(Ok(Arc::new(empty.clone())));
    assert!(stage.says(none));
    stage.app.state.lyrics = Some(Err(ServiceError::NotFound("no words".into())));
    assert!(stage.says(none) && !stage.has("Try again"));
    stage.app.state.lyrics = Some(Err(ServiceError::unavailable("no internet")));
    tap(&mut stage, "Try again");
    assert!(matches!(sent(&mut stage)[0], MusicCommand::Lyrics { .. }));
    // Without times they are a list, and a line leads nowhere.
    let line = |n| carlink_core::music::LyricLine {
        at_ms: None,
        text: format!("Made-up line {n}"),
    };
    stage.app.state.lyrics = Some(Ok(Arc::new(Lyrics {
        lines: (0..40).map(line).collect(),
        ..empty
    })));
    assert!(stage.says("Made-up line 0") && !stage.has("(\"line\""));
    assert!(stage.has("list-down"));
}

#[test]
fn a_song_from_similar_songs_keeps_the_order_for_the_next_list() {
    let mut stage = page(1334, "player");
    let mut now = stage.app.state.now_playing.clone().expect("a song");
    assert_eq!(now.origin, Some(MusicOrigin::List));
    now.origin = Some(MusicOrigin::Similar);
    let now = Some(now);
    stage.app.show_event(ShellEvent::NowPlaying { now });
    assert!(stage.says("Similar songs"));
    tap(&mut stage, "(\"lower\", Shuffle");
    assert_eq!(sent(&mut stage), [MusicCommand::SetShuffle { on: false }]);
}

#[test]
fn a_message_of_the_music_is_no_alarm() {
    let mut stage = page(1334, "album");
    tap(&mut stage, "(\"song\", (0, 4))");
    let toast = stage.app.state.toasts.back().expect("a message");
    assert_eq!(toast.level, ToastLevel::Info);
}

#[test]
fn every_page_asks_the_daemon_once_and_stays_quiet() {
    // No page may ask in every picture.
    for name in [
        "home", "library", "liked", "queue", "recents", "add-to", "podcast", "list", "devices",
        "lyrics",
    ] {
        let mut stage = page(1334, name);
        for _ in 0..5 {
            later(&mut stage, 1_000);
        }
        assert_eq!(sent(&mut stage), [], "{name}");
    }
}

#[test]
fn a_target_of_a_row_ends_where_the_next_begins() {
    let mut stage = page(1920, "queue");
    let list = stage.target("(\"song\", (0, 0))");
    let close = stage.target("(\"remove\", (0, 0))");
    let grip = stage.target("(\"grip\", (0, 0))");
    let gap = |a: Rect, b: Rect| (b.left() - a.right()).abs();
    assert!(gap(list, close) < 0.6 && gap(close, grip) < 0.6);
}

/// The bars of the sign of the song of now inside `r`: their heights.
fn level(stage: &mut Stage, r: Rect) -> Vec<i32> {
    let shapes = stage.draw(vec![]);
    let bars = shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Rect(bar) if bar.rect.width() < 9.0 && r.contains_rect(bar.rect) => {
            Some(bar.rect.height().round() as i32)
        }
        _ => None,
    });
    bars.collect()
}

#[test]
fn the_song_of_now_has_a_sign_that_tells_playing_from_paused() {
    for (width, name) in [(1334, "album"), (1920, "liked"), (1334, "playlist")] {
        let mut stage = page(width, name);
        let uri = song_of(&stage.app).expect("a song");
        let key = |stage: &Stage| match stage.app.music.spot() {
            Spot::Page(place) => place.key(),
            spot => panic!("{spot:?}"),
        };
        let shown = stage.app.state.pages.get(&key(&stage)).cloned();
        let shown = shown.expect("a page").expect("it loaded");
        let all = shown.sections[0].items.iter();
        let place = all.clone().position(|item| item.uri == uri);
        let Some(place) = place.filter(|n| *n < 5) else {
            panic!("{name}: the song of now is not in sight")
        };
        let row = |stage: &mut Stage, n: usize| stage.target(&format!("(\"song\", (0, {n}))"));
        let (own, other) = (row(&mut stage, place), row(&mut stage, (place + 1) % 5));
        for playing in [true, false] {
            let command = if playing {
                MusicCommand::Resume
            } else {
                MusicCommand::Pause
            };
            stage.app.send(ShellCommand::Music(command));
            settle(&mut stage);
            let bars = level(&mut stage, own);
            assert_eq!(bars.len(), 4, "{name}");
            let even = bars.iter().all(|high| *high == bars[0]);
            assert_eq!(even, !playing, "{name}: {bars:?}");
            assert!(level(&mut stage, other).is_empty(), "{name}");
        }
    }
}

#[test]
fn one_or_two_signs_of_a_page_have_their_words() {
    for width in WIDTHS {
        for (name, words) in [
            ("queue", &["Song radio"][..]),
            ("liked", &["Shuffle"]),
            ("playlist", &["Shuffle"]),
            ("artist", &["Shuffle", "Radio"]),
        ] {
            let mut stage = page(width, name);
            let panel = panel_of(&crate::screen::grid::Grid::new(
                &stage.app.layout(width, 882),
            ));
            let words = words.iter().map(|word| {
                let all = stage.words();
                let found = all.iter().find(|w| w.text == *word);
                let found = found.unwrap_or_else(|| panic!("{width} {name}: no {word}"));
                let grounds = stage.pills(sizes::MIN_TOUCH);
                let ground = grounds.iter().find(|(r, _)| r.contains_rect(found.place));
                ground.unwrap_or_else(|| panic!("{word} has no ground")).0
            });
            let grounds: Vec<Rect> = words.collect();
            let all = grounds.iter().fold(Rect::NOTHING, |all, r| all.union(*r));
            assert!((all.left() - panel.left()).abs() < 0.6, "{name}: {all}");
            assert!((all.right() - panel.right()).abs() < 0.6, "{name}: {all}");
            assert!(all.bottom() <= 882.0 - 12.0, "{name}: {all}");
        }
        // Three have no room for them.
        let mut stage = page(width, "album");
        assert!(!stage.says("Shuffle") && stage.has("(\"page\", Shuffle)"));
    }
}

#[test]
fn a_device_plays_only_while_the_music_does() {
    let mut stage = page(1334, "devices");
    for (command, here) in [(MusicCommand::Pause, false), (MusicCommand::Resume, true)] {
        stage.app.send(ShellCommand::Music(command));
        settle(&mut stage);
        assert_eq!(stage.says("Playing here"), here);
        assert!(!stage.has("(\"device\", 0)"), "it is chosen in both cases");
    }
    let mut stage = page(1920, "player-elsewhere");
    for (command, words) in [
        (MusicCommand::Pause, "On Kitchen"),
        (MusicCommand::Resume, "Playing on Kitchen"),
    ] {
        stage.app.send(ShellCommand::Music(command));
        settle(&mut stage);
        assert!(stage.says(words), "{words}");
    }
}

#[test]
fn an_order_has_one_name_and_is_seen_on_its_sign() {
    for width in WIDTHS {
        let mut stage = page(width, "library");
        let wide = width == 1920;
        assert_eq!(stage.says("Added last"), wide);
        let sign = stage.target("page-sort");
        let chosen = |stage: &mut Stage| {
            let pills = stage.pills(sizes::MIN_TOUCH);
            let own = pills
                .iter()
                .find(|(r, _)| (r.min - sign.min).length() < 0.6);
            own.map(|(_, fill)| *fill) == Some(Palette::DARK.surface_hi)
        };
        assert!(chosen(&mut stage));
        tap(&mut stage, "page-sort");
        assert!(
            stage.says("Added last"),
            "the same words where it is chosen"
        );
        tap(&mut stage, "(\"choice\", 0)");
        settle(&mut stage);
        assert!(!chosen(&mut stage));
    }
}

#[test]
fn a_long_line_below_a_cover_keeps_its_number() {
    for width in WIDTHS {
        for (line, two) in [
            (
                "3 songs, 1 episode, 12 not playable here",
                ["3 songs, 1 episode", "12 not playable here"],
            ),
            (
                "Sample Band and the Friends \u{2022} 1994",
                ["Sample Band", "1994"],
            ),
        ] {
            let mut stage = page(width, "playlist");
            let request = PageRequest::of("spotify:playlist:demo");
            answer(&mut stage, &request, |page| {
                page.subtitle = Some(line.into())
            });
            settle(&mut stage);
            let words = stage.words();
            let places = two.map(|part| {
                let found = words.iter().find(|w| w.text.starts_with(part));
                found.unwrap_or_else(|| panic!("{width}: no {part}")).place
            });
            assert!(places[0].bottom() <= places[1].top() + 4.0);
            let play = stage.target("\"Play\"");
            assert!(places[1].bottom() < play.top(), "{places:?} {play}");
        }
    }
}

#[test]
fn the_number_of_repeat_one_stands_in_the_middle_with_its_sign() {
    let mut stage = page(1920, "player-one");
    assert_eq!(
        stage.app.state.now_playing.as_ref().and_then(|t| t.repeat),
        Some(RepeatMode::One)
    );
    let hit = stage.target("Repeat");
    let words = stage.words();
    let one = words.iter().find(|w| w.text == "1").expect("a one").place;
    let pill = around(
        hit.center().x,
        hit.center().y,
        playing::LOWER.x,
        playing::LOWER.y,
    );
    assert!(pill.right() - one.right() >= 20.0, "{one} in {pill}");
}

#[test]
fn a_list_that_goes_on_fades_at_its_lower_end() {
    let faded = |stage: &mut Stage| {
        let shapes = stage.draw(vec![]);
        shapes.iter().any(|s| match &s.shape {
            egui::Shape::Mesh(mesh) => {
                let r = mesh.calc_bounds();
                mesh.vertices.len() == 4 && r.bottom() > 881.0 && r.width() > 600.0
            }
            _ => false,
        })
    };
    for width in WIDTHS {
        for name in ["queue", "album", "podcast", "recents", "library"] {
            let mut stage = page(width, name);
            assert!(faded(&mut stage), "{width} {name}");
            if let Some(at) = stage.app.music.scroll() {
                at.y = 1e6;
            }
            settle(&mut stage);
            // The rest of the episodes comes only when one gets there.
            assert!(
                name == "podcast" || !faded(&mut stage),
                "{width} {name}: its end is whole"
            );
        }
    }
}

#[test]
fn what_is_heard_of_an_episode_stands_beside_the_time_that_is_left() {
    for width in WIDTHS {
        let mut stage = page(width, "podcast");
        let words = stage.words();
        let left = words.iter().find(|w| w.text.ends_with(" left"));
        let left = left.expect("an episode that was begun").place;
        let bars = stage.pills(8.0);
        let bar = bars.iter().find(|(r, _)| r.left() > left.right());
        let bar = bar.expect("a bar").0;
        assert!(
            (bar.center().y - left.center().y).abs() < 6.0,
            "{bar} {left}"
        );
    }
}

#[test]
fn a_page_that_does_not_load_has_the_name_that_was_tapped() {
    for width in WIDTHS {
        let mut stage = page(width, "library");
        let name = "Road trip";
        assert!(stage.says(name));
        tap(&mut stage, "(\"card\", 0, 1)");
        let Spot::Page(place) = stage.app.music.spot().clone() else {
            panic!("no page");
        };
        let now = stage.app.now_ms();
        let state = &mut stage.app.state;
        state.forget_music_page(&place.uri);
        state.expect_music_page(9_999, &place.uri, now);
        settle(&mut stage);
        assert!(stage.says(name), "while it is on its way");
        stage.app.show_event(ShellEvent::MusicPage {
            request_id: 9_999,
            result: Err(ServiceError::timeout("too slow")),
        });
        assert!(stage.says(name) && stage.says("Try again"));
    }
}

#[test]
fn the_time_of_a_song_over_an_hour_is_whole() {
    let mut stage = page(1920, "playlist");
    let request = PageRequest::of("spotify:playlist:demo");
    answer(&mut stage, &request, |page| {
        page.sections[0].items[0].duration_ms = Some(3_725_000);
    });
    settle(&mut stage);
    let words = stage.words();
    assert!(words.iter().any(|w| w.text == "1:02:05"));
}

// ---- What did not load comes by itself ----

/// The player here has its connection to Spotify, or lost it.
fn player_is(stage: &mut Stage, online: bool) {
    let status = carlink_core::music::MusicStatus {
        online: Some(online),
        ..stage.app.state.music.clone()
    };
    stage.app.show_event(ShellEvent::MusicStatus(status));
    settle(stage);
}

fn internet_is(stage: &mut Stage, online: bool) {
    let mut settings = stage.app.state.settings.clone().expect("the settings");
    settings.online = Some(online);
    stage.app.show_event(ShellEvent::Settings(settings));
    settle(stage);
}

/// Either of them tells that it is worth asking again.
const BACK: [fn(&mut Stage, bool); 2] = [player_is, internet_is];

/// The page that is shown did not load.
fn page_fails(stage: &mut Stage, error: ServiceError) {
    let Spot::Page(place) = stage.app.music.spot().clone() else {
        panic!("no page");
    };
    let (key, now) = (place.key(), stage.app.now_ms());
    stage.app.state.pages.forget(&key.uri);
    stage.app.state.pages.expect(9_999, &key.request(), now);
    let result = Err(error);
    let request_id = 9_999;
    stage
        .app
        .show_event(ShellEvent::MusicPage { request_id, result });
    settle(stage);
    assert!(stage.says("Try again"));
}

#[test]
fn a_page_that_did_not_load_comes_by_itself_when_the_connection_is_back() {
    for name in ["home", "library", "album", "recents", "list"] {
        for is in BACK {
            let mut stage = page(1334, name);
            is(&mut stage, false);
            // The phone has the sound, and it keeps it.
            let mut song = stage.app.state.now_playing.clone().expect("a song");
            (song.source, song.playing) = (MediaSource::Phone, true);
            let now = Some(song);
            stage.app.show_event(ShellEvent::NowPlaying { now });
            page_fails(&mut stage, ServiceError::unavailable("no internet"));
            assert_eq!(sent(&mut stage), [], "{name}");
            is(&mut stage, true);
            let commands = sent(&mut stage);
            assert_eq!(asked(&commands).len(), 1, "{name}: {commands:?}");
            assert_eq!(commands.len(), 1, "nothing plays: {commands:?}");
            assert!(!stage.says("Try again"), "{name}");
            assert!(stage.app.phone_plays());
            // Told once more, that is no news.
            is(&mut stage, true);
            assert_eq!(sent(&mut stage), [], "{name}");
        }
    }
}

#[test]
fn a_page_that_did_not_load_is_asked_for_again_after_a_pause() {
    let mut stage = page(1334, "home");
    page_fails(&mut stage, ServiceError::timeout("too slow"));
    later(&mut stage, 4_000);
    assert_eq!(sent(&mut stage), []);
    assert!(stage.says("Try again"));
    later(&mut stage, 1_000);
    assert_eq!(asked(&sent(&mut stage)).len(), 1);
    assert!(!stage.says("Try again"));

    // What cannot pass stays as it is.
    for error in [
        ServiceError::denied("needs Premium"),
        ServiceError::not_found("no such page"),
    ] {
        let mut stage = page(1334, "home");
        for is in BACK {
            is(&mut stage, false);
        }
        page_fails(&mut stage, error);
        later(&mut stage, 600_000);
        for is in BACK {
            is(&mut stage, true);
        }
        assert_eq!(sent(&mut stage), []);
        assert!(stage.says("Try again"));
    }
}

#[test]
fn a_page_behind_another_one_loads_when_one_comes_back_to_it() {
    let mut stage = page(1334, "home");
    player_is(&mut stage, false);
    page_fails(&mut stage, ServiceError::unavailable("no internet"));
    stage.app.open_choice(Choice::Sleep);
    settle(&mut stage);
    player_is(&mut stage, true);
    assert_eq!(sent(&mut stage), [], "nobody sees it");
    stage.app.music.back();
    settle(&mut stage);
    assert_eq!(asked(&sent(&mut stage)).len(), 1);
    assert!(!stage.says("Try again"));
}

#[test]
fn the_rest_of_a_list_comes_by_itself_and_the_list_stays_where_it_is() {
    let part_fails = |stage: &mut Stage| {
        let now = stage.app.now_ms();
        let part = PageRequest {
            from: 200,
            ..PageRequest::of("spotify:collection")
        };
        stage.app.state.pages.expect(9_999, &part, now);
        stage.app.show_event(ShellEvent::MusicPage {
            request_id: 9_999,
            result: Err(ServiceError::unavailable("no internet")),
        });
        stage.app.music.scroll().expect("a list").y = 1e6;
        settle(stage);
        assert!(stage.says("The rest did not load"));
        assert_eq!(asked(&sent(stage)), []);
        stage.app.music.scroll().expect("a list").y
    };
    for is in BACK {
        let mut stage = page(1334, "liked");
        is(&mut stage, false);
        let y = part_fails(&mut stage);
        is(&mut stage, true);
        let pages = asked(&sent(&mut stage));
        assert_eq!((pages.len(), pages[0].from), (1, 200), "{pages:?}");
        assert!(!stage.says("The rest did not load"));
        assert_eq!(stage.app.music.scroll().expect("a list").y, y);
    }
    let mut stage = page(1334, "liked");
    let y = part_fails(&mut stage);
    later(&mut stage, 5_000);
    let pages = asked(&sent(&mut stage));
    assert_eq!((pages.len(), pages[0].from), (1, 200), "{pages:?}");
    assert!(!stage.says("The rest did not load"));
    assert_eq!(stage.app.music.scroll().expect("a list").y, y);
}

#[test]
fn a_search_that_failed_is_repeated_by_itself() {
    let failed = || {
        let mut stage = page(1334, "results");
        for is in BACK {
            is(&mut stage, false);
        }
        stage.app.state.music_results.clear();
        stage.app.state.expected.music = Some(9_999);
        let result = Err(ServiceError::unavailable("no internet"));
        let request_id = 9_999;
        let answer = ShellEvent::MusicResults { request_id, result };
        stage.app.show_event(answer);
        settle(&mut stage);
        assert!(stage.says("Spotify could not search just now."));
        assert_eq!(sent(&mut stage), []);
        stage
    };
    let searched = |stage: &mut Stage| {
        let commands = sent(stage);
        let [MusicCommand::Search { query, .. }] = &commands[..] else {
            panic!("{commands:?}");
        };
        assert_eq!(query, "a");
        assert!(!stage.says("Try again"));
    };
    for is in BACK {
        let mut stage = failed();
        is(&mut stage, true);
        searched(&mut stage);
    }
    let mut stage = failed();
    later(&mut stage, 4_000);
    assert_eq!(sent(&mut stage), []);
    later(&mut stage, 1_000);
    searched(&mut stage);

    // It says so once, and not again for what nobody asked for.
    let mut stage = failed();
    assert!(toast(&stage).is_some());
    stage.app.state.toasts.clear();
    let now = stage.app.now_ms();
    stage.app.set_clock(now + 5_000);
    stage.draw(vec![]);
    let commands = sent(&mut stage);
    let [MusicCommand::Search { request_id, .. }] = commands[..] else {
        panic!("{commands:?}");
    };
    let result = Err(ServiceError::unavailable("no internet"));
    let answer = ShellEvent::MusicResults { request_id, result };
    stage.app.show_event(answer);
    assert!(stage.app.state.music_failed);
    assert_eq!(toast(&stage), None);

    // Nobody waits for it while the next one is typed.
    let mut stage = failed();
    tap(&mut stage, "music-field");
    player_is(&mut stage, true);
    later(&mut stage, 60_000);
    assert_eq!(sent(&mut stage), []);
}

#[test]
fn the_words_of_a_song_come_by_themselves() {
    let failed = |error| {
        let mut stage = page(1334, "lyrics");
        for is in BACK {
            is(&mut stage, false);
        }
        stage.app.state.expected.lyrics = Some(9_999);
        stage.app.state.lyrics = None;
        let result = Err(error);
        let request_id = 9_999;
        stage
            .app
            .show_event(ShellEvent::Lyrics { request_id, result });
        settle(&mut stage);
        assert_eq!(sent(&mut stage), []);
        stage
    };
    let offline = || ServiceError::unavailable("no internet");
    for is in BACK {
        let mut stage = failed(offline());
        assert!(stage.says("Try again"));
        is(&mut stage, true);
        let commands = sent(&mut stage);
        assert!(matches!(commands[..], [MusicCommand::Lyrics { .. }]));
        assert!(!stage.says("Try again"));
    }
    let mut stage = failed(offline());
    later(&mut stage, 5_000);
    let commands = sent(&mut stage);
    assert!(matches!(commands[..], [MusicCommand::Lyrics { .. }]));
    assert!(!stage.says("Try again"));

    let mut stage = failed(ServiceError::NotFound("no words".into()));
    player_is(&mut stage, true);
    later(&mut stage, 600_000);
    assert_eq!(sent(&mut stage), [], "there are none");
}

#[test]
fn the_devices_are_looked_for_again_by_themselves() {
    let failed = || {
        let mut stage = page(1334, "devices");
        for is in BACK {
            is(&mut stage, false);
        }
        stage.app.state.music_devices.clear();
        fails(&mut stage, "music.devices");
        settle(&mut stage);
        assert_eq!(sent(&mut stage), []);
        stage
    };
    for is in BACK {
        let mut stage = failed();
        is(&mut stage, true);
        assert_eq!(sent(&mut stage), [MusicCommand::Devices]);
        assert!(stage.app.state.music_devices.shown(0).is_some());
    }
    let mut stage = failed();
    later(&mut stage, 5_000);
    assert_eq!(sent(&mut stage), [MusicCommand::Devices]);
}
