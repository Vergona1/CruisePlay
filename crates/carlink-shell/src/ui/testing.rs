//! Helpers for tests that draw a screen without a window and tap on it.

use std::sync::Arc;

use carlink_core::Config;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Ui, vec2};

use crate::app::{ShellApp, UiAction, demo_app};
use crate::args::Options;
use crate::layout::Layout;

thread_local! {
    static TARGETS: std::cell::RefCell<Vec<(Rect, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    static WALL_CLOCK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The time of day of this test, ms since the Unix epoch; `None` for the real one.
pub(crate) fn wall_clock() -> Option<u64> {
    WALL_CLOCK.get()
}

/// Half a minute past noon on 27 December 2026. The demo has dates of that year, and a list
/// writes the year only of another one.
const SOME_DAY: u64 = 1_798_372_830_000;

/// From here on it is always the same time of day in this test.
pub(crate) fn stop_wall_clock() {
    WALL_CLOCK.set(Some(SOME_DAY));
}

/// Remembers a rectangle that takes taps.
pub(crate) fn note_target(rect: Rect, salt: &impl std::fmt::Debug) {
    TARGETS.with_borrow_mut(|t| t.push((rect, format!("{salt:?}"))));
}

/// The rectangles that took taps since the last call.
pub(crate) fn take_targets() -> Vec<(Rect, String)> {
    TARGETS.with_borrow_mut(std::mem::take)
}

/// The shell on the demo daemon, with its first events applied.
pub(crate) fn demo() -> ShellApp {
    demo_sized("1280x720")
}

/// The same in a car with a display of this size.
pub(crate) fn demo_sized(size: &str) -> ShellApp {
    let argv = ["carlink-shell", "--demo", "--size", size];
    let options = Options::parse_from(argv).expect("options");
    let mut app = demo_app(&options, Arc::new(Config::default()));
    app.pump(0);
    // Most tests look at where things end. Those about the way there switch it on.
    app.motion.set_instant(true);
    app
}

/// Draws with `draw` and taps at `at`. Returns the actions of all frames.
pub(crate) fn tap(
    l: &Layout,
    at: Pos2,
    mut draw: impl FnMut(&mut Ui, &mut Vec<UiAction>),
) -> Vec<UiAction> {
    let ctx = egui::Context::default();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut actions = Vec::new();
    let frames = [
        vec![],
        vec![Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false), Event::PointerGone],
        vec![],
    ];
    for (i, events) in frames.into_iter().enumerate() {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(l.width, l.height))),
            time: Some(i as f64 * 0.05),
            events,
            ..RawInput::default()
        };
        let mut full = ctx.run_ui(input, |ui| draw(ui, &mut actions));
        // The font upload is not needed here; it must still be consumed before drop.
        full.textures_delta.clear();
    }
    actions
}

/// Our screens as the car shows them, checked as a whole.
pub(crate) mod screens {
    use carlink_core::ipc::{MusicCommand, PairingCommand, VideoCommand};
    use carlink_core::{
        CallState, CallStatus, Contact, MusicPage, PhoneNumber, ShellCommand, WaitingCall,
    };
    use eframe::App as _;
    use egui::Shape;

    use super::*;
    use crate::background;
    use crate::format;
    use crate::screen::grid::Grid;
    use crate::screen::{PhoneTab, Screen, SettingsPage};
    use crate::sizes::{self, playing};

    /// The two pictures of the car first.
    const SIZES: [(u32, u32); 5] = [
        (1334, 882),
        (1920, 882),
        (800, 480),
        (1280, 720),
        (1920, 720),
    ];
    const LONG: &str = "Dr. Wilhelmina WWWWWWWWW von und zu Hohenschwangau-Neuschwanstein, the \
                        third of that name, with everything that goes with it";

    /// Screens with a list that moves under the finger.
    const LISTS: [&str; 12] = [
        "places",
        "settings",
        "wi-fi",
        "music",
        "contact",
        "favourites",
        "recent calls",
        "side bar",
        "search",
        "fuel",
        "video",
        "numbers",
    ];

    pub(crate) struct Stage {
        pub(crate) app: ShellApp,
        ctx: egui::Context,
        size: (u32, u32),
        time: f64,
        /// The time of the last picture.
        drawn: f64,
    }

    pub(crate) type Set = fn(&mut ShellApp);

