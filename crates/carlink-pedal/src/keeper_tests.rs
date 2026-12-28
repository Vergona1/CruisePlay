use super::*;
use carlink_core::PedalMode::{City, Eco, Sport};

const MS: Duration = Duration::from_millis(1);

fn address(last: u8) -> Address {
    Address::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap()
}

fn level(n: i8) -> PedalLevel {
    PedalLevel::new(n).unwrap()
}

fn to_mode(mode: PedalMode) -> Ask {
    Ask {
        mode: Some(mode),
        ..Ask::default()
    }
}

fn by(steps: i8) -> Ask {
    Ask {
        level: Some(PedalLevelWish::By(steps)),
        ..Ask::default()
    }
}

/// A keeper with a clock, that writes down what it did.
struct Bench {
    keeper: Keeper,
    now: Instant,
    no: u32,
    log: Vec<Act>,
}

impl Bench {
    fn new(needs_proof: bool) -> Self {
        let facts = Facts {
            lock_by_mode: false,
            abilities: PedalAbilities {
                brightness_steps: 4,
                control_lock: true,
            },
            needs_proof,
            made_up: true,
        };
        Self::with(Some(facts))
    }

    fn with(facts: Option<Facts>) -> Self {
        let now = Instant::now();
        let mut keeper = Keeper::new(facts);
        keeper.set_enabled(true, now);
        keeper.use_unit(Some(address(1)), now);
        let mut bench = Self {
            keeper,
            now,
            no: 0,
            log: Vec::new(),
        };
        bench.event(Event::Bluetooth(true));
        bench
    }

    /// Connected, in City at 0.
    fn ready() -> Self {
        let mut bench = Self::new(false);
        bench.comes();
        bench.tells(&[News::On(true), News::Mode(City), News::Level(level(0))]);
        bench.log.clear();
        bench
    }

    fn collect(&mut self) {
        for act in self.keeper.take_acts() {
            if let Act::Connect { no, .. } = act {
                self.no = no;
            }
            self.log.push(act);
        }
    }

    fn event(&mut self, event: Event) {
        self.keeper.event(event, self.now);
        self.collect();
    }

    fn hears(&mut self, last: u8) {
        self.event(Event::Seen {
            address: address(last),
            name: "Made-up pedal".into(),
            strength: -60,
            likely: true,
        });
    }

    fn comes(&mut self) {
        self.hears(1);
        self.event(Event::Connected(self.no));
    }

    fn tells(&mut self, news: &[News]) {
        self.event(Event::News(self.no, news.to_vec()));
    }

    fn ask(&mut self, ask: Ask) -> ServiceResult<u64> {
        let ticket = self.keeper.ask(ask, self.now);
        self.collect();
        ticket
    }

    /// Lets the time pass the way the service does: only at the moments that are due.
    fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        let mut turns = 0;
        while let Some(due) = self.keeper.due().filter(|due| *due <= end) {
            self.now = self.now.max(due);
            self.keeper.turn(self.now);
            self.collect();
            turns += 1;
            assert!(turns < 10_000, "it is due again and again");
        }
        self.now = end;
        self.keeper.turn(self.now);
        self.collect();
    }

    fn until_it_searches(&mut self) {
        for _ in 0..200 {
            if matches!(self.keeper.phase, Phase::Search { .. }) {
                return;
            }
            self.pass(Duration::from_secs(1));
        }
        panic!("it does not search any more");
    }

    fn status(&self) -> PedalStatus {
        self.keeper.status(|_| false)
    }

    fn sent(&self) -> Vec<Order> {
        let sent = self.log.iter().filter_map(|act| match act {
            Act::Send(_, order) => Some(*order),
            _ => None,
        });
        sent.collect()
    }

    fn settled(&self, ticket: u64) -> Option<ServiceResult<()>> {
        self.log.iter().find_map(|act| match act {
            Act::Settled { ticket: t, result } if *t == ticket => Some(result.clone()),
            _ => None,
        })
    }
}

