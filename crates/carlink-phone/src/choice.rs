//! Which of the connected phones is in use, platform neutral.
//!
//! The telephony service may have two phones at once, and calls, contacts and "call Mom"
//! belong to one of them. In this order:
//!
//! 1. the phone with a call;
//! 2. the phone of this drive;
//! 3. the one in use;
//! 4. the first in the list of the service.
//!
//! The phone of this drive is the one of the last drive, as soon as it is here. Another one
//! takes its place when it was the only one for [`ALONE_FOR`]. A call never does that: the
//! other phone is lent for the call, and afterwards the first one is in use again. Only the
//! phone of the drive is remembered for the next one.
//!
//! When people have profiles, a tap on a name can set the phone of the drive as well.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

/// Another phone is the phone of this drive after it was here for so long without the first
/// one. A guess: a phone may come some seconds after the one of a passenger.
const ALONE_FOR: Duration = Duration::from_secs(20);

/// A phone that the telephony service has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gateway {
    /// Its object there. It may be another one after each connect.
    pub path: String,
    /// Its Bluetooth address, when known.
    pub address: Option<String>,
    pub in_call: bool,
}

impl Gateway {
    /// What tells it from the others: its address, else its object.
    fn who(&self) -> String {
        let address = self.address.as_deref().map(str::to_ascii_uppercase);
        address.unwrap_or_else(|| self.path.clone())
    }
}

/// What is known of the call of the phone in use ([`crate::line`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Held {
    /// There is none.
    #[default]
    No,
    /// It is there, or the last look found it gone and the next one has to say so too.
    Call,
    /// The phone does not list it, but it may go on.
    Unlisted,
    /// It went away with its phone, which may be back soon.
    Lost,
}

/// Which phone is in use, over all restarts of the telephony service.
#[derive(Debug, Default)]
pub(crate) struct Choice {
    /// The phone of this drive.
    drive: Option<String>,
    /// The phone of the last look.
    in_use: Option<String>,
    /// The phone in use when there was no call.
    resting: Option<String>,
    /// Since when another phone is here without the one of the drive.
    alone: Option<Instant>,
    held: Held,
}

impl Choice {
    /// The phone of the last drive.
    pub fn set_last(&mut self, address: Option<String>) {
        if self.drive.is_none() {
            self.drive = address.map(|address| address.to_ascii_uppercase());
        }
    }

    /// What the last look said of the call of the phone in use. `true` when it is over: look
    /// again soon, because another phone may be in use then.
    pub fn hold(&mut self, held: Held) -> bool {
        let before = std::mem::replace(&mut self.held, held);
        before != Held::No && held == Held::No
    }