    /// Every screen of ours, and what leads to it.
    fn screens() -> Vec<(&'static str, Set)> {
        fn music(app: &mut ShellApp, uri: &str) {
            app.open(Screen::NowPlaying);
            app.open_music_page(uri);
        }
        fn page(app: &mut ShellApp, page: SettingsPage) {
            app.open(Screen::Settings);
            app.stack.open_page(page);
        }
        fn call(app: &mut ShellApp, status: CallStatus) {
            app.open(Screen::Phone);
            app.state.call.status = status;
            app.state.call.name = Some("Alex Demo".into());
            app.state.call.audio_in_car = Some(true);
        }
        vec![
            ("player", |app| app.open(Screen::NowPlaying)),
            ("music home", |app| music(app, MusicPage::HOME)),
            ("music library", |app| music(app, MusicPage::LIBRARY)),
            ("music liked", |app| music(app, MusicPage::LIKED)),
            ("music artist", |app| music(app, "spotify:artist:demo")),
            ("music album", |app| music(app, "spotify:album:demo")),
            ("music search", |app| {
                app.open(Screen::NowPlaying);
                app.open_music_search();
            }),
            ("music results", |app| {
                app.open(Screen::NowPlaying);
                app.open_music_search();
                app.music_query = "a".into();
                let request_id = app.request_id();
                let query = "a".into();
                app.send(ShellCommand::Music(MusicCommand::Search {
                    request_id,
                    query,
                }));
                app.show_music_results();
            }),
            ("player of an episode", |app| {
                app.show_music_page("player-episode");
            }),
            ("player of a speaker", |app| {
                app.show_music_page("player-elsewhere");
            }),
            ("player lyrics", |app| {
                app.show_music_page("lyrics");
            }),
            ("music menu", |app| {
                app.show_music_page("more");
            }),
            ("music menu of a song", |app| {
                app.show_music_page("more-song");
            }),
            ("music menu of an episode", |app| {
                app.show_music_page("more-episode");
            }),
            ("music queue", |app| {
                app.show_music_page("queue");
            }),
            ("music list", |app| {
                app.show_music_page("list");
            }),
            ("music list search", |app| {
                app.show_music_page("list-find");
            }),
            ("music library, playlists", |app| {
                app.show_music_page("library-kind");
            }),
            ("music recents", |app| {
                app.show_music_page("recents");
            }),
            ("music add to playlist", |app| {
                app.show_music_page("add-to");
            }),
            ("music podcast", |app| {
                app.show_music_page("podcast");
            }),
            ("music speed", |app| {
                app.show_music_page("speed");
            }),
            ("music sleep", |app| {
                app.show_music_page("sleep");
            }),
            ("music devices", |app| {
                app.show_music_page("devices");
            }),
            ("music sound", |app| {
                app.show_music_page("sound");
            }),
            ("music sort", |app| {
                app.show_music_page("sort");
            }),
            ("contacts", |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Contacts;
            }),
            ("favourites", |app| app.open(Screen::Phone)),
            ("recent calls", |app| {
                let ring = |status| CallState {
                    phone_connected: true,
                    status,
                    number: Some("5550102030".into()),
                    ..CallState::default()
                };
                for _ in 0..9 {
                    for status in [CallStatus::Incoming, CallStatus::Idle] {
                        app.show_event(carlink_core::ShellEvent::Call(ring(status)));
                    }
                }
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Recents;
            }),
            ("keypad", |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Keypad;
                app.phone_digits = "555".into();
            }),
            ("contact filter", |app| {
                app.open(Screen::Phone);
                app.contact_filter_open = true;
            }),
            ("call", |app| call(app, CallStatus::Active)),
            ("call with keys", |app| {
                call(app, CallStatus::Active);
                app.call_keypad = true;
            }),
            ("two calls", |app| {
                call(app, CallStatus::Active);
                app.state.call.held = Some(WaitingCall::default());
            }),
            ("dialing", |app| call(app, CallStatus::Dialing)),
            ("settings", |app| app.open(Screen::Settings)),
            ("apps", |app| page(app, SettingsPage::Apps)),
            ("driving", |app| page(app, SettingsPage::Driving)),
            ("places", |app| assert!(app.show_page("places"))),
            ("places to delete", |app| {
                assert!(app.show_page("places-asks"))
            }),
            ("no places", |app| assert!(app.show_page("places-none"))),
            ("a place", |app| assert!(app.show_page("places-guess"))),
            ("name of a place", |app| {
                assert!(app.show_page("places-name"))
            }),
            ("startup", |app| page(app, SettingsPage::Startup)),
            ("name to greet", |app| {
                assert!(app.show_page("startup-name"))
            }),
            ("spotify", |app| page(app, SettingsPage::Spotify)),
            ("spotify sound", |app| page(app, SettingsPage::Sound)),
            ("vehicle", |app| page(app, SettingsPage::Vehicle)),
            ("the pedal lock", |app| assert!(app.show_page("pedal-lock"))),
            ("the pedal lock without a PIN", |app| {
                assert!(app.show_page("pedal-lock-new"))
            }),
            ("the pedal lock with a curve", |app| {
                assert!(app.show_page("pedal-lock-curve"))
            }),
            ("the pedal lock that cannot be", |app| {
                assert!(app.show_page("pedal-lock-never"))
            }),
            ("the pedal PIN", |app| {
                assert!(app.show_page("pedal-lock-pin"))
            }),
            ("the pedal PIN again", |app| {
                assert!(app.show_page("pedal-lock-again"))
            }),
            ("about", |app| page(app, SettingsPage::About)),
            ("iphone", |app| app.open(Screen::Bluetooth)),
            ("bluetooth", |app| app.open(Screen::BluetoothSwitches)),
            ("display", |app| app.open(Screen::Display)),
            ("side bar", |app| app.open(Screen::SideBar)),
            ("wi-fi", |app| app.open(Screen::Wifi)),
            ("starlink", |app| app.open(Screen::Starlink)),
            ("starlink details", |app| {
                assert!(app.show_page("starlink-details"))
            }),
            ("starlink trouble", |app| {
                assert!(app.show_page("starlink-trouble"))
            }),
            ("starlink trouble details", |app| {
                assert!(app.show_page("starlink-trouble-details"))
            }),
            ("starlink young", |app| {
                assert!(app.show_page("starlink-young"))
            }),
            ("starlink young details", |app| {
                assert!(app.show_page("starlink-young-details"))
            }),
            ("starlink roof", |app| {
                assert!(app.show_page("starlink-roof"))
            }),
            ("starlink roof details", |app| {
                assert!(app.show_page("starlink-roof-details"))
            }),
            ("starlink asking", |app| {
                assert!(app.show_page("starlink-asking"))
            }),
            ("starlink asking details", |app| {
                assert!(app.show_page("starlink-asking-details"))
            }),
            ("starlink off", |app| assert!(app.show_page("starlink-off"))),
            ("pedal", |app| assert!(app.show_page("pedal"))),
            ("pedal with names", |app| {
                assert!(app.show_page("pedal-names"))
            }),
            ("pedal favourites", |app| {
                assert!(app.show_page("pedal-full"))
            }),
            ("pedal without favourites", |app| {
                assert!(app.show_page("pedal-bare"))
            }),
            ("pedal asked", |app| assert!(app.show_page("pedal-asked"))),
            ("pedal unconfirmed", |app| {
                assert!(app.show_page("pedal-unconfirmed"))
            }),
            ("pedal gone", |app| assert!(app.show_page("pedal-gone"))),
            ("pedal refused", |app| {
                assert!(app.show_page("pedal-refused"))
            }),
            ("pedal new", |app| assert!(app.show_page("pedal-new"))),
            ("pedal options", |app| {
                assert!(app.show_page("pedal-options"))
            }),
            ("pedal devices", |app| {
                assert!(app.show_page("pedal-devices"))
            }),
            ("pedal modes", |app| assert!(app.show_page("pedal-modes"))),
            ("pedal mode name", |app| {
                assert!(app.show_page("pedal-mode-name"))
            }),
            ("pedal rename", |app| assert!(app.show_page("pedal-rename"))),
            ("pedal about", |app| assert!(app.show_page("pedal-about"))),
            ("pedal help", |app| assert!(app.show_page("pedal-help"))),
            ("pedal find", |app| assert!(app.show_page("pedal-find"))),
            ("pedal find ended", |app| {
                assert!(app.show_page("pedal-find-ended"))
            }),
            ("pedal find first", |app| {
                assert!(app.show_page("pedal-find-first"))
            }),
            ("pedal digits", |app| assert!(app.show_page("pedal-digits"))),
            ("pedal name", |app| assert!(app.show_page("pedal-name"))),
            ("wi-fi off", |app| assert!(app.show_page("wifi-off"))),
            ("network", |app| assert!(app.show_page("wifi-network"))),
            ("network in use", |app| {
                assert!(app.show_page("wifi-joined"))
            }),
            ("password", |app| assert!(app.show_page("wifi-typed"))),
            ("password wrong", |app| assert!(app.show_page("wifi-wrong"))),
            ("saved password wrong", |app| {
                assert!(app.show_page("wifi-old-password"))
            }),
            ("password joining", |app| {
                assert!(app.show_page("wifi-joining"))
            }),
            ("other network", |app| assert!(app.show_page("wifi-other"))),
            ("pairing", |app| app.open(Screen::Pairing)),
            ("pairing with codes", |app| {
                app.open(Screen::Pairing);
                for command in [
                    PairingCommand::StartHttpPairing,
                    PairingCommand::StartBluetoothPairing,
                ] {
                    app.send(ShellCommand::Pairing(command));
                }
            }),
            ("search", |app| app.open(Screen::Search)),
            ("search with text", |app| {
                app.open(Screen::Search);
                app.search.set_text("coffee".into(), 0);
                // Asked for by now, on a slow computer and on a fast one.
                app.set_clock(1_000);
            }),
            ("fuel", |app| app.open(Screen::Fuel)),
            ("video", |app| {
                app.open(Screen::Video);
                app.state.video.open = true;
                app.state.video.title = Some("A video".into());
                let request_id = app.request_id();
                let query = "a".into();
                app.send(ShellCommand::Video(VideoCommand::Search {
                    request_id,
                    query,
                }));
            }),
        ]
    }

    /// Names as long as they come, and no covers.
    fn worst(app: &mut ShellApp) {
        let state = &mut app.state;
        for contact in &mut state.contacts {
            contact.name = LONG.into();
        }
        state.contacts.extend((0..20).map(|_| Contact {
            name: LONG.into(),
            numbers: vec![PhoneNumber {
                label: String::new(),
                number: "5".repeat(80),
            }],
            address: None,
            photo: None,
        }));
        if let Some(track) = &mut state.now_playing {
            track.title = LONG.into();
            track.artist = Some(LONG.into());
            track.album = Some(LONG.into());
            track.image_url = None;
        }
        for item in &mut state.music_results {
            item.title = LONG.into();
            item.image_url = None;
        }
        state.pages.rename_all(LONG);
        state.music_devices.rename_all(LONG);
        let searches = &mut state.music_searches.items;
        searches.iter_mut().for_each(|words| *words = LONG.into());
        for item in &mut state.video_results {
            item.title = LONG.into();
        }
        for place in state.places.iter_mut().flatten() {
            place.name = LONG.into();
            place.address = Some(LONG.into());
        }
        state.call.name = state.call.name.as_ref().map(|_| LONG.into());
        state.call.phone_name = Some(LONG.into());
        state.video.title = state.video.title.as_ref().map(|_| LONG.into());
        state.pairing.http_url = state.pairing.http_url.as_ref().map(|_| LONG.into());
        state.pairing.bluetooth_candidate = Some(LONG.into());
        if let Some(settings) = &mut state.settings {
            settings.wifi_ssid = Some(LONG.into());
            settings.version = LONG.into();
            settings.spotify_account = Some(LONG.into());
        }
        // The longest a network can have, in the widest letters.
        for (n, network) in state.wifi.networks.iter_mut().enumerate() {
            network.name = format!("{n}{}", "W".repeat(31));
        }
        // As long as the daemon takes a name.
        let wide = "W".repeat(30);
        for unit in &mut state.pedal.units {
            unit.name.clone_from(&wide);
            let modes = unit.mode_names.values_mut();
            modes.for_each(|name| name.clone_from(&wide));
        }
        for unit in &mut state.pedal.found {
            unit.name = LONG.into();
        }
        state.wifi.joined = Some("M".repeat(32));
        state.spotify.detail = Some(LONG.into());
    }

    /// Without and with long names; other screens than the car's only with them.
    fn cases(size: (u32, u32)) -> &'static [bool] {
        if size.1 == 882 {
            &[false, true]
        } else {
            &[true]
        }
    }

    impl Stage {
        pub(crate) fn new(size: (u32, u32), set: Set) -> Self {
            let mut stage = Self {
                app: demo_sized(&format!("{}x{}", size.0, size.1)),
                ctx: egui::Context::default(),
                size,
                time: 0.0,
                drawn: 0.0,
            };
            stage.app.set_clock(10_000);
            stage.app.still_demo();
            stage.draw(vec![]);
            set(&mut stage.app);
            for _ in 0..3 {
                stage.draw(vec![]);
            }
            // It has been so for a while.
            stage.app.guard = crate::ui::guard::Guard::default();
            stage
        }

        pub(crate) fn draw(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
            self.time += 0.05;
            // Both clocks go on together. A test may also set the one of the app.
            let since = ((self.time - self.drawn) * 1_000.0).round() as u64;
            self.app.set_clock(self.app.now_ms() + since);
            self.drawn = self.time;
            let size = vec2(self.size.0 as f32, self.size.1 as f32);
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(self.time),
                events,
                ..RawInput::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
            out.shapes
        }

        /// The targets beside the side bar.
        pub(crate) fn targets(&mut self) -> Vec<(Rect, String)> {
            take_targets();
            self.draw(vec![]);
            let l = self.app.layout(self.size.0, self.size.1);
            let mut all = take_targets();
            all.retain(|(r, _)| r.center().x > l.dock_w);
            all
        }

        pub(crate) fn tap(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.draw(vec![Event::PointerMoved(pos)]);
            self.draw(vec![button(true)]);
            self.draw(vec![button(false), Event::PointerGone]);
            self.draw(vec![]);
        }

        /// What a tap can change.
        fn seen(&self) -> String {
            let app = &self.app;
            let field = (&app.music_query, &app.video_query, &app.contact_filter);
            format!(
                "{} {:?} {:?} {:?} {:?} {} {} {} {} {} {} {:?} {} {} {} {:?} {:?} {:?} {}",
                app.state.toasts.len(),
                app.sent.len(),
                app.stack,
                app.music.spot(),
                field,
                app.list.y(),
                app.contact_filter_open,
                app.call_keypad,
                app.adding_call,
                app.phone_digits,
                app.search.text(),
                app.keyboard,
                app.setup.is_some(),
                app.forgets.is_some(),
                app.contact_shown.is_some(),
                app.wifi,
                {
                    let view = &app.starlink_view;
                    (view.details, view.warnings_from, view.more_lines)
                },
                app.pedal_view.seen(),
                app.lock.seen(),
            )
        }
    }

    /// Every screen, and what else changes the picture behind one.
    pub(crate) fn grounds() -> Vec<(&'static str, Set)> {
        fn call(app: &mut ShellApp, status: CallStatus) {
            app.open(Screen::Phone);
            app.state.call.status = status;
        }
        let mut all = screens();
        all.extend([
            ("home", (|app| app.open(Screen::Home)) as Set),
            ("dialled", |app| {
                app.open(Screen::Phone);
                // A page that has only just come calls nobody.
                app.guard = crate::ui::guard::Guard::default();
                app.state.call.phone_connected = true;
                app.dial("5125550123".into(), &mut Vec::new());
                assert!(app.guard.dialled().is_some());
                assert_eq!(app.state.call.status, CallStatus::Idle);
            }),
            ("search in a call", |app| {
                call(app, CallStatus::Active);
                app.contact_filter_open = true;
            }),
            ("somebody to add", |app| {
                call(app, CallStatus::Active);
                app.state.call.can_add = true;
                app.adding_call = true;
            }),
            ("a call that rings while adding", |app| {
                call(app, CallStatus::Active);
                app.state.call.can_add = true;
                app.state.call.waiting = Some(WaitingCall::default());
                app.adding_call = true;
            }),
            ("video gate", |app| {
                app.open(Screen::Video);
                app.state.foreground = Some(carlink_core::AppId::YouTube);
                app.state.gates.video_allowed = false;
                assert!(app.state.video_gate_closed());
            }),
        ]);
        all
    }

    #[test]
    fn the_picture_behind_a_page_goes_on_behind_the_bar_and_is_drawn_once() {
        for size in &SIZES[..2] {
            for (name, set) in grounds() {
                // The first picture has it right too, before the page has drawn once.
                let mut stage = Stage::new(*size, |_| {});
                set(&mut stage.app);
                let bar = stage.app.layout(size.0, size.1).dock_w;
                for _ in 0..2 {
                    let (mut behind_bar, mut beside) = (Vec::new(), Vec::new());
                    for shape in stage.draw(vec![]) {
                        let Shape::Mesh(mesh) = &shape.shape else {
                            continue;
                        };
                        if mesh.texture_id != egui::TextureId::default()
                            || mesh.vertices.len() != background::POINTS
                        {
                            continue;
                        }
                        let part = if shape.clip_rect.center().x < bar {
                            &mut behind_bar
                        } else {
                            &mut beside
                        };
                        part.push(mesh.vertices[0].color);
                    }
                    assert_eq!(behind_bar, beside, "{size:?} {name}");
                    // The player has a colour of its cover instead, and the dish its own ground.
                    let plain = ["player", "starlink", "pedal"]
                        .iter()
                        .any(|page| name.starts_with(page));
                    let curves = if plain { 0 } else { 4 };
                    assert_eq!(beside.len(), curves, "{size:?} {name}");
                    let share = match name {
                        _ if plain => continue,
                        "home" => continue,
                        "call"
                        | "call with keys"
                        | "two calls"
                        | "dialing"
                        | "dialled"
                        | "a call that rings while adding" => background::CALL,
                        _ => background::PAGE,
                    };
                    let quiet = background::quiet(&stage.app.palette(), share);
                    let strongest = quiet.curves[0].gamma_multiply(background::FADE[0].1);
                    assert_eq!(beside[0], strongest, "{size:?} {name}");
                }
            }
        }
    }

    #[test]
    fn nothing_covers_the_picture_with_the_plain_ground() {
        for size in &SIZES[..2] {
            for (name, set) in grounds() {
                let mut stage = Stage::new(*size, set);
                for moved in [0.0, 150.0] {
                    stage.app.list.put(moved);
                    let ground = stage.app.palette().background;
                    let boxes = stage.draw(vec![]).into_iter().filter(|s| match &s.shape {
                        // The ground itself is as high as the screen.
                        Shape::Rect(r) => {
                            r.fill == ground && r.rect.width() > 300.0 && r.rect.height() < 800.0
                        }
                        _ => false,
                    });
                    assert_eq!(boxes.count(), 0, "{size:?} {name} {moved}");
                }
            }
        }
    }

    #[test]
    fn no_name_is_drawn_behind_the_letter_at_the_top() {
        for size in &SIZES[..2] {
            let mut stage = Stage::new(*size, |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Contacts;
            });
            let contacts = stage.app.state.contacts.clone();
            for moved in (0..700).step_by(7) {
                stage.app.list.put(moved as f32);
                let (mut letters, mut names) = (Vec::new(), Vec::new());
                for shape in stage.draw(vec![]) {
                    let Shape::Text(text) = &shape.shape else {
                        continue;
                    };
                    let words = text.galley.text();
                    let seen = text.visual_bounding_rect().intersect(shape.clip_rect);
                    if !seen.is_positive() {
                        continue;
                    }
                    if contacts.iter().any(|c| c.name == words) {
                        names.push(seen);
                    } else if words.len() == 1 && (150.0..200.0).contains(&seen.left()) {
                        letters.push(seen);
                    }
                }
                assert!(!letters.is_empty() && !names.is_empty(), "{moved}");
                for (name, letter) in names
                    .iter()
                    .flat_map(|n| letters.iter().map(move |l| (n, l)))
                {
                    let apart = name.top() >= letter.bottom() || name.bottom() <= letter.top();
                    assert!(apart, "{size:?} {moved}: {name:?} {letter:?}");
                }
            }
        }
    }

    #[test]
    fn no_text_is_small_or_cut_without_an_ellipsis() {
        let mut wrong = Vec::new();
        for size in SIZES {
            let window = vec2(size.0 as f32, size.1 as f32);
            let window = Rect::from_min_size(Pos2::ZERO, window).expand(1.0);
            for (name, set) in screens() {
                for long in cases(size) {
                    let mut stage = Stage::new(size, set);
                    if *long {
                        worst(&mut stage.app);
                    }
                    let l = stage.app.layout(size.0, size.1);
                    let least = Grid::new(&l).text(sizes::MIN_TEXT) - 0.1;
                    for shape in stage.draw(vec![]) {
                        let Shape::Text(text) = &shape.shape else {
                            continue;
                        };
                        let r = text.visual_bounding_rect();
                        if r.center().x < l.dock_w {
                            continue;
                        }
                        let mut say = |what: &str| {
                            let words: String = text.galley.text().chars().take(30).collect();
                            wrong.push(format!("{size:?} {name} {long}: {words:?} {what} {r:?}"));
                        };
                        let font = text.galley.job.sections.iter();
                        let smallest = font.map(|s| s.format.font_id.size).fold(999.0, f32::min);
                        if smallest < least {
                            say(&format!("is {smallest} px of {least}"));
                        }
                        // Lists run out above and below, and never to the sides.
                        let list = LISTS.iter().any(|list| name.starts_with(list))
                            && shape.clip_rect.width() < window.width() - l.dock_w - 1.0;
                        let mut room = window.intersect(shape.clip_rect.expand(1.0));
                        if list {
                            (room.min.y, room.max.y) = (f32::MIN, f32::MAX);
                        }
                        if !room.contains_rect(r) {
                            say("is cut");
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn targets_are_large_enough_and_never_overlap() {
        let mut wrong = Vec::new();
        for size in SIZES {
            for (name, set) in screens() {
                for long in cases(size) {
                    let mut stage = Stage::new(size, set);
                    if *long {
                        worst(&mut stage.app);
                    }
                    let g = Grid::new(&stage.app.layout(size.0, size.1));
                    let least = g.px(sizes::MIN_TOUCH).max(sizes::SCALED_MIN_TOUCH) - 0.6;
                    let all = stage.targets();
                    assert!(
                        all.len() >= 2
                            || ["vehicle", "about"].contains(&name)
                            || name.starts_with("starlink")
                            || name.starts_with("pedal"),
                        "{name}"
                    );
                    for (i, (r, what)) in all.iter().enumerate() {
                        if r.width() < least || r.height() < least {
                            wrong.push(format!("{size:?} {name}: {what} is {:?}", r.size()));
                        }
                        for (other, by) in &all[..i] {
                            let shared = r.intersect(*other);
                            if shared.width() > 1.5 && shared.height() > 1.5 {
                                let shared = shared.size();
                                wrong.push(format!(
                                    "{size:?} {name}: {what} and {by} share {shared:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn every_button_does_something() {
        /// Threads for each size.
        const PARTS: usize = 3;
        // What only shows a state, or has nothing to do right now.
        let idle = [
            "list-up",
            "list-down",
            "\"Contacts\"",
            "\"Recents\"",
            "\"Home\"",
            "\"Library\"",
            "\"+\"",
            "\"Keypad\"",
            // Off until the call is connected; `guard` has its test.
            "\"Add Call\"",
            "(\"tab\", \"Search\")",
            "\"Account\"",
            "\"Phone\"",
            "\"Calls\"",
            "\"Music\"",
            "\"Favorites\"",
            "Spotify library",
            "Spotify player",
            "\"Status\"",
            "\"Security\"",
            "\"Learned from\"",
            // Its picture needs a clock that goes on; `intro` and `startup` have its tests.
            "\"Play it now\"",
            // The view that is there already.
            "\"Overview\"",
            "\"Details\"",
            // The field that has the keyboard, and a password without a character.
            "wifi-name",
            "\"Show\"",
            // What the pedal unit says, and a button that is held; `lock::tests` does that.
            "\"Pedal unit\"",
            "hold-to-lock",
            // Before a digit is typed.
            "pad-delete",
            "pad-done",
            // It is dragged; `music::page_tests` does that.
            "\"grip\"",
        ];
        let dead_on = |size: (u32, u32), part: usize| {
            let mut dead = Vec::new();
            for (name, set) in screens().into_iter().skip(part).step_by(PARTS) {
                if name == "vehicle" || name == "about" {
                    continue;
                }
                let all = Stage::new(size, set).targets();
                let mut rows = std::collections::HashSet::new();
                for (r, what) in all {
                    // Of the many songs and covers of a music page one of each kind does.
                    let kind = what.replace(|c: char| c.is_ascii_digit(), "");
                    if name.starts_with("music") && !rows.insert(kind) {
                        continue;
                    }
                    // The keys have tests of their own.
                    let keys = what.contains("(\"key\"");
                    // The first page of the results has none before it.
                    let pager = name == "video" && what.contains("\"\"") && r.top() > 250.0;
                    // It is out of range there; a test of the page looks at it.
                    let far = name == "network" && what.contains("\"Join\"");
                    // The second tap comes too soon there; `places` has a test.
                    let soon = name == "places to delete" && what.contains("Delete");
                    let holds = what.contains("choice") || pager || far || soon;
                    if keys || holds || idle.iter().any(|i| what.contains(i)) {
                        continue;
                    }
                    let mut stage = Stage::new(size, set);
                    let before = stage.seen();
                    stage.tap(r.center());
                    if stage.seen() == before {
                        dead.push(format!("{size:?} {name}: {what}"));
                    }
                }
            }
            dead
        };
        // Each button needs a screen of its own, so this takes long.
        let dead: Vec<String> = std::thread::scope(|scope| {
            let parts = [SIZES[0], SIZES[1]].map(|size| (0..PARTS).map(move |part| (size, part)));
            let parts: Vec<_> = parts.into_iter().flatten().collect();
            let dead_on = &dead_on;
            let work = parts
                .into_iter()
                .map(|(size, part)| scope.spawn(move || dead_on(size, part)));
            let work: Vec<_> = work.collect();
            work.into_iter()
                .flat_map(|w| w.join().expect("a part"))
                .collect()
        });
        assert!(dead.is_empty(), "{}", dead.join("\n"));
    }

    #[test]
    fn a_screen_on_which_nothing_happens_stays_the_same() {
        for (name, set) in screens() {
            if name.contains("call") {
                continue;
            }
            let mut stage = Stage::new(SIZES[1], set);
            if let Some(track) = &mut stage.app.state.now_playing {
                track.playing = false;
            }
            // The covers come in and the colours fade once.
            for _ in 0..25 {
                stage.draw(vec![]);
            }
            assert!(!stage.app.covers.busy() && !stage.app.photos.busy());
            // A question whether to delete ends by itself after 5 s: it is a new one here.
            let now = stage.app.now_ms();
            let mut wait = 5.0;
            if let Some((_, since)) = &mut stage.app.forgets {
                *since = now;
                wait = 4.0;
            }
            let mut picture = |after: f64| {
                stage.time += after;
                let l = stage.app.layout(1920, 882);
                let shapes = stage.draw(vec![]).into_iter();
                let ours = shapes.filter(|s| s.shape.visual_bounding_rect().right() > l.dock_w);
                ours.map(|s| format!("{:?}", s.shape)).collect::<Vec<_>>()
            };
            let (now, later) = (picture(0.0), picture(wait));
            let other = now.iter().zip(&later).find(|(a, b)| a != b);
            assert!(now == later, "{name}: {other:.400?}");
        }
    }

    /// The words on the screen and the room they take.
    fn placed_words(stage: &mut Stage) -> Vec<(String, Rect)> {
        let shapes = stage.draw(vec![]).into_iter();
        let words = shapes.filter_map(|s| match &s.shape {
            Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        });
        words.collect()
    }

    #[test]
    fn the_name_of_a_contact_ends_before_its_numbers() {
        for (size, low) in [(SIZES[0], true), (SIZES[0], false), (SIZES[1], true)] {
            let mut stage = Stage::new(size, |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Contacts;
            });
            stage.app.contact_filter_open = low;
            stage.app.state.contacts[0].name = LONG.into();
            let more = stage.app.state.contacts[1].numbers.clone();
            stage.app.state.contacts[0].numbers.extend(more);
            stage.app.state.contacts.truncate(3);
            let all = placed_words(&mut stage);
            let place = |what: &dyn Fn(&str) -> bool| {
                let found = all.iter().find(|(text, _)| what(text));
                found.expect("the words").1
            };
            let name = place(&|t| t.starts_with("Dr. W") && t.ends_with('…'));
            let number = place(&|t| t == "2 numbers");
            assert!((name.center().y - number.center().y).abs() < 6.0);
            assert!(name.right() < number.left(), "{name:?} {number:?}");
        }
    }

    #[test]
    fn lists_and_settings_use_the_width_of_the_screen() {
        for size in [SIZES[0], SIZES[1]] {
            // From the last of the rows to the edge of the screen.
            let right = |set: Set, row: &str, many: bool| {
                let mut stage = Stage::new(size, set);
                if many {
                    worst(&mut stage.app);
                }
                let all = stage.targets();
                let rows = all.iter().filter(|(_, what)| what.contains(row));
                let last = rows.map(|(r, _)| r.right()).reduce(f32::max);
                size.0 as f32 - last.expect("a row")
            };
            let contacts: Set = |app| {
                app.open(Screen::Phone);
                app.stack.phone = PhoneTab::Contacts;
            };
            // The strip of letters needs its room. Names of one letter have none.
            assert_eq!(right(contacts, "(\"row\", ", false), 122.0);
            assert_eq!(right(contacts, "(\"row\", ", true), sizes::frame::RIGHT);
            let fuel = right(|app| app.open(Screen::Fuel), "(\"row\", ", false);
            assert!((12.0..=180.0).contains(&fuel), "{fuel}");
            let settings: Set = |app| app.open(Screen::Settings);
            assert_eq!(right(settings, "\"iPhone\"", false), sizes::frame::RIGHT);
        }
    }

    #[test]
    fn a_recent_destination_is_a_row_and_no_chip() {
        for size in [SIZES[0], SIZES[1]] {
            let mut stage = Stage::new(size, |app| {
                let nav = &mut std::sync::Arc::make_mut(&mut app.config).nav;
                nav.home = Some("1 Demo Street".into());
                nav.work = Some("2 Demo Street".into());
                app.open(Screen::Search);
            });
            let recent = stage.app.state.recents[0].label.clone();
            let words = placed_words(&mut stage);
            assert_eq!(words.iter().filter(|w| w.0 == recent).count(), 1);
            for chip in ["Fuel", "Home", "Work"] {
                assert_eq!(words.iter().filter(|w| w.0 == chip).count(), 1);
            }
        }
    }

    #[test]
    fn the_cards_of_the_pairing_page_end_below_their_last_button() {
        for codes in [false, true] {
            let mut stage = Stage::new(SIZES[0], |app| app.open(Screen::Pairing));
            if codes {
                stage
                    .app
                    .send(ShellCommand::Pairing(PairingCommand::StartHttpPairing));
                stage.draw(vec![]);
            }
            let buttons = stage.targets();
            let last = buttons.iter().map(|(r, _)| r.bottom()).fold(0.0, f32::max);
            let cards: Vec<Rect> = stage
                .draw(vec![])
                .iter()
                // Not the curves of the picture behind the page.
                .filter(|s| matches!(s.shape, Shape::Rect(_)))
                .map(|s| s.shape.visual_bounding_rect())
                .filter(|r| (500.0..560.0).contains(&r.width()) && r.height() > 150.0)
                .collect();
            assert_eq!(cards.len(), 2);
            for card in cards {
                assert!(
                    (last..last + 30.0).contains(&card.bottom()),
                    "{card:?} {last}"
                );
            }
        }
    }

    #[test]
    fn the_player_and_the_lists_are_where_the_photos_have_them() {
        for (size, s) in [(SIZES[0], sizes::SMALL), (SIZES[1], sizes::WIDE)] {
            let near = |got: Pos2, x: f32, y: f32, what: &str| {
                let want = egui::pos2(x, y);
                assert!(
                    got.distance(want) < 6.0,
                    "{size:?} {what}: {got:?} {want:?}"
                );
            };
            let mut stage = Stage::new(size, |app| app.open(Screen::NowPlaying));
            let all = stage.targets();
            let centre = |what: &str| {
                let found = all.iter().find(|(_, name)| name.contains(what));
                found
                    .unwrap_or_else(|| panic!("no {what} in {all:?}"))
                    .0
                    .center()
            };
            near(centre("back-circle"), 220.0, 64.0, "back");
            // A word or a round button, at the top right.
            let queue = all.iter().find(|(_, name)| name.contains("queue-page"));
            let queue = queue.expect("the queue").0;
            let round = size.0 as f32 - playing::QUEUE_ROUND_RIGHT;
            assert!(queue.y_range().contains(64.0) && queue.x_range().contains(round));
            for (i, what) in ["previous", "play", "next"].into_iter().enumerate() {
                near(centre(what), s.transport_cx[i], s.transport_cy, what);
            }
            let bar = (s.bar_x[0] + s.bar_x[1]) / 2.0;
            near(centre("seek-bar"), bar, s.bar_cy, "bar");
            let lower: Vec<_> = all.iter().filter(|(_, w)| w.contains("lower")).collect();
            let ends = lower[0].0.union(lower[lower.len() - 1].0);
            near(ends.center(), bar, s.lower_cy, "lower row");

            let mut words = Vec::new();
            for shape in stage.draw(vec![]) {
                if let Shape::Text(text) = &shape.shape {
                    let r = Rect::from_min_size(text.pos, text.galley.size());
                    words.push((text.galley.text().to_owned(), r.center()));
                }
            }
            let track = stage.app.song().cloned().expect("a song");
            let lines = [Some(track.title), track.artist, track.album];
            for (line, cy) in lines.into_iter().flatten().zip(s.text_cy) {
                let found = words.iter().find(|(text, _)| *text == line);
                // The album stands left of the middle, for its chevron.
                let left = if cy == s.text_cy[2] { 20.0 } else { 0.0 };
                near(found.expect("the line").1, s.text_cx - left, cy, &line);
            }

            stage.app.open_music_page(MusicPage::HOME);
            stage.draw(vec![]);
            let all = stage.targets();
            let tile = |n: usize| all.iter().filter(|(_, w)| w.contains("tile")).nth(n);
            for n in 0..4 {
                let at = tile(n).expect("a tile").0.center();
                let x = s.tile_x[n % 2] + s.tile_width / 2.0;
                near(at, x, [193.5, 332.5][n / 2], "tile");
            }
        }
    }

    /// All words beside the side bar.
    fn words(stage: &mut Stage) -> Vec<String> {
        let shapes = stage.draw(vec![]).into_iter();
        let texts = shapes.filter_map(|s| match s.shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn the_artist_and_the_album_of_the_song_lead_to_their_pages() {
        for size in [SIZES[0], SIZES[1]] {
            // From the top: the artist, then the album.
            for (n, kind) in [(0, "artist"), (1, "album")] {
                let mut stage = Stage::new(size, |app| app.open(Screen::NowPlaying));
                let mut links = stage.targets();
                links.retain(|(_, name)| name.contains("\"link\""));
                links.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
                assert_eq!(links.len(), 2, "{links:?}");
                stage.tap(links[n].0.center());
                let spot = format!("{:?}", stage.app.music.spot());
                assert!(spot.contains(kind), "{size:?} {kind}: {spot}");
            }
        }
    }

    #[test]
    fn the_vehicle_page_tells_what_the_car_reports_and_what_is_missing() {
        for size in [SIZES[0], SIZES[1]] {
            let mut stage = Stage::new(size, |app| {
                app.open(Screen::Settings);
                app.stack.open_page(SettingsPage::Vehicle);
            });
            let v = &stage.app.state.vehicle;
            let imperial = stage.app.imperial();
            let told = [
                format::temperature(v.outside_temp_c.expect("warmth").value, imperial),
                format::range(v.range_km.expect("range").value, imperial),
                format::percent(v.fuel_level_pct.expect("fuel").value),
            ];
            let seen = words(&mut stage);
            for value in &told {
                assert!(seen.contains(value), "{value} in {seen:?}");
            }
            let v = &mut stage.app.state.vehicle;
            (v.outside_temp_c, v.range_km, v.fuel_level_pct) = (None, None, None);
            let seen = words(&mut stage);
            let missing = seen.iter().filter(|w| *w == "Not known").count();
            assert_eq!(missing, 3, "{seen:?}");
        }
    }

    #[test]
    fn a_tap_that_stops_a_rolling_list_plays_nothing() {
        let mut stage = Stage::new(SIZES[0], |app| {
            app.open(Screen::NowPlaying);
            app.open_music_page(MusicPage::LIKED);
        });
        let at = |y: f32| egui::pos2(800.0, y);
        let button = |y, pressed| Event::PointerButton {
            pos: at(y),
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        stage.draw(vec![Event::PointerMoved(at(700.0))]);
        stage.draw(vec![button(700.0, true)]);
        for y in [640.0, 560.0, 480.0, 400.0] {
            stage.draw(vec![Event::PointerMoved(at(y))]);
        }
        stage.draw(vec![button(400.0, false), Event::PointerGone]);
        assert!(stage.app.music.rolling());
        let plays = |stage: &Stage| {
            let sent = stage.app.sent.iter();
            sent.filter(|c| matches!(c, ShellCommand::Music(MusicCommand::Play { .. })))
                .count()
        };
        stage.tap(at(500.0));
        assert!(!stage.app.music.rolling());
        assert_eq!(plays(&stage), 0);
        stage.tap(at(500.0));
        assert_eq!(plays(&stage), 1, "the next tap counts");
    }

    #[test]
    fn the_player_keeps_its_ground_until_the_next_cover_is_there() {
        let mut stage = Stage::new(SIZES[1], |app| app.open(Screen::NowPlaying));
        let ground = |stage: &mut Stage| {
            let shapes = stage.draw(vec![]);
            let mut full = shapes.iter().filter_map(|s| match &s.shape {
                Shape::Rect(r) if r.rect.height() > 800.0 && r.rect.left() < 1.0 => {
                    (r.rect.right() > 1_000.0).then_some(r.fill)
                }
                _ => None,
            });
            full.next_back().expect("a ground")
        };
        let next = |stage: &mut Stage, url: Option<&str>| {
            let track = stage.app.state.now_playing.as_mut().expect("a song");
            track.image_url = url.map(str::to_owned);
        };
        // Like a song without a cover from the start.
        let mut bare = Stage::new(SIZES[1], |app| {
            app.state.now_playing.as_mut().expect("a song").image_url = None;
            app.open(Screen::NowPlaying);
        });
        let plain = ground(&mut bare);
        let mut cover = plain;
        for _ in 0..200 {
            cover = ground(&mut stage);
            if cover != plain {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_ne!(cover, plain, "the first cover");
        next(&mut stage, Some("https://example.com/next"));
        assert_eq!(ground(&mut stage), cover, "it is still loading");
        next(&mut stage, None);
        assert_eq!(ground(&mut stage), plain, "a song without a cover");
    }
}
