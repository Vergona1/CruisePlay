//! What of the owner's Google account anybody in the truck can open.
//!
//! The account is signed in for Google Play and for YouTube. Without this, everybody who
//! touches the screen could read its mail and its files. Two things keep it closed, and
//! both ask [`crate::config::AppsConfig::google_account`]: the apps of Android in
//! [`ACCOUNT_APPS`] are switched off (`carlink-apps/src/waydroid/private.rs`), and the
//! browser gets a list of sites from the installer (`deploy/chromium/`).

use serde::{Deserialize, Serialize};

/// `apps.google_account`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoogleAccount {
    /// Mail, files, photos, calendar, contacts and the like stay closed.
    #[default]
    Private,
    /// Everybody in the truck may open them.
    Shared,
}

/// The apps of Android that show what is in the account, or a browser that is signed in to
/// it. The root helper switches off these and no others.
///
/// Not here, because Android or the navigation needs them: Google Play services
/// (`com.google.android.gms`), Google Play (`com.android.vending`), Android's settings and
/// Google Maps. They have an account page of their own.
pub const ACCOUNT_APPS: [&str; 30] = [
    // Mail, also the small edition.
    "com.google.android.gm",
    "com.google.android.gm.lite",
    // Drive, Docs, Sheets, Slides, NotebookLM.
    "com.google.android.apps.docs",
    "com.google.android.apps.docs.editors.docs",
    "com.google.android.apps.docs.editors.sheets",
    "com.google.android.apps.docs.editors.slides",
    "com.google.android.apps.labs.language.tailwind",
    // Photos, Keep, Tasks.
    "com.google.android.apps.photos",
    "com.google.android.keep",
    "com.google.android.apps.tasks",
    // Calendar, and the two of the Android image, which show the same entries.
    "com.google.android.calendar",
    "com.android.calendar",
    "org.lineageos.etar",
    // Contacts, and the phone apps, which list them. There is no telephone in this Android.
    "com.google.android.contacts",
    "com.android.contacts",
    "com.google.android.dialer",
    "com.android.dialer",
    // Chat, the two of Meet, Voice.
    "com.google.android.apps.dynamite",
    "com.google.android.apps.tachyon",
    "com.google.android.apps.meetings",
    "com.google.android.apps.googlevoice",
    // Google One, Wallet.
    "com.google.android.apps.subscriptions.red",
    "com.google.android.apps.walletnfcrel",
    // The Google app, its small edition and Gemini: they answer from the mail, and open
    // websites signed in.
    "com.google.android.googlequicksearchbox",
    "com.google.android.apps.searchlite",
    "com.google.android.apps.bard",
    // Chrome takes the account of Android over by itself. Other browsers do not.
    "com.android.chrome",
    "com.chrome.beta",
    "com.chrome.dev",
    "com.chrome.canary",
];

impl GoogleAccount {
    /// Whether an app of Android may be shown and opened. **The one place where that is
    /// decided.** When there are profiles, the profile in use decides here.
    pub fn may_open(self, package: &str) -> bool {
        self == Self::Shared || !ACCOUNT_APPS.contains(&package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_and_files_are_closed_unless_the_owner_shares_them() {
        assert_eq!(GoogleAccount::default(), GoogleAccount::Private);
        for package in ["com.google.android.gm", "com.google.android.apps.docs"] {
            assert!(!GoogleAccount::Private.may_open(package));
            assert!(GoogleAccount::Shared.may_open(package));
        }
    }

    /// Without one of these Android, Google Play or the navigation would not work.
    #[test]
    fn what_android_needs_is_never_on_the_list() {
        for package in [
            "android",
            "com.android.vending",
            "com.google.android.gms",
            "com.google.android.gsf",
            "com.android.settings",
            "com.android.systemui",
            "com.android.phone",
            "com.android.providers.contacts",
            "com.android.providers.calendar",
            "com.google.android.webview",
            "com.android.webview",
            "com.google.android.apps.maps",
            "com.waze",
            "com.spotify.music",
            "com.google.android.youtube",
            "org.fordpilink.location",
        ] {
            assert!(GoogleAccount::Private.may_open(package), "{package}");
        }
    }
}
