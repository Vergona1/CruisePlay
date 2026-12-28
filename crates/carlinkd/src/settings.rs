//! Settings the driver changes on the car screen.
//!
//! The configuration file belongs to the owner and is never rewritten. What
//! the Settings screen changes goes to `<data_dir>/settings.json` and is laid
//! over the file at every start. A change counts at once for whoever reads it
//! through [`Settings::watch`] or [`Settings::current`]: the car screen, the
//! assistant and the phone page.
//!
//! The name to greet lies in `<data_dir>/greet_name.json`: the guard of the files keeps older
//! copies of the settings, and of this one only the newest, so that a removed name is gone.
//! Only we can read either file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use carlink_core::config::{CurrentConfig, Units};
use carlink_core::{Config, HomeLayout, ServiceError, ServiceResult, SoundSettings};
use serde_json::Value;
use tokio::sync::watch;

/// The next Short comes by itself. The driver changes it on the page of YouTube as well.
pub const SHORTS_AUTOPLAY: &str = "apps.youtube.shorts_autoplay";

/// How the built-in player is to sound. It counts from the next start of the player.
pub const SPOTIFY_SOUND: [&str; 3] = [
    "apps.spotify.bitrate_kbps",
    "apps.spotify.same_loudness",
    "apps.spotify.similar_songs",
];

/// The name the start intro greets. It is saved here, sent to the car screen, and goes
/// nowhere else: no log, no error text, no answer of the setup page.
pub const GREET_NAME: &str = "shell.greet_name";

/// The next turn on the car's own displays. A tap on this switch also tries again
/// after [`crate::directions`] has stopped them.
pub const CAR_DIRECTIONS: &str = "iap2.guidance";

/// Connect to the pedal unit. [`crate::pedal`] switches it with the first and the last unit.
pub const PEDAL_ENABLED: &str = "pedal.enabled";

type Saved = BTreeMap<String, Value>;

/// Where a setting is kept.
fn path_of(cfg: &Config, key: &str) -> PathBuf {
    let file = match key {
        GREET_NAME => "greet_name.json",
        _ => "settings.json",
    };
    cfg.general.data_dir.join(file)
}

fn typed<T: serde::de::DeserializeOwned>(key: &str, value: &Value) -> ServiceResult<T> {
    serde_json::from_value(value.clone())
        .map_err(|_| ServiceError::invalid(format!("wrong value for {key}")))
}

/// Changes one key. Only the settings of the Settings screen are accepted.
fn apply(cfg: &mut Config, key: &str, value: &Value) -> ServiceResult<()> {
    match key {
        "safety.allow_video_in_motion" => cfg.safety.allow_video_in_motion = typed(key, value)?,
        "safety.allow_keyboard_in_motion" => {
            cfg.safety.allow_keyboard_in_motion = typed(key, value)?;
        }
        "general.pick_up" => cfg.general.pick_up = typed(key, value)?,
        "general.play_at_start" => cfg.general.play_at_start = typed(key, value)?,
        "nav.suggest_places" => cfg.nav.suggest_places = typed(key, value)?,
        "nav.look_up_streets" => cfg.nav.look_up_streets = typed(key, value)?,
        "general.units" => cfg.general.units = typed::<Units>(key, value)?,
        CAR_DIRECTIONS => cfg.iap2.guidance = typed(key, value)?,
        SHORTS_AUTOPLAY => cfg.apps.youtube.shorts_autoplay = typed(key, value)?,
        "apps.spotify.bitrate_kbps" => {
            let kbps: u32 = typed(key, value)?;
            if !SoundSettings::QUALITIES.contains(&kbps) {
                return Err(ServiceError::invalid(format!("wrong value for {key}")));
            }
            cfg.apps.spotify.bitrate_kbps = kbps;
        }
        "apps.spotify.same_loudness" => cfg.apps.spotify.same_loudness = typed(key, value)?,
        "apps.spotify.similar_songs" => cfg.apps.spotify.similar_songs = typed(key, value)?,
        "nav.default_app" => cfg.nav.default_app = typed(key, value)?,
        "phone.bluetooth" => cfg.phone.bluetooth = typed(key, value)?,
        "phone.bluetooth_with_car" => cfg.phone.bluetooth_with_car = typed(key, value)?,
        "phone.auto_connect" => cfg.phone.auto_connect = typed(key, value)?,
        "phone.play_audio" => cfg.phone.play_audio = typed(key, value)?,
        "phone.to_spotify" => cfg.phone.to_spotify = typed(key, value)?,
        PEDAL_ENABLED => cfg.pedal.enabled = typed(key, value)?,
        "shell.theme" => cfg.shell.theme = typed(key, value)?,
        "shell.app_size_pct" => cfg.shell.app_size_pct = typed::<u16>(key, value)?.clamp(50, 200),
        "shell.map_quality" => cfg.shell.map_quality = typed(key, value)?,
        "shell.reduce_motion" => cfg.shell.reduce_motion = typed(key, value)?,
        "shell.intro" => cfg.shell.intro = typed(key, value)?,
        GREET_NAME => cfg.shell.greet_name = typed(key, value)?,
        "shell.home" => cfg.shell.home = typed::<HomeLayout>(key, value)?.tidy(),
        _ => return Err(ServiceError::invalid("this setting cannot be changed here")),
    }
    Ok(())
}