#[test]
fn a_wish_is_shown_at_once_and_counts_when_the_unit_confirms_it() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Sport)).unwrap();
    let status = b.status();
    assert_eq!((status.mode, status.asked.mode), (Some(Sport), true));
    assert_eq!(status.level, None, "the level of Sport was not told");
    b.pass(TAPS_END);
    assert_eq!(b.sent(), [Order::Mode(Sport)]);
    b.pass(Duration::from_secs(1));
    assert!(b.status().asked.mode && b.settled(ticket).is_none());
    // A message with the old state is no answer.
    b.tells(&[News::Mode(City), News::Level(level(0))]);
    assert!(b.status().asked.mode && b.settled(ticket).is_none());
    b.tells(&[News::Mode(Sport), News::Level(level(2))]);
    let status = b.status();
    assert_eq!((status.mode, status.level), (Some(Sport), Some(level(2))));
    assert!(!status.asked.any());
    assert_eq!(b.settled(ticket), Some(Ok(())));
}

#[test]
fn without_an_answer_the_screen_goes_back_and_says_why() {
    let mut b = Bench::ready();
    let ticket = b.ask(by(1)).unwrap();
    assert_eq!(b.status().level, Some(level(1)));
    b.pass(TAPS_END);
    b.event(Event::Written(b.no));
    b.pass(CONFIRM - MS);
    assert!(b.status().asked.level);
    b.pass(MS);
    let status = b.status();
    assert_eq!((status.mode, status.level), (Some(City), Some(level(0))));
    assert!(!status.asked.any());
    assert_eq!(status.link, PedalLink::Ready, "the unit has got it");
    let why = status.trouble.unwrap();
    assert!(
        why.contains("did not confirm") && why.ends_with('.'),
        "{why}"
    );
    assert!(matches!(
        b.settled(ticket),
        Some(Err(ServiceError::Timeout(_)))
    ));
    // It was not tried again, and a late answer is still shown.
    b.pass(Duration::from_secs(60));
    assert_eq!(b.sent().len(), 1);
    b.tells(&[News::Level(level(1))]);
    assert_eq!(b.status().level, Some(level(1)));
}

#[test]
fn an_order_that_may_still_lie_in_the_radio_is_taken_back() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Sport)).unwrap();
    b.pass(TAPS_END + CONFIRM);
    assert!(b.settled(ticket).unwrap().is_err());
    assert_eq!(b.log.last(), Some(&Act::Disconnect(b.no)));
    let status = b.status();
    assert_eq!((status.link, status.mode), (PedalLink::Gone, None));
    // It comes back by itself, says why, and sends nothing.
    b.until_it_searches();
    b.comes();
    b.tells(&[News::Mode(City)]);
    b.tells(&[News::Level(level(0))]);
    let status = b.status();
    assert_eq!((status.link, status.mode), (PedalLink::Ready, Some(City)));
    assert!(status.trouble.unwrap().contains("did not confirm"));
    b.pass(Duration::from_secs(60));
    assert_eq!(b.sent().len(), 1);
}

#[test]
fn a_sentence_about_a_wish_goes_when_it_is_not_true_any_more() {
    let unconfirmed = || {
        let mut b = Bench::ready();
        b.ask(to_mode(Eco)).unwrap();
        b.pass(TAPS_END);
        b.event(Event::Written(b.no));
        b.pass(CONFIRM);
        assert!(b.status().trouble.is_some());
        b
    };
    let mut b = unconfirmed();
    b.tells(&[News::Mode(City), News::Level(level(0))]);
    assert!(b.status().trouble.is_some(), "that is nothing new");
    // The unit was only slow.
    b.tells(&[News::Mode(Eco)]);
    assert_eq!((b.status().mode, b.status().trouble), (Some(Eco), None));
    let mut b = unconfirmed();
    b.tells(&[News::Level(level(2))]);
    assert_eq!(b.status().trouble, None);
    let mut b = unconfirmed();
    b.pass(NOTICE - MS);
    assert!(b.status().trouble.is_some());
    b.pass(MS);
    assert_eq!(b.status().trouble, None);
}

#[test]
fn a_level_is_meant_for_the_mode_that_was_on_the_screen() {
    for wish in [PedalLevelWish::To(level(4)), PedalLevelWish::By(1)] {
        let mut b = Bench::ready();
        b.ask(to_mode(Eco)).unwrap();
        b.pass(TAPS_END);
        b.event(Event::Written(b.no));
        b.pass(CONFIRM);
        assert_eq!(b.status().mode, Some(City), "Eco was not confirmed");
        // Tapped while Eco was still on the screen.
        let on = |mode| Ask {
            on: Some(mode),
            level: Some(wish),
            ..Ask::default()
        };
        let why = b.ask(on(Eco)).unwrap_err();
        assert!(why.message().contains("nothing was sent"), "{why}");
        b.pass(Duration::from_secs(5));
        assert_eq!(b.sent(), [Order::Mode(Eco)]);
        assert!(b.ask(on(City)).is_ok());
    }
}

