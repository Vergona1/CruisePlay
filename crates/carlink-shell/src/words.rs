//! What the driver reads when something failed: what did not work, and what helps.
//! The reason as the services put it is for the log.

use carlink_core::ServiceError;

/// Said of a command whose name says nothing of what was wanted.
const DID_NOT_WORK: &str = "That did not work";

/// Reasons that the driver can do something about, by a word in them, and how that is
/// said. The first one counts.
const HELP: [(&str, &str); 40] = [
    ("no internet", "There is no internet"),
    ("no phone", "Connect your iPhone first"),
    ("premium", "It needs Spotify Premium"),
    ("not signed in", "Sign in to Spotify in Settings"),
    ("client id", "See the setup page for Spotify"),
    ("still busy", "Try again soon"),
    ("asks to wait", "Try again soon"),
    ("still connecting", "Spotify is still connecting"),
    ("pick the car", "Pick the car in Spotify on your phone"),
    ("is not online", "Pick the car in Spotify on your phone"),
    ("spotify is not connected", "Spotify is not connected"),
    ("from the next song on", "It works from the next song on"),
    ("still being read", "Your liked songs are still loading"),
    ("liked songs first", "Open your liked songs first"),
    ("did not take the music", "The other device did not answer"),
    ("volume knob", "Use the volume knob of the car"),
    ("sign in again", "Sign in to Spotify in Settings"),
    ("second spotify sign-in", "See the setup page for Spotify"),
    ("did not answer", "Spotify did not answer"),
    ("starting", "It is still getting ready"),
    ("booting", "It is still getting ready"),
    ("did not start", "Try again soon"),
    ("turned off", "It is turned off"),
    ("disabled", "It is turned off"),
    ("while moving", "Not while driving"),
    ("not installed", "It is not installed"),
    ("nothing is playing", "Nothing is playing"),
    ("nothing to continue", "Pick some music first"),
    ("not a phone number", "That is no phone number"),
    ("already in progress", "There is a call already"),
    ("hold or swap", "Use your iPhone for that"),
    ("phone refused", "Your iPhone refused"),
    ("not heard here", "Mute it on your iPhone"),
    ("not opened call audio", "Choose the car on your iPhone"),
    ("not list its call", "Use your iPhone for that"),
    ("already ended", "The call is over"),
    ("no connected call", "The call is over"),
    ("no incoming call", "The call is over"),
    ("no waiting call", "The call is over"),
    ("text field first", "Tap a text field first"),
];

/// Starts of reasons that the music player writes for the driver. They are said as they
/// are; those that begin with [`REFUSED`] say all of it.
const SAID: [&str; 15] = [
    REFUSED,
    "Spotify found ",
    "It is already in this playlist",
    "This playlist ",
    "This player cannot ",
    "That song is not ",
    "That device cannot ",
    "There are no songs ",
    "There is no radio ",
    "There are no words ",
    "Only songs",
    "Spotify has no ",
    "The music plays on another device",
    "Spotify plays on another device",
    NO_PREMIUM,
];

/// The service does not let this player do something.
const REFUSED: &str = "Spotify does not ";

/// Nothing plays from this account. What helps comes after it, for a page.
const NO_PREMIUM: &str = "This Spotify account has no Premium";

/// The driver wanted something else before it was done: there is nothing to say of it.
pub fn is_out_of_date(error: &ServiceError) -> bool {
    error.message().contains("Something else was wanted")
}

/// Another app was wanted before this one was there: it did not fail.
pub(crate) fn is_overtaken(error: &ServiceError) -> bool {
    error.message().contains("chosen meanwhile")
}

/// What helps when an app did not open, unless that is just another try.
pub(crate) fn why_not_open(error: &ServiceError) -> Option<String> {
    Some(reason(error)).filter(|why| !why.starts_with("Try again"))
}

/// What the driver reads when a command failed. The daemon puts what was tried in
/// front of the reason, with a colon between them.
pub fn failure(error: &ServiceError) -> String {
    let message = error.message();
    let (tried, reason) = match message.split_once(": ") {
        Some((tried, reason)) if says_what(tried) => (tried, reason),
        _ => (DID_NOT_WORK, message),
    };
    if reason.starts_with(NO_PREMIUM) {
        return format!("{tried}. {NO_PREMIUM}");
    }
    if SAID.iter().any(|start| reason.starts_with(start)) {
        return match reason.starts_with(REFUSED) {
            true => reason.to_owned(),
            false => format!("{tried}. {}", with_stops(reason)),
        };
    }
    format!("{tried}. {}", help(error, reason))
}

/// Why something did not come, where the page around it says what it was.
pub(crate) fn reason(error: &ServiceError) -> String {
    let message = error.message();
    let reason = match message.split_once(": ") {
        Some((tried, reason)) if says_what(tried) => reason,
        _ => message,
    };
    if SAID.iter().any(|start| reason.starts_with(start)) {
        return with_stops(reason);
    }
    help(error, reason).to_owned()
}

/// The second half of a reason as a sentence of its own.
fn with_stops(reason: &str) -> String {
    let Some((first, second)) = reason.split_once(": ") else {
        return reason.to_owned();
    };
    let mut chars = second.chars();
    let start = chars.next().map(|c| c.to_uppercase().to_string());
    format!("{first}. {}{}", start.unwrap_or_default(), chars.as_str())
}