/// Lays the saved settings over `cfg` and returns them, and whether the file
/// was damaged. A file or a value that cannot be used is skipped with a warning.
pub fn overlay(cfg: &mut Config) -> (Saved, bool) {
    let (mut saved, damaged) = read(&path_of(cfg, ""));
    // Without the name nobody is greeted: no reason to tell the driver.
    saved.extend(read(&path_of(cfg, GREET_NAME)).0);
    let saved = saved
        .into_iter()
        .filter(|(key, value)| match apply(cfg, key, value) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(key, error = %e, "ignored a saved setting");
                false
            }
        })
        .collect();
    (saved, damaged)
}

/// What a file holds, and whether it is damaged.
fn read(path: &Path) -> (Saved, bool) {
    match carlink_core::fsutil::read_optional(path) {
        Ok(None) => (Saved::new(), false),
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(saved) => (saved, false),
            Err(e) => {
                // Its text may quote what is there.
                let (path, line) = (path.display(), e.line());
                tracing::warn!(%path, line, "saved settings are damaged; using the configuration");
                (Saved::new(), true)
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "saved settings not readable; using the configuration");
            (Saved::new(), true)
        }
    }
}

/// The settings as they are now.
pub struct Settings {
    current: watch::Sender<Arc<Config>>,
    saved: Mutex<Saved>,
    /// One writer at a time, so an older state never replaces a newer one.
    writing: tokio::sync::Mutex<()>,
}

impl Settings {
    /// `saved` is what [`overlay`] returned for `cfg`.
    pub fn new(cfg: Arc<Config>, saved: Saved) -> Self {
        Self {
            current: watch::Sender::new(cfg),
            saved: Mutex::new(saved),
            writing: tokio::sync::Mutex::new(()),
        }
    }

    /// The configuration with every change so far.
    pub fn current(&self) -> Arc<Config> {
        self.current.borrow().clone()
    }