#[test]
fn a_unit_that_is_off_is_asked_for_nothing_that_moves() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Sport)).unwrap();
    b.tells(&[News::On(false)]);
    let why = b.settled(ticket).unwrap().unwrap_err();
    assert!(why.message().contains("is off"), "{why}");
    let to = Ask {
        level: Some(PedalLevelWish::To(level(1))),
        mode: Some(City),
        ..Ask::default()
    };
    for ask in [to_mode(Sport), to] {
        assert!(b.ask(ask).unwrap_err().message().contains("is off"));
    }
    b.pass(Duration::from_secs(10));
    assert!(b.sent().is_empty());
    // A wish that was quicker than the first word of the unit.
    let mut b = Bench::new(false);
    b.comes();
    b.ask(to_mode(Sport)).unwrap();
    b.tells(&[News::On(false)]);
    b.pass(Duration::from_secs(10));
    assert!(b.sent().is_empty());
}

#[test]
fn steps_beside_another_mode_count_from_its_own_level() {
    let more_in_sport = Ask {
        mode: Some(Sport),
        level: Some(PedalLevelWish::By(1)),
        ..Ask::default()
    };
    let mut b = Bench::ready();
    let ticket = b.ask(more_in_sport).unwrap();
    let status = b.status();
    assert_eq!((status.mode, status.level), (Some(Sport), None));
    assert!(status.asked.level);
    b.pass(TAPS_END);
    b.tells(&[News::Mode(Sport)]);
    assert!(b.settled(ticket).is_none());
    b.tells(&[News::Level(level(-2))]);
    assert_eq!(
        b.sent(),
        [Order::Mode(Sport), Order::Level(Sport, level(-1))]
    );
    assert_eq!(b.status().level, Some(level(-1)));
    b.tells(&[News::Level(level(-1))]);
    assert_eq!(b.settled(ticket), Some(Ok(())));

    // At the end of the levels there is nothing more to send.
    let mut b = Bench::ready();
    let ticket = b.ask(more_in_sport).unwrap();
    b.pass(TAPS_END);
    b.tells(&[News::Mode(Sport), News::Level(level(4))]);
    assert_eq!(b.settled(ticket), Some(Ok(())));
    assert_eq!(b.sent().len(), 1);

    // A unit that never tells the level gets no step, also not later.
    let mut b = Bench::ready();
    let ticket = b.ask(more_in_sport).unwrap();
    b.pass(TAPS_END);
    b.tells(&[News::Mode(Sport)]);
    b.pass(WISH_LIFE);
    let why = b.settled(ticket).unwrap().unwrap_err();
    assert!(why.message().contains("did not tell its level"), "{why}");
    b.tells(&[News::Level(level(0))]);
    b.pass(Duration::from_secs(5));
    assert_eq!(b.sent().len(), 1);

    // Another wish takes the place of the steps.
    let mut b = Bench::ready();
    let ticket = b.ask(more_in_sport).unwrap();
    b.ask(to_mode(Eco)).unwrap();
    b.pass(TAPS_END);
    b.tells(&[News::Mode(Eco), News::Level(level(0))]);
    assert!(b.settled(ticket).unwrap().is_err());
    assert_eq!(b.sent(), [Order::Mode(Eco)]);
}