    /// The phone in use of those that are here. `None` when there is none.
    pub fn pick<'a>(&mut self, phones: &'a [Gateway], now: Instant) -> Option<&'a Gateway> {
        self.learn_addresses(phones);
        let is = |phone: &Gateway, who: &Option<String>| who.as_ref() == Some(&phone.who());
        // The call must not seem lost because somebody else has one.
        let stays = |phone: &Gateway| self.held == Held::Call && is(phone, &self.in_use);
        let unlisted = |phone: &Gateway| self.held == Held::Unlisted && is(phone, &self.in_use);
        let picked = phones.iter().min_by_key(|phone| {
            (
                !stays(phone),
                !phone.in_call,
                // With a call on two phones nothing changes.
                !(phone.in_call && is(phone, &self.in_use)),
                !unlisted(phone),
                !is(phone, &self.drive),
                !is(phone, &self.resting),
                !is(phone, &self.in_use),
                phone.path.clone(),
            )
        });
        let Some(phone) = picked else {
            (self.in_use, self.alone) = (None, None);
            return None;
        };
        let who = phone.who();
        let rests = !phone.in_call && self.held == Held::No;
        let drive_is_here = phones.iter().any(|phone| is(phone, &self.drive));
        if self.drive.is_none() {
            self.drive = Some(who.clone());
        } else if drive_is_here || !rests || self.in_use.as_ref() != Some(&who) {
            // A call says nothing, and the time begins with each phone.
            self.alone = (!drive_is_here && rests).then_some(now);
        } else if now >= *self.alone.get_or_insert(now) + ALONE_FOR {
            tracing::info!("another phone is the phone of this drive now");
            (self.drive, self.alone) = (Some(who.clone()), None);
        }
        if rests {
            self.resting = Some(who.clone());
        }
        self.in_use = Some(who);
        Some(phone)
    }

    /// A phone whose address was not known at first is still the same one.
    fn learn_addresses(&mut self, phones: &[Gateway]) {
        for phone in phones.iter().filter(|phone| phone.address.is_some()) {
            for who in [&mut self.drive, &mut self.in_use, &mut self.resting] {
                if who.as_ref() == Some(&phone.path) {
                    *who = Some(phone.who());
                }
            }
        }
    }

    /// The phone in use is not the one of this drive: it is here for its call, or not for
    /// long enough yet. It is not remembered for the next drive.
    pub fn is_lent(&self) -> bool {
        self.in_use.is_some() && self.in_use != self.drive
    }

    /// Where a request goes: to the phone in use, and never to another one because that one
    /// has gone. `wanted` is the address of the phone that it is meant for, when known.
    pub fn target<'a>(&self, phones: &'a [Gateway], wanted: Option<&str>) -> Option<&'a Gateway> {
        let meant = |phone: &&Gateway| {
            wanted.is_none_or(|wanted| {
                let address = phone.address.as_deref();
                address.is_none_or(|address| address.eq_ignore_ascii_case(wanted))
            })
        };
        let in_use = self.in_use.as_ref()?;
        let mut phones = phones.iter();
        phones.find(|phone| phone.who() == *in_use).filter(meant)
    }
}

/// When the phones come, for the log: each one once, without a name or an address.
#[derive(Debug, Default)]
pub(crate) struct Arrivals {
    last: Option<String>,
    seen: BTreeSet<String>,
}

/// A phone that is here for the first time since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Arrival {
    /// Whole seconds since the first picture in the car. `None`: there was none yet.
    pub after_picture_s: Option<u64>,
    /// It is the phone of the last drive.
    pub same: bool,
}

impl Arrival {
    pub fn log(self) {
        let phone = if self.same {
            "the same as last time"
        } else {
            "another one"
        };
        match self.after_picture_s {
            Some(seconds) => tracing::info!(phone, seconds, "a phone came after the picture"),
            None => tracing::info!(phone, "a phone came before the picture"),
        }
    }
}

impl Arrivals {
    /// `last` is the phone of the last drive.
    pub fn new(last: Option<&str>) -> Self {
        Self {
            last: last.map(str::to_ascii_uppercase),
            seen: BTreeSet::new(),
        }
    }