    /// The same for a service that keeps running.
    pub fn watch(&self) -> CurrentConfig {
        self.current.subscribe().into()
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies and saves a change. A change that cannot be saved still holds
    /// until the daemon stops, and the error says so.
    pub async fn set(&self, key: &str, value: Value) -> ServiceResult<()> {
        {
            let mut saved = self.lock();
            let mut cfg = Config::clone(&self.current());
            apply(&mut cfg, key, &value)?;
            // Kept as it is shown: without what nobody sees.
            let value = match key {
                GREET_NAME => cfg.shell.greet_name.expose().into(),
                _ => value,
            };
            self.current.send_replace(Arc::new(cfg));
            saved.insert(key.to_owned(), value);
        }
        let _one = self.writing.lock().await;
        let path = path_of(&self.current(), key);
        // Only what belongs into this file.
        let mut saved = self.lock().clone();
        saved.retain(|other, _| (other == GREET_NAME) == (key == GREET_NAME));
        let written = tokio::task::spawn_blocking(move || {
            let text = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
            carlink_core::fsutil::write_atomic_private(&path, &text).map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        written.map_err(|e| {
            tracing::warn!(key, error = %e, "setting not saved");
            ServiceError::Backend("the change is lost at the next start".into())
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use carlink_core::NavApp;
    use serde_json::json;

    fn config(dir: &std::path::Path) -> Config {
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.to_path_buf();
        cfg
    }

    #[tokio::test]
    async fn the_switch_for_the_cars_displays_goes_before_the_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(config(dir.path()).iap2.guidance, "on by default");
        let mut file = config(dir.path());
        file.iap2.guidance = false;
        let settings = Settings::new(Arc::new(file.clone()), Saved::new());
        settings.set(CAR_DIRECTIONS, true.into()).await.unwrap();
        assert!(settings.current().iap2.guidance);
        overlay(&mut file);
        assert!(file.iap2.guidance, "also after a restart");
    }

    #[tokio::test]
    async fn a_change_holds_now_and_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::new(Arc::new(config(dir.path())), Saved::new());
        let service = settings.watch();
        settings
            .set("nav.default_app", json!("google_maps"))
            .await
            .unwrap();
        settings
            .set("safety.allow_video_in_motion", json!(false))
            .await
            .unwrap();
        assert_eq!(settings.current().nav.default_app, NavApp::GoogleMaps);
        assert_eq!(service.get().nav.default_app, NavApp::GoogleMaps);

        let home = HomeLayout {
            pins: vec![carlink_core::AppId::Waze],
            ..HomeLayout::default()
        };
        settings.set("shell.home", json!(home)).await.unwrap();
        settings.set(SHORTS_AUTOPLAY, json!(true)).await.unwrap();

        let mut next = config(dir.path());
        assert_eq!(overlay(&mut next).0.len(), 4);
        assert!(next.apps.youtube.shorts_autoplay);
        assert_eq!(next.shell.home, home);
        assert_eq!(next.nav.default_app, NavApp::GoogleMaps);
        assert!(!next.safety.allow_video_in_motion);
    }

    #[tokio::test]
    async fn the_sound_of_spotify_takes_only_what_the_player_has() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::new(Arc::new(config(dir.path())), Saved::new());
        let [quality, loudness, similar] = SPOTIFY_SOUND;
        settings.set(quality, json!(160)).await.unwrap();
        settings.set(loudness, json!(true)).await.unwrap();
        settings.set(similar, json!(false)).await.unwrap();
        assert!(settings.set(quality, json!(128)).await.is_err());
        let wanted = SoundSettings {
            quality_kbps: 160,
            same_loudness: true,
            similar_songs: Some(false),
        };
        assert_eq!(settings.current().apps.spotify.sound(), wanted);
        // The account decides again.
        settings.set(similar, json!(null)).await.unwrap();
        let mut next = config(dir.path());
        overlay(&mut next);
        assert_eq!(next.apps.spotify.sound().similar_songs, None);
        assert_eq!(next.apps.spotify.bitrate_kbps, 160);
    }

    #[tokio::test]
    async fn a_name_is_kept_clean_and_an_error_does_not_tell_it() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::new(Arc::new(config(dir.path())), Saved::new());
        let typed = json!("  Al\u{200b}ex \n");
        settings.set(GREET_NAME, typed).await.unwrap();
        settings.set("shell.intro", json!(false)).await.unwrap();
        assert_eq!(settings.current().shell.greet_name.expose(), "Alex");
        let read = |key| std::fs::read_to_string(path_of(&settings.current(), key)).unwrap();
        assert!(
            read(GREET_NAME).contains("\"Alex\""),
            "without what nobody sees"
        );
        assert!(
            !read("shell.intro").contains("greet_name"),
            "in its own file only"
        );
        let mut next = config(dir.path());
        overlay(&mut next);
        assert_eq!(next.shell.greet_name.expose(), "Alex");
        assert!(!next.shell.intro);
        let err = settings.set(GREET_NAME, json!(["Alex"])).await.unwrap_err();
        assert!(!format!("{err} {err:?}").contains("Alex"));
        assert!(!format!("{:?}", settings.current()).contains("Alex"));
        settings.set(GREET_NAME, json!("")).await.unwrap();
        assert!(settings.current().shell.greet_name.is_empty());
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("Alex"), "removed is gone");
        }
        // Also when the configuration file has one.
        let mut next = config(dir.path());
        next.shell.greet_name = carlink_core::GreetName::new("Alex");
        assert_eq!(overlay(&mut next).0.len(), 2);
        assert!(next.shell.greet_name.is_empty() && !next.shell.intro);
        // A damaged name costs no other setting.
        std::fs::write(path_of(&next, GREET_NAME), "\"Alex").unwrap();
        let mut next = config(dir.path());
        assert!(!overlay(&mut next).1);
        assert!(next.shell.greet_name.is_empty() && !next.shell.intro);
    }