#[test]
fn beside_music_only_the_owner_starts_a_search() {
    let mut b = Bench::new(false);
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    b.log.clear();
    let music = |b: &mut Bench, on| {
        b.keeper.set_music(on, b.now);
        b.collect();
    };
    music(&mut b, true);
    assert_eq!(b.log, [Act::Scan(Listen::No)]);
    assert!(b.status().waits_for_music);
    b.pass(Duration::from_secs(3_600));
    assert_eq!(b.log.len(), 1);
    // The page, or a spoken wish: one search and no more.
    for owner in [
        |b: &mut Bench| b.keeper.seek(b.now),
        |b: &mut Bench| assert!(b.ask(to_mode(Sport)).is_err()),
    ] {
        b.log.clear();
        owner(&mut b);
        b.collect();
        assert!(!b.status().waits_for_music);
        b.pass(Duration::from_secs(3_600));
        assert_eq!(b.log, [Act::Scan(Listen::ForUnit), Act::Scan(Listen::No)]);
        assert!(b.status().waits_for_music);
    }
    b.log.clear();
    music(&mut b, false);
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    b.comes();
    // One that is connected stays.
    music(&mut b, true);
    assert_eq!(b.status().link, PedalLink::Ready);
    assert!(!b.status().waits_for_music);
}

#[test]
fn a_unit_that_is_still_connected_is_taken_over() {
    let mut b = Bench::new(false);
    b.event(Event::StillUp(address(7)));
    assert_eq!(b.status().link, PedalLink::Searching, "another device");
    b.event(Event::StillUp(address(1)));
    assert!(matches!(b.log.last(), Some(Act::Connect { .. })));
    b.event(Event::Connected(b.no));
    assert_eq!(b.status().link, PedalLink::Ready);
    b.log.clear();
    b.event(Event::StillUp(address(1)));
    assert!(b.log.is_empty());
}

#[test]
fn quick_taps_end_in_one_last_wish() {
    let mut b = Bench::ready();
    let mut tickets = Vec::new();
    for _ in 0..3 {
        tickets.push(b.ask(by(1)).unwrap());
        b.pass(100 * MS);
    }
    assert!(b.sent().is_empty(), "the finger still taps");
    assert_eq!(b.status().level, Some(level(3)));
    b.pass(TAPS_END);
    assert_eq!(b.sent(), [Order::Level(City, level(3))]);
    // More taps while the unit works: again one order, and only after the answer.
    for steps in [1, -1, -1] {
        tickets.push(b.ask(by(steps)).unwrap());
    }
    b.pass(Duration::from_secs(1));
    assert_eq!(b.sent().len(), 1);
    b.tells(&[News::Level(level(3))]);
    assert_eq!(
        b.status().level,
        Some(level(2)),
        "still what was asked last"
    );
    assert_eq!(b.sent().last(), Some(&Order::Level(City, level(2))));
    b.tells(&[News::Level(level(2))]);
    assert_eq!(b.sent().len(), 2);
    assert_eq!(b.settled(tickets[5]), Some(Ok(())));
    assert!(
        matches!(b.settled(tickets[0]), Some(Err(_))),
        "it was overtaken"
    );
    // There and back again is nothing to send.
    b.ask(by(1)).unwrap();
    let back = b.ask(by(-1)).unwrap();
    b.pass(Duration::from_secs(1));
    assert_eq!(b.sent().len(), 2);
    assert_eq!(b.settled(back), Some(Ok(())));
}

#[test]
fn a_favourite_is_the_mode_and_then_its_level() {
    let mut b = Bench::ready();
    let favourite = Ask {
        mode: Some(Eco),
        level: Some(PedalLevelWish::To(level(-3))),
        ..Ask::default()
    };
    let ticket = b.ask(favourite).unwrap();
    let status = b.status();
    assert_eq!((status.mode, status.level), (Some(Eco), Some(level(-3))));
    b.pass(TAPS_END);
    assert_eq!(b.sent(), [Order::Mode(Eco)]);
    b.tells(&[News::Mode(Eco), News::Level(level(1))]);
    assert_eq!(b.sent()[1..], [Order::Level(Eco, level(-3))]);
    assert!(b.settled(ticket).is_none(), "half of it is not done");
    b.tells(&[News::Level(level(-3))]);
    assert_eq!(b.settled(ticket), Some(Ok(())));
}

#[test]
fn a_level_is_never_carried_to_another_mode() {
    let mut b = Bench::ready();
    b.ask(by(2)).unwrap();
    b.ask(to_mode(Sport)).unwrap();
    assert_eq!(b.status().level, None);
    // Nobody knows from where to count.
    assert!(b.ask(by(1)).is_err());
    b.pass(TAPS_END);
    b.tells(&[News::Mode(Sport), News::Level(level(0))]);
    b.pass(Duration::from_secs(10));
    assert_eq!(b.sent(), [Order::Mode(Sport)]);

    // The mode is changed on the unit before the level went out.
    let mut b = Bench::ready();
    let ticket = b.ask(by(4)).unwrap();
    b.tells(&[News::Mode(Sport)]);
    b.pass(Duration::from_secs(10));
    assert!(b.sent().is_empty());
    assert!(b.settled(ticket).unwrap().is_err());
    let status = b.status();
    assert_eq!(
        (status.mode, status.level),
        (Some(Sport), None),
        "not told yet"
    );
}