    /// Who came since the last look. One without an address is told when that is known.
    pub fn see(
        &mut self,
        phones: &[Gateway],
        picture: Option<Instant>,
        now: Instant,
    ) -> Vec<Arrival> {
        let known = phones.iter().filter(|phone| phone.address.is_some());
        let new = known
            .map(Gateway::who)
            .filter(|who| self.seen.insert(who.clone()));
        let same = |who| self.last.as_ref() == Some(&who);
        new.map(|who| Arrival {
            after_picture_s: picture.map(|at| now.saturating_duration_since(at).as_secs()),
            same: same(who),
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phones::tests::{A, B, C};

    const LOOK: Duration = Duration::from_secs(2);

    /// Phones at their objects; `true` is one with a call.
    fn here(phones: &[(&str, bool)]) -> Vec<Gateway> {
        let phone = |(address, in_call): &(&str, bool)| Gateway {
            // The first phone is not the first one in the list.
            path: format!("/ag{}", b'9' - address.as_bytes().last().unwrap()),
            address: Some((*address).to_owned()),
            in_call: *in_call,
        };
        phones.iter().map(phone).collect()
    }

    struct Car {
        choice: Choice,
        now: Instant,
    }

    impl Car {
        fn new(last: Option<&str>) -> Self {
            let mut choice = Choice::default();
            choice.set_last(last.map(str::to_owned));
            Self {
                choice,
                now: Instant::now(),
            }
        }

        /// One look, as the run loop does it. Who is in use, and whether only lent.
        fn look(&mut self, phones: &[(&str, bool)]) -> (String, bool) {
            self.now += LOOK;
            let phones = here(phones);
            let phone = self.choice.pick(&phones, self.now).cloned();
            let in_call = phone.as_ref().is_some_and(|phone| phone.in_call);
            self.choice
                .hold(if in_call { Held::Call } else { Held::No });
            let who = phone.and_then(|phone| phone.address).unwrap_or_default();
            (who, self.choice.is_lent())
        }

        fn looks(&mut self, times: u32, phones: &[(&str, bool)]) -> (String, bool) {
            let mut last = self.look(phones);
            for _ in 1..times {
                last = self.look(phones);
            }
            last
        }
    }

    fn own(phone: &str) -> (String, bool) {
        (phone.to_owned(), false)
    }

    fn lent(phone: &str) -> (String, bool) {
        (phone.to_owned(), true)
    }

    #[test]
    fn a_call_on_the_second_phone_lends_it_for_the_call_only() {
        let mut car = Car::new(Some(A));
        assert_eq!(car.look(&[(A, false)]), own(A));
        assert_eq!(car.look(&[(A, false), (B, false)]), own(A));
        // A long call does not make it the phone of the drive.
        assert_eq!(car.looks(100, &[(A, false), (B, true)]), lent(B));
        // The first look without the call has to be confirmed by the same phone.
        assert_eq!(car.look(&[(A, false), (B, false)]), lent(B));
        assert_eq!(car.look(&[(A, false), (B, false)]), own(A));
        // Also with a third phone, and when that one rings.
        let three = [(A, false), (B, false), (C, true)];
        assert_eq!(car.look(&three), lent(C));
        let three = [(A, false), (B, false), (C, false)];
        assert_eq!(car.looks(2, &three), own(A));
    }

    #[test]
    fn the_phone_of_the_last_drive_gets_its_place_when_it_comes_a_little_later() {
        let mut car = Car::new(Some(A));
        assert_eq!(car.looks(5, &[(B, false)]), lent(B));
        assert_eq!(car.look(&[(B, false), (A, false)]), own(A));
        // Not on this drive: then it is the drive of the other one.
        let mut car = Car::new(Some(A));
        assert_eq!(car.looks(10, &[(B, false)]), lent(B));
        assert_eq!(car.look(&[(B, false)]), own(B));
        assert_eq!(car.look(&[(B, false), (A, false)]), own(B));
    }

    #[test]
    fn a_phone_that_loses_its_link_for_a_moment_stays_the_phone_of_the_drive() {
        let mut car = Car::new(Some(A));
        car.look(&[(A, false), (B, false)]);
        assert_eq!(car.looks(5, &[(B, false)]), lent(B));
        assert_eq!(car.look(&[(A, false), (B, false)]), own(A));
        // The time does not add up.
        assert_eq!(car.looks(8, &[(B, false)]), lent(B));
        assert_eq!(car.look(&[(A, false), (B, false)]), own(A));
        // Nor does a call of the other one count.
        assert_eq!(car.looks(50, &[(B, true)]), lent(B));
        assert_eq!(car.looks(3, &[(B, false)]), lent(B));
        // Two others that take turns are not one that was here for long.
        assert_eq!(car.look(&[(C, false)]), lent(C));
    }

    #[test]
    fn a_call_out_of_reach_keeps_the_drive() {
        let mut car = Car::new(Some(A));
        car.look(&[(A, true)]);
        for _ in 0..25 {
            car.now += LOOK;
            car.choice.hold(Held::Lost);
            let phones = here(&[(B, false)]);
            assert!(car.choice.pick(&phones, car.now).is_some() && car.choice.is_lent());
        }
        assert_eq!(car.look(&[(A, true), (B, false)]), own(A));
    }

    #[test]
    fn a_call_that_is_not_listed_keeps_its_phone_until_another_one_has_a_call() {
        let mut choice = Choice::default();
        choice.set_last(Some(A.to_owned()));
        let now = Instant::now();
        let mut pick = |held, phones: &[(&str, bool)]| {
            choice.hold(held);
            let phones = here(phones);
            choice.pick(&phones, now).unwrap().address.clone().unwrap()
        };
        assert_eq!(pick(Held::No, &[(A, false), (B, true)]), B);
        assert_eq!(pick(Held::Unlisted, &[(A, false), (B, false)]), B);
        assert_eq!(pick(Held::Unlisted, &[(A, true), (B, false)]), A);
        assert_eq!(pick(Held::No, &[(A, false), (B, false)]), A);
    }

    #[test]
    fn with_a_call_on_both_the_one_in_use_stays() {
        let mut car = Car::new(Some(A));
        car.look(&[(A, false), (B, true)]);
        assert_eq!(car.look(&[(A, true), (B, true)]), lent(B));
        // The call of the first one is shown once the other is over.
        assert_eq!(car.look(&[(A, true), (B, false)]), lent(B));
        assert_eq!(car.look(&[(A, true), (B, false)]), own(A));
    }

    #[test]
    fn without_a_last_drive_the_first_one_is_it() {
        let mut car = Car::new(None);
        assert_eq!(car.look(&[(B, false)]), own(B));
        assert_eq!(car.look(&[(A, false), (B, false)]), own(B));
        assert_eq!(car.looks(30, &[]), own(""));
        assert_eq!(car.look(&[(B, false), (A, false)]), own(B));
        let mut car = Car::new(None);
        assert_eq!(car.look(&[(A, true), (B, false)]), own(A));
    }

    #[test]
    fn a_phone_is_the_same_one_when_its_address_comes_later() {
        let mut choice = Choice::default();
        let mut phones = here(&[(A, false)]);
        let address = phones[0].address.take();
        choice.pick(&phones, Instant::now());
        phones[0].address = address;
        assert!(choice.target(&phones, None).is_none());
        choice.pick(&phones, Instant::now());
        assert!(!choice.is_lent() && choice.target(&phones, Some(A)).is_some());
    }

    #[test]
    fn a_request_goes_to_the_phone_in_use_or_to_nobody() {
        let mut choice = Choice::default();
        let both = here(&[(A, false), (B, false)]);
        assert!(
            choice.target(&both, None).is_none(),
            "nobody has looked yet"
        );
        choice.set_last(Some(A.to_owned()));
        choice.pick(&both, Instant::now());
        let to = |wanted, phones: &[Gateway]| {
            let phone = choice.target(phones, wanted);
            phone.and_then(|phone| phone.address.clone())
        };
        assert_eq!(to(None, &both).as_deref(), Some(A));
        let small = A.to_lowercase();
        assert_eq!(to(Some(&small), &both).as_deref(), Some(A));
        assert_eq!(to(Some(B), &both), None);
        let other = here(&[(B, true)]);
        assert_eq!(to(None, &other), None, "the first one has left");
    }

    #[test]
    fn the_end_of_a_call_is_told_once() {
        let mut choice = Choice::default();
        assert!(!choice.hold(Held::No));
        assert!(!choice.hold(Held::Call));
        assert!(choice.hold(Held::No));
        assert!(!choice.hold(Held::No));
    }

    #[test]
    fn each_phone_arrives_once() {
        let mut arrivals = Arrivals::new(Some(A));
        let start = Instant::now();
        let after = |s| start + Duration::from_secs(s);
        let mut see = |phones: &[(&str, bool)], picture, now| {
            let told = arrivals.see(&here(phones), picture, now);
            told.iter()
                .map(|a| (a.after_picture_s, a.same))
                .collect::<Vec<_>>()
        };
        assert_eq!(see(&[(B, false)], None, after(1)), [(None, false)]);
        let picture = Some(after(4));
        let both = [(A, false), (B, false)];
        assert_eq!(see(&both, picture, after(11)), [(Some(7), true)]);
        assert_eq!(see(&both, picture, after(12)), []);
        assert_eq!(see(&[], picture, after(13)), []);
        assert_eq!(see(&both, picture, after(14)), []);
    }
}