    #[test]
    fn damaged_settings_put_no_limit_on_a_car_that_moves() {
        use carlink_core::MotionState::{Moving, Unknown};
        let dir = tempfile::tempdir().unwrap();
        for saved in [
            "{}",
            r#"{"safety.allow_video_in_motion":null,"safety.allow_keyboard_in_motion":"no"}"#,
        ] {
            let mut cfg = config(dir.path());
            std::fs::write(path_of(&cfg, ""), saved).unwrap();
            assert!(overlay(&mut cfg).0.is_empty());
            for motion in [Moving, Unknown] {
                assert!(cfg.safety.video_allowed(motion));
                assert!(cfg.safety.keyboard_allowed(motion));
            }
        }
    }

    #[test]
    fn it_is_dark_until_the_owner_chooses_another_look() {
        use carlink_core::config::ThemeMode;
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        overlay(&mut cfg);
        assert_eq!(cfg.shell.theme, ThemeMode::Dark);
        for (saved, theme) in [("auto", ThemeMode::Auto), ("light", ThemeMode::Light)] {
            let mut cfg = config(dir.path());
            let text = json!({ "shell.theme": saved }).to_string();
            std::fs::write(path_of(&cfg, ""), text).unwrap();
            overlay(&mut cfg);
            assert_eq!(cfg.shell.theme, theme);
        }
    }

    #[test]
    fn the_side_bar_of_an_older_version_becomes_the_usual_four() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        std::fs::write(
            path_of(&cfg, ""),
            r#"{"shell.home":{"order":[{"app":"phone"},{"app":"later"}],
                "pins":[{"app":"assistant"}],"hidden":[]}}"#,
        )
        .unwrap();
        assert_eq!(overlay(&mut cfg).0.len(), 1);
        assert_eq!(cfg.shell.home.order, [carlink_core::AppId::Phone]);
        assert_eq!(cfg.shell.home.pins, HomeLayout::default().pins);
    }

    #[tokio::test]
    async fn other_keys_and_wrong_values_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::new(Arc::new(config(dir.path())), Saved::new());
        for (key, value) in [
            ("assistant.base_url", json!("https://example.com")),
            ("shell.command", json!("/bin/sh")),
            ("general.units", json!("furlongs")),
            ("shell.map_quality", json!("best")),
            ("safety.allow_video_in_motion", json!("yes")),
        ] {
            let err = settings.set(key, value).await.unwrap_err();
            assert_eq!(err.kind(), "invalid_argument", "{key}");
        }
        assert!(!path_of(&settings.current(), "").exists());
    }

    #[test]
    fn a_damaged_file_leaves_the_configuration_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(dir.path());
        assert_eq!(overlay(&mut cfg), (Saved::new(), false), "no file is fine");
        for junk in ["", "{ not json", "[]", "\0\0\0\0"] {
            std::fs::write(path_of(&cfg, ""), junk).unwrap();
            assert_eq!(overlay(&mut cfg), (Saved::new(), true));
        }
        assert_eq!(cfg.general.units, Units::Imperial);
        std::fs::write(
            path_of(&cfg, ""),
            r#"{"general.units":"metric","shell.command":"x"}"#,
        )
        .unwrap();
        assert_eq!(overlay(&mut cfg).0.len(), 1);
        assert_eq!(cfg.general.units, Units::Metric);
    }
}