#[test]
fn the_button_on_the_unit_changes_the_screen() {
    let mut b = Bench::ready();
    b.tells(&[News::Mode(Sport), News::Level(level(-1))]);
    let status = b.status();
    assert_eq!((status.mode, status.level), (Some(Sport), Some(level(-1))));
    assert!(!status.asked.any() && status.trouble.is_none());
    b.tells(&[News::On(false)]);
    let status = b.status();
    assert_eq!(
        (status.on, status.mode, status.level),
        (Some(false), None, None)
    );
    assert!(b.sent().is_empty());
}

#[test]
fn a_mode_may_pass_others_on_its_way() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Eco)).unwrap();
    b.pass(TAPS_END);
    for mode in [Sport, PedalMode::SportPlus] {
        b.tells(&[News::Mode(mode)]);
        assert_eq!(b.status().mode, Some(Eco));
    }
    b.tells(&[News::Mode(Eco)]);
    assert_eq!(b.settled(ticket), Some(Ok(())));
}

#[test]
fn nothing_is_sent_by_itself_whatever_happens() {
    let mut b = Bench::new(false);
    for round in 0..20 {
        b.pass(Duration::from_secs(300));
        b.until_it_searches();
        b.hears(1);
        if round % 3 > 0 {
            b.event(Event::Connected(b.no));
            b.tells(&[News::Mode(Sport), News::Level(level(round % 4))]);
            b.pass(Duration::from_secs(u64::from(round.unsigned_abs()) * 7));
        }
        if round % 4 == 0 {
            b.event(Event::Bluetooth(false));
            b.pass(Duration::from_secs(60));
            b.event(Event::Bluetooth(true));
        }
        b.keeper.set_busy(round % 5 == 0, b.now);
        b.event(Event::Lost(b.no));
        // As after a tap on another unit and back.
        b.keeper.use_unit(Some(address(1)), b.now);
        b.keeper.set_busy(false, b.now);
        b.collect();
    }
    let connected = b.log.iter().filter(|a| matches!(a, Act::Connect { .. }));
    assert!(connected.count() > 10, "it did try");
    let writes = |a: &&Act| matches!(a, Act::Send(..) | Act::Prove(_));
    assert_eq!(b.log.iter().find(writes), None);
}

#[test]
fn a_wish_never_waits_for_a_connection() {
    // Tapped, not sent yet, and the connection breaks.
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(PedalMode::SportPlus)).unwrap();
    b.pass(100 * MS);
    b.event(Event::Lost(b.no));
    let end = b.settled(ticket).unwrap();
    assert!(end.unwrap_err().message().contains("nothing was sent"));
    // Asked while it is away: refused, but it is looked for at once.
    b.log.clear();
    let why = b.ask(to_mode(Sport)).unwrap_err();
    assert!(why.message().contains("nothing was sent"), "{why}");
    assert!(!b.status().asked.any());
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    b.comes();
    b.tells(&[News::Mode(City), News::Level(level(0))]);
    b.pass(Duration::from_secs(20));
    assert!(b.sent().is_empty());
    assert_eq!(b.status().mode, Some(City));
}

#[test]
fn an_order_under_way_is_not_sent_again_after_a_reconnect() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Sport)).unwrap();
    b.pass(TAPS_END);
    b.event(Event::Lost(b.no));
    let why = b.settled(ticket).unwrap().unwrap_err();
    assert!(why.message().contains("not known"), "{why}");
    let status = b.status();
    assert_eq!(
        (status.mode, status.on),
        (None, None),
        "nothing is known now"
    );
    b.pass(PAUSES[0]);
    b.comes();
    b.tells(&[News::Mode(City)]);
    b.pass(Duration::from_secs(20));
    assert_eq!(b.sent().len(), 1);
}