fn says_what(tried: &str) -> bool {
    ["Could not ", "Pairing ", "Setting ", DID_NOT_WORK]
        .iter()
        .any(|start| tried.starts_with(start))
}

fn help(error: &ServiceError, reason: &str) -> &'static str {
    let reason = reason.to_lowercase();
    let known = HELP.iter().find(|(word, _)| reason.contains(word));
    match (known, error) {
        (Some((_, help)), _) => help,
        (None, ServiceError::NotSupported(_)) => "It is not possible here",
        (None, ServiceError::NotFound(_)) => "It was not found",
        _ => "Try again",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_says_what_did_not_work_and_what_helps() {
        for (error, words) in [
            (
                ServiceError::timeout("Could not open the app: Android is still starting"),
                "Could not open the app. It is still getting ready",
            ),
            (
                ServiceError::unavailable("Could not place the call: no phone connected"),
                "Could not place the call. Connect your iPhone first",
            ),
            (
                ServiceError::denied("Could not play the music: Premium needed"),
                "Could not play the music. It needs Spotify Premium",
            ),
            (
                ServiceError::denied(
                    "Could not move the sound of the call: the phone has not opened call audio yet",
                ),
                "Could not move the sound of the call. Choose the car on your iPhone",
            ),
            (
                ServiceError::not_supported("Could not switch between the calls: n/a"),
                "Could not switch between the calls. It is not possible here",
            ),
            (
                ServiceError::invalid("Setting not saved: wrong value for shell.theme"),
                "Setting not saved. Try again",
            ),
            (
                ServiceError::denied(
                    "Could not change your library: Spotify does not let this player save albums",
                ),
                "Spotify does not let this player save albums",
            ),
            (
                ServiceError::not_supported(
                    "Could not control the music: The music plays on another device: do that there",
                ),
                "Could not control the music. The music plays on another device. Do that there",
            ),
            (
                ServiceError::invalid(
                    "Could not add to the playlist: It is already in this playlist",
                ),
                "Could not add to the playlist. It is already in this playlist",
            ),
            (
                ServiceError::timeout("Could not play the music: Spotify did not answer in time"),
                "Could not play the music. Spotify did not answer",
            ),
            (
                ServiceError::backend("obexd: org.bluez.Error.Failed"),
                "That did not work. Try again",
            ),
        ] {
            assert_eq!(failure(&error), words);
        }
    }

    /// The sentences that the player in `carlink-apps` writes for the driver.
    #[test]
    fn a_reason_of_the_player_says_more_than_to_try_again() {
        for (reason, words) in [
            (
                "Spotify is not connected: pick the car in the Spotify app on your phone",
                "Pick the car in Spotify on your phone",
            ),
            ("Spotify is not connected", "Spotify is not connected"),
            (
                "Spotify is still connecting: try again in a moment",
                "Spotify is still connecting",
            ),
            (
                "Spotify can do that from the next song on",
                "It works from the next song on",
            ),
            (
                "Your liked songs are still being read, try again in a minute",
                "Your liked songs are still loading",
            ),
            (
                "The other device did not take the music",
                "The other device did not answer",
            ),
            (
                "Spotify always plays at full volume: use the volume knob of the car",
                "Use the volume knob of the car",
            ),
            (
                "Spotify refused the saved login; sign in again",
                "Sign in to Spotify in Settings",
            ),
            (
                "Spotify plays on another device: restart it there",
                "Spotify plays on another device. Restart it there",
            ),
            (
                "This Spotify account has no Premium",
                "This Spotify account has no Premium",
            ),
            (
                "Only songs, episodes and albums can be added",
                "Only songs, episodes and albums can be added",
            ),
            (
                "That needs the second Spotify sign-in: see the setup page",
                "See the setup page for Spotify",
            ),
            (
                "No internet, and nothing more is loaded",
                "There is no internet",
            ),
            ("Spotify asks to wait a moment", "Try again soon"),
            ("Spotify did not answer in time", "Spotify did not answer"),
            // Here it helps.
            ("The music did not come over: try it again", "Try again"),
            ("Spotify could not start that", "Try again"),
            ("Spotify did not start that", "Try again soon"),
        ] {
            let error = ServiceError::unavailable(format!("Could not control the music: {reason}"));
            assert!(!is_out_of_date(&error));
            assert_eq!(
                failure(&error),
                format!("Could not control the music. {words}")
            );
        }
        // A page has the room for what helps.
        let page = "This Spotify account has no Premium. Once it has, tap play. Or sign in with another account in Settings";
        assert_eq!(reason(&ServiceError::denied(page)), page);
        let toast = failure(&ServiceError::denied(format!("Could not add it: {page}")));
        assert_eq!(
            toast,
            "Could not add it. This Spotify account has no Premium"
        );
        let error = "Could not play the music: Something else was wanted meanwhile";
        assert!(is_out_of_date(&ServiceError::unavailable(error)));
    }

    #[test]
    fn nothing_of_the_machinery_reaches_the_driver() {
        for reason in [
            "the helper app in Android is not connected",
            "Spotify answered 502",
            "waydroid: broken pipe",
            "bluetoothd was restarted",
            "browser session missing",
        ] {
            let error = ServiceError::unavailable(format!("Could not open the app: {reason}"));
            assert_eq!(failure(&error), "Could not open the app. Try again");
        }
    }
}
