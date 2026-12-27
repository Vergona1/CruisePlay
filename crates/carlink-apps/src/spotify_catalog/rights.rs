//! Whether Spotify offers a song or an episode to this account, by the same rules as
//! librespot's player. Only what is certain counts: a song that looks gone and plays is worse
//! than one that says so when it is tapped.

use librespot_protocol::metadata as wire;

/// Before this (Unix seconds, the year 2026) the clock was not set yet and tells nothing.
const CLOCK_SET: u64 = 1_767_225_600;

/// For whom and when it is asked.
#[derive(Debug, Clone)]
pub(super) struct Rights {
    /// Two letters; empty while it is not known.
    pub(super) country: String,
    /// What the account pays for, as Spotify names it.
    pub(super) catalogue: String,
    pub(super) unix_s: u64,
}

impl Rights {
    pub(super) fn track(&self, t: &wire::Track) -> bool {
        let gone = |t: &wire::Track| {
            let live = u64::try_from(t.earliest_live_timestamp()).unwrap_or(0);
            self.restricted(&t.restriction)
                || self.later(&t.availability)
                || (self.unix_s > CLOCK_SET && live > self.unix_s)
        };
        // The player takes another release of it by itself.
        gone(t) && t.alternative.iter().all(gone)
    }

    pub(super) fn episode(&self, e: &wire::Episode) -> bool {
        self.restricted(&e.restriction) || self.later(&e.availability)
    }

    fn restricted(&self, all: &[wire::Restriction]) -> bool {
        if self.country.len() != 2 {
            return false;
        }
        let has = |codes: &str| {
            let mut codes = codes.as_bytes().chunks(2);
            codes.any(|code| code == self.country.as_bytes())
        };
        let mine = all
            .iter()
            .filter(|r| r.catalogue_str.contains(&self.catalogue));
        mine.into_iter().any(|r| {
            (r.has_countries_allowed() && !has(r.countries_allowed()))
                || (r.has_countries_forbidden() && has(r.countries_forbidden()))
        })
    }

    /// It comes out on another day.
    fn later(&self, all: &[wire::Availability]) -> bool {
        let later = |a: &wire::Availability| {
            let day = &a.start;
            day.is_some() && days(day.year(), day.month(), day.day()) > self.unix_s / 86_400
        };
        self.unix_s > CLOCK_SET && !all.is_empty() && all.iter().all(later)
    }
}

/// Days since 1970; 0 for no date.
fn days(year: i32, month: i32, day: i32) -> u64 {
    if year < 1970 {
        return 0;
    }
    let (month, day) = (month.clamp(1, 12), day.clamp(1, 31));
    // The year begins with March here: the leap day is its last one.
    let year = i64::from(year) - i64::from(month <= 2);
    let of_year = (153 * i64::from((month + 9) % 12) + 2) / 5 + i64::from(day) - 1;
    let all = 365 * year + year / 4 - year / 100 + year / 400 + of_year - 719_468;
    u64::try_from(all).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rights(country: &str) -> Rights {
        Rights {
            country: country.into(),
            catalogue: "premium".into(),
            unix_s: 1_780_000_000,
        }
    }

    fn only(allowed: Option<&str>, forbidden: Option<&str>) -> wire::Restriction {
        let mut only = wire::Restriction::new();
        only.catalogue_str.push("premium".into());
        if let Some(codes) = allowed {
            only.set_countries_allowed(codes.into());
        }
        if let Some(codes) = forbidden {
            only.set_countries_forbidden(codes.into());
        }
        only
    }

    #[test]
    fn a_song_is_only_gone_when_that_is_certain() {
        let song = |restriction: Vec<wire::Restriction>| {
            let mut song = wire::Track::new();
            song.restriction = restriction;
            song
        };
        let here = rights("US");
        assert!(!here.track(&song(vec![])));
        assert!(!here.track(&song(vec![only(Some("CAUS"), None)])));
        assert!(here.track(&song(vec![only(Some("CADE"), None)])));
        // "AUSE" has the letters of US, but not as a country.
        assert!(here.track(&song(vec![only(Some("AUSE"), None)])));
        assert!(here.track(&song(vec![only(Some(""), None)])));
        assert!(here.track(&song(vec![only(None, Some("DEUS"))])));
        assert!(!rights("").track(&song(vec![only(Some("DE"), None)])));
        let mut free = only(Some("DE"), None);
        free.catalogue_str = vec!["free".into()];
        assert!(!here.track(&song(vec![free])));

        // Another release that can be played is played.
        let mut old = song(vec![only(Some("DE"), None)]);
        old.alternative.push(song(vec![]));
        assert!(!here.track(&old));
        old.alternative = vec![song(vec![only(Some("DE"), None)])];
        assert!(here.track(&old));
    }

    #[test]
    fn a_song_of_another_day_is_not_there_yet() {
        assert_eq!((days(1970, 1, 1), days(2000, 3, 1)), (0, 11_017));
        assert_eq!(days(2026, 5, 28), 1_780_000_000 / 86_400);
        let mut start = wire::Date::new();
        start.set_year(2027);
        let mut day = wire::Availability::new();
        day.start = Some(start).into();
        let mut song = wire::Track::new();
        song.availability.push(day);
        let mut now = rights("US");
        assert!(now.track(&song));
        // A clock that was not set says nothing.
        now.unix_s = 1000;
        assert!(!now.track(&song));
    }
}