#[test]
fn it_is_searched_again_with_growing_pauses() {
    let mut b = Bench::new(false);
    let start = b.now;
    let mut begins = vec![Duration::ZERO];
    for _ in 0..3_000 {
        let before = b.log.len();
        b.pass(Duration::from_secs(1));
        if b.log[before..].contains(&Act::Scan(Listen::ForUnit)) {
            begins.push(b.now - start);
        }
    }
    let gaps: Vec<u64> = begins.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
    assert_eq!(gaps[..8], [12, 15, 20, 30, 50, 70, 130, 130]);
    assert_eq!(b.status().link, PedalLink::Gone);
    // A tap does not wait for the end of the pause.
    b.pass(SEARCH);
    b.log.clear();
    assert!(b.ask(to_mode(Sport)).is_err());
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    // After a good connection the pauses are short again, after a bad one not.
    b.comes();
    b.pass(STABLE - MS);
    b.event(Event::Lost(b.no));
    assert!(b.keeper.misses > 5);
    assert!(b.ask(to_mode(Sport)).is_err());
    b.comes();
    b.pass(STABLE);
    b.event(Event::Lost(b.no));
    assert_eq!(b.keeper.misses, 1);
}

#[test]
fn the_phone_goes_first() {
    let mut b = Bench::new(false);
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    b.log.clear();
    b.keeper.set_busy(true, b.now);
    b.collect();
    assert_eq!(b.log, [Act::Scan(Listen::No)]);
    b.pass(Duration::from_secs(600));
    assert!(b.ask(to_mode(Sport)).is_err(), "it says so at once");
    assert_eq!(b.log.len(), 1);
    b.keeper.set_busy(false, b.now);
    b.collect();
    b.hears(1);
    assert!(matches!(b.log.last(), Some(Act::Connect { .. })));
    // A call begins while it connects.
    b.keeper.set_busy(true, b.now);
    b.collect();
    assert_eq!(b.log.last(), Some(&Act::Disconnect(b.no)));
    b.event(Event::Connected(b.no));
    assert_ne!(b.status().link, PedalLink::Ready, "that one was given up");
    // One that is connected works also during a call.
    let mut b = Bench::ready();
    b.keeper.set_busy(true, b.now);
    b.ask(to_mode(Sport)).unwrap();
    b.pass(TAPS_END);
    assert_eq!(b.log, [Act::Send(b.no, Order::Mode(Sport))]);
}

#[test]
fn without_bluetooth_everything_ends() {
    let mut b = Bench::ready();
    let ticket = b.ask(to_mode(Sport)).unwrap();
    b.event(Event::Bluetooth(false));
    assert_eq!(b.log[0], Act::Disconnect(b.no));
    assert!(b.settled(ticket).unwrap().is_err());
    assert_eq!(b.status().link, PedalLink::Off);
    assert_eq!(b.status().mode, None);
    assert!(b.ask(to_mode(Sport)).is_err());
    assert!(b.keeper.look(true, b.now).is_err());
    b.log.clear();
    b.pass(Duration::from_secs(3_600));
    assert!(b.log.is_empty() && b.keeper.due().is_none());
}

#[test]
fn without_the_real_commands_nothing_is_done_and_that_is_said() {
    let mut b = Bench::with(None);
    b.hears(1);
    b.pass(Duration::from_secs(100));
    assert!(b.log.is_empty());
    let why = b.ask(to_mode(Sport)).unwrap_err();
    assert!(why.message().contains("not set up yet"));
    let status = b.status();
    assert!(!status.commands_known && status.mode.is_none());
    assert_eq!(status.link, PedalLink::Off);
}

#[test]
fn the_serial_number_counts_when_the_unit_says_so() {
    let mut b = Bench::new(true);
    b.hears(1);
    b.event(Event::Connected(b.no));
    assert_eq!(b.log.last(), Some(&Act::Prove(b.no)));
    assert_eq!(b.status().link, PedalLink::Connecting);
    assert_eq!(b.status().serial, PedalProof::Unknown);
    b.tells(&[News::Serial(true), News::Mode(City)]);
    assert_eq!(b.status().link, PedalLink::Ready);
    assert_eq!(b.status().serial, PedalProof::Accepted);

    let mut b = Bench::new(true);
    b.comes();
    b.tells(&[News::Serial(false)]);
    assert_eq!(b.status().serial, PedalProof::Refused);
    assert_eq!(b.status().link, PedalLink::Gone);
    b.log.clear();
    b.pass(Duration::from_secs(3_600));
    assert!(
        b.log.is_empty(),
        "a wrong number is not tried again and again"
    );
    assert!(matches!(
        b.ask(to_mode(Sport)),
        Err(ServiceError::Denied(_))
    ));
    // With another one it is.
    b.keeper.use_unit(Some(address(1)), b.now);
    b.collect();
    assert_eq!(b.log, [Act::Scan(Listen::ForUnit)]);
    // One that says nothing is no unit of ours.
    b.comes();
    b.pass(PROOF);
    assert_eq!(b.status().link, PedalLink::Gone);
}

