//! Which websites every browser window of ours refuses: `deploy/chromium/carlink-google.json`,
//! a policy file of Chromium that the installer puts in place. It closes all of google.com
//! but what a sign-in passes through, so a service that nobody thought of is closed too.
//! Chromium itself holds to it, also for a redirect and for a frame inside a page.
//!
//! Without the file a link in the YouTube window could lead to the mail: that window is
//! signed in to the owner's account, and has no fence of its own.

use std::path::Path;

use carlink_core::google::GoogleAccount;

/// Where Chromium of Debian and of Raspberry Pi OS looks for it.
const FILE: &str = "/etc/chromium/policies/managed/carlink-google.json";

/// Says in the log when the setting and the file do not fit. This program may not write
/// the file.
pub(crate) fn check(account: GoogleAccount) {
    if cfg!(target_os = "linux")
        && let Some(what) = trouble(account, Path::new(FILE).exists())
    {
        tracing::warn!("{what}. Run: sudo bash deploy/install.sh --steps browser");
    }
}

fn trouble(account: GoogleAccount, there: bool) -> Option<&'static str> {
    match (account, there) {
        (GoogleAccount::Private, false) => {
            Some("the browser can open the mail and the files of the Google account")
        }
        (GoogleAccount::Shared, true) => Some("the browser still keeps the Google account closed"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use carlink_core::config::Config;
    use serde_json::Value;
    use url::Url;

    use super::*;

    const POLICY: &str = include_str!("../../../deploy/chromium/carlink-google.json");

    /// What Chromium documents for an entry without a scheme: the longest host that fits
    /// counts, then the longest path, and of two that are equal the allowed one. A host
    /// covers what is below it.
    fn blocked(address: &str) -> bool {
        let policy: Value = serde_json::from_str(POLICY).unwrap();
        let url = Url::parse(address).unwrap();
        let host = url.host_str().unwrap();
        let mut best = None;
        for (name, allows) in [("URLBlocklist", false), ("URLAllowlist", true)] {
            for entry in policy[name].as_array().unwrap() {
                let entry = entry.as_str().unwrap();
                let (site, path) = entry
                    .find('/')
                    .map_or((entry, ""), |slash| entry.split_at(slash));
                let below = host.strip_suffix(site);
                let fits = below.is_some_and(|b| b.is_empty() || b.ends_with('.'));
                if fits && url.path().starts_with(path) {
                    best = best.max(Some((site.len(), path.len(), allows)));
                }
            }
        }
        best.is_some_and(|(_, _, allows)| !allows)
    }

    #[test]
    fn what_is_private_in_the_account_is_closed() {
        for address in [
            "https://mail.google.com/mail/u/0/",
            "https://gmail.com/",
            "https://www.gmail.com/",
            "https://googlemail.com/",
            "https://drive.google.com/drive/my-drive",
            "https://drive.usercontent.google.com/download?id=1",
            "https://docs.google.com/document/u/0/",
            "https://sheets.google.com/",
            "https://slides.google.com/",
            "https://photos.google.com/",
            "https://calendar.google.com/",
            "https://contacts.google.com/",
            "https://keep.google.com/",
            "https://tasks.google.com/",
            "https://chat.google.com/",
            "https://meet.google.com/",
            "https://voice.google.com/",
            "https://groups.google.com/",
            "https://passwords.google.com/",
            "https://takeout.google.com/",
            "https://myactivity.google.com/",
            "https://myaccount.google.com/",
            "https://one.google.com/",
            "https://wallet.google.com/",
            "https://payments.google.com/",
            "https://pay.google.com/gp/w/u/0/home",
            "https://gemini.google.com/app",
            "https://notebooklm.google.com/",
            "https://script.google.com/",
            // Its menu leads to all of them, and Maps knows the places of the owner.
            "https://www.google.com/",
            "https://www.google.com/maps/timeline",
            "https://google.com/search?q=mail",
            "http://mail.google.com/",
        ] {
            assert!(blocked(address), "{address}");
        }
    }

    #[test]
    fn youtube_and_every_sign_in_still_work() {
        let cfg = Config::default();
        let hosts = cfg.apps.youtube.allowed_hosts.iter().map(String::as_str);
        for host in hosts.chain(crate::signin::SIGN_IN_HOSTS) {
            assert!(!blocked(&format!("https://{host}/")), "{host}");
        }
        for address in [
            cfg.apps.youtube.home_url.as_str(),
            cfg.apps.starlink.account_url.as_str(),
            "https://accounts.google.com/v3/signin/identifier?continue=x",
            "https://accounts.youtube.com/accounts/SetSID",
            "https://consent.youtube.com/m",
            "https://consent.google.com/ml",
            // After a sign-in, and the question whether somebody is a robot.
            "https://gds.google.com/web/landing",
            "https://www.google.com/recaptcha/enterprise/anchor",
            "https://www.google.com/sorry/index",
            // Starlink's payments.
            "https://js.stripe.com/v3/",
            "https://pay.google.com/gp/p/ui/payframe",
            "https://www.paypal.com/checkoutnow",
            // Not Google.
            "https://notgoogle.com/",
            "https://google.com.example/",
        ] {
            assert!(!blocked(address), "{address}");
        }
    }

    #[test]
    fn the_log_says_when_setting_and_file_do_not_fit() {
        use GoogleAccount::{Private, Shared};
        assert!(trouble(Private, true).is_none() && trouble(Shared, false).is_none());
        assert!(trouble(Private, false).is_some() && trouble(Shared, true).is_some());
    }
}