#[test]
fn units_are_looked_for_only_while_one_is_added() {
    let mut b = Bench::ready();
    b.hears(7);
    assert!(b.status().found.is_empty());
    b.keeper.look(true, b.now).unwrap();
    b.collect();
    assert_eq!(b.log, [Act::Scan(Listen::ToAdd)]);
    b.hears(7);
    b.hears(7);
    b.event(Event::Seen {
        address: address(8),
        name: "Somebody's phone".into(),
        strength: -40,
        likely: false,
    });
    let found = b.status().found;
    assert_eq!(found.len(), 1, "others are not shown");
    assert_eq!(
        (found[0].name.as_str(), found[0].bars),
        ("Made-up pedal", 3)
    );
    assert_eq!(b.keeper.found_address(found[0].id), Some(address(7)));
    assert!(!format!("{:?}", b.keeper.status(|_| true)).contains("00:"));
    b.pass(LOOK);
    assert_eq!(b.log.last(), Some(&Act::Scan(Listen::No)));
    assert!(!b.status().looking);
    assert_eq!(
        b.status().link,
        PedalLink::Ready,
        "that one stays connected"
    );
    b.keeper.look(true, b.now).unwrap();
    assert!(
        b.status().found.is_empty(),
        "a new search begins with nothing"
    );
    // The page ends the search as soon as one is chosen, and adds it later.
    b.hears(7);
    let id = b.status().found[0].id;
    b.keeper.look(false, b.now).unwrap();
    assert!(!b.status().looking);
    assert_eq!(b.keeper.found_address(id), Some(address(7)));
    b.keeper.end_look(b.now);
    assert_eq!(b.keeper.found_address(id), None);
    b.keeper.look(true, b.now).unwrap();
    b.hears(7);
    b.event(Event::Bluetooth(false));
    assert!(b.status().found.is_empty());
}

#[test]
fn adding_takes_the_place_of_a_search_for_the_unit() {
    let mut b = Bench::new(false);
    b.log.clear();
    b.keeper.look(true, b.now).unwrap();
    b.collect();
    assert_eq!(b.log, [Act::Scan(Listen::ToAdd)]);
    b.keeper.look(false, b.now).unwrap();
    b.collect();
    assert_eq!(b.log[1..], [Act::Scan(Listen::ForUnit)]);
}

#[test]
fn news_of_an_older_connection_does_not_count() {
    let mut b = Bench::ready();
    let old = b.no;
    b.event(Event::Lost(old));
    b.pass(PAUSES[0]);
    b.comes();
    assert_ne!(old, b.no);
    b.event(Event::News(old, vec![News::Mode(Eco)]));
    b.event(Event::Lost(old));
    assert_eq!(b.status().mode, None);
    assert_eq!(b.status().link, PedalLink::Ready);
}

#[test]
fn only_what_the_unit_can_do_is_accepted() {
    let mut b = Bench::ready();
    let brightness = |step| Ask {
        brightness: Some(step),
        ..Ask::default()
    };
    assert!(b.ask(brightness(5)).is_err());
    b.ask(brightness(4)).unwrap();
    b.pass(TAPS_END);
    assert_eq!(b.sent(), [Order::Brightness(4)]);
    b.event(Event::NotSent(b.no));
    assert_eq!(b.status().brightness, None);
    assert!(b.status().trouble.unwrap().contains("did not take it"));
    b.keeper.facts = Some(Facts::default());
    assert!(b.ask(brightness(0)).is_err());
    let lock = Ask {
        control_lock: Some(true),
        ..Ask::default()
    };
    assert!(b.ask(lock).is_err());
}
