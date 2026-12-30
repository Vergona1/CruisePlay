//! What the car is told over iAP2: the track, the phone call and, for a test when
//! parked, a made-up route. Turns go out in [`crate::directions`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use carlink_core::apps::MediaSource;
use carlink_core::nav::{Guidance, GuidanceState, Turn, TurnKind};
use carlink_core::time::unix_ms;
use carlink_core::{CallState, CallStatus, Stamp, VehicleBus, VehicleState, WaitingCall};
use carlink_iap2::{CallStateUpdate, Iap2Command, NowPlayingUpdate, PlayingApp};
use tokio::sync::{mpsc, watch};
use tokio::time::MissedTickBehavior;

use crate::hub::{Hub, Snapshot};
use crate::media::{Owner, owner};

/// At most two updates per second.
const EVERY: Duration = Duration::from_millis(500);

/// After a jump larger than this the car is told the whole track again.
const JUMP_MS: i64 = 3_000;

fn millis(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The name of a player for the car, which asks for it. Bluetooth does not say which app
/// of the phone plays.
const fn app(source: MediaSource) -> Option<PlayingApp> {
    let (name, bundle_id) = match source {
        MediaSource::Spotify => ("Spotify", "com.spotify.client"),
        MediaSource::YouTube => ("YouTube", "com.google.ios.youtube"),
        MediaSource::Phone => return None,
    };
    Some(PlayingApp { name, bundle_id })
}

/// Who plays, and what the car is told about it.
fn now_playing(state: &Snapshot, unix_ms: u64) -> Option<(MediaSource, NowPlayingUpdate)> {
    if owner(state) == Owner::Video && state.video.open {
        let video = &state.video;
        let ms = |s: f64| (s.max(0.0) * 1_000.0) as u32;
        let update = NowPlayingUpdate {
            title: video.title.clone().unwrap_or_else(|| "YouTube".into()),
            artist: None,
            album: None,
            duration_ms: video.duration_s.map(ms),
            position_ms: video.position_s.map(ms),
            playing: video.playing,
            app: app(MediaSource::YouTube),
        };
        return Some((MediaSource::YouTube, update));
    }
    state.now.as_ref().map(|now| {
        let since = if now.playing {
            unix_ms.saturating_sub(now.updated_unix_ms)
        } else {
            0
        };
        let update = NowPlayingUpdate {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
            duration_ms: now.duration_ms.map(millis),
            position_ms: now.position_ms.map(|p| {
                let at = p.saturating_add(since);
                millis(now.duration_ms.map_or(at, |d| at.min(d)))
            }),
            playing: now.playing,
            app: app(now.source),
        };
        (now.source, update)
    })
}

fn same_song(a: &NowPlayingUpdate, b: &NowPlayingUpdate) -> bool {
    a.title == b.title && a.artist == b.artist && a.album == b.album
}

/// The time to tell when only that is another: the car's display shows the last one it
/// got and does not count by itself. A step back of less than a second is no news.
fn new_time(last: &NowPlayingUpdate, new: &NowPlayingUpdate) -> Option<u32> {
    let (then, now) = (last.position_ms?, new.position_ms?);
    let other = now / 1_000 != then / 1_000 && (now > then || then - now >= 1_000);
    other.then_some(now)
}

/// `true` when more than the time went on from `last`, sent `ago`, to `new`.
fn is_news(last: &NowPlayingUpdate, new: &NowPlayingUpdate, ago: Duration) -> bool {
    let still = |u: &NowPlayingUpdate| NowPlayingUpdate {
        position_ms: None,
        ..u.clone()
    };
    if still(last) != still(new) {
        return true;
    }
    match (last.position_ms, new.position_ms) {
        (Some(then), Some(now)) => {
            let counted = if last.playing {
                ago.as_millis() as i64
            } else {
                0
            };
            (i64::from(now) - i64::from(then) - counted).abs() > JUMP_MS
        }
        (then, now) => then != now,
    }
}

/// Every call as the car is told about it: the current one, the one on hold behind
/// it and the one that waits.
fn calls(state: &CallState) -> Vec<CallStateUpdate> {
    let other = |call: &Option<WaitingCall>, status| {
        call.as_ref().map(|call| CallStateUpdate {
            status,
            incoming: call.incoming,
            number: call.number.clone(),
            name: call.name.clone(),
        })
    };
    let current = state.status.is_in_call().then(|| CallStateUpdate {
        status: state.status,
        incoming: state.incoming,
        number: state.number.clone(),
        name: state.name.clone(),
    });
    current
        .into_iter()
        .chain(other(&state.held, CallStatus::Held))
        .chain(other(&state.waiting, CallStatus::Incoming))
        .collect()
}

/// While the pedal is locked the truck shows that there is a call, and not with whom.
fn without_name(call: &mut CallStateUpdate) {
    (call.name, call.number) = (None, None);
}

/// Reports changes until the link ends.
pub async fn run(hub: Arc<Hub>, commands: mpsc::Sender<Iap2Command>) {
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut told = Vec::new();
    let mut playing: Option<(NowPlayingUpdate, Instant)> = None;
    let mut player = None;
    loop {
        tick.tick().await;
        let (state, track, shut) = hub.read(|s| {
            let shut = s.pedal_lock.shut;
            (
                s.call.clone(),
                now_playing(s, unix_ms()).filter(|_| !shut),
                shut,
            )
        });
        let mut now = calls(&state);
        if shut {
            now.iter_mut().for_each(without_name);
        }
        if now != told {
            told = now.clone();
            if commands.send(Iap2Command::Calls(now)).await.is_err() {
                return;
            }
        }
        let (source, track) = match (&playing, track) {
            // Nothing was told yet, so there is nothing to clear.
            (None, None) => continue,
            (_, Some((source, track))) => (Some(source), track),
            (_, None) => (None, NowPlayingUpdate::default()),
        };
        // The same song may go on at another player. What the car made of the old one is not
        // known, so it gets the song and its time again.
        let other = std::mem::replace(&mut player, source) != source;
        if other {
            tracing::info!(player = ?source, "another player for the car's now playing");
        }
        let last = playing.as_ref().filter(|_| !other);
        if let Some((last, at)) = last
            && !is_news(last, &track, at.elapsed())
        {
            let Some(time) = new_time(last, &track) else {
                continue;
            };
            playing = Some((track, Instant::now()));
            if commands.send(Iap2Command::PlayingTime(time)).await.is_err() {
                return;
            }
            continue;
        }
        let mut update = track.clone();
        if last.is_none_or(|(last, _)| !same_song(last, &track)) {
            // Without a time the car would go on with that of the song before.
            update.position_ms.get_or_insert(0);
        }
        playing = Some((track, Instant::now()));
        if commands
            .send(Iap2Command::NowPlaying(update))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// How often the demo route looks at the speed.
const DEMO_STEP: Duration = Duration::from_millis(200);
/// Seconds to each turn of the demo route.
const DEMO_LEG_S: u32 = 11;
/// What the distance falls by each second.
const DEMO_SPEED: u32 = 50;
/// The end of the demo route: five turns and 5 s at the destination.
const DEMO_S: u32 = 60;
const DEMO_TURNS: [(TurnKind, &str); 5] = [
    (TurnKind::Straight, "TEST Straight"),
    (TurnKind::Left, "TEST Left"),
    (TurnKind::Right, "TEST Right"),
    (TurnKind::Roundabout { exit: 2 }, "TEST Exit 2"),
    (TurnKind::Arrive, "TEST Arrive"),
];

/// Below this the car stands still, m/s.
const STILL_MPS: f32 = 0.3;
/// A speed older than this is not known, ms.
const SPEED_MAX_AGE_MS: u64 = 3_000;

/// `true` only when the speed is known to be zero.
fn stands_still(vehicle: &VehicleState, now: Stamp) -> bool {
    vehicle
        .speed_mps
        .is_some_and(|v| v.is_fresh(now, SPEED_MAX_AGE_MS) && v.value < STILL_MPS)
}

/// The demo route `second` seconds after its start; `None` when it is over.
fn demo_route(second: u32, arrival: u64) -> Option<Guidance> {
    if second >= DEMO_S {
        return None;
    }
    let leg = DEMO_LEG_S * DEMO_SPEED;
    let last = DEMO_TURNS.len() - 1;
    let passed = (second / DEMO_LEG_S) as usize;
    let arrived = passed > last;
    let at = passed.min(last);
    let metres = if arrived {
        0
    } else {
        leg - second % DEMO_LEG_S * DEMO_SPEED
    };
    let turns = DEMO_TURNS[at..].iter().map(|(kind, road)| Turn {
        kind: *kind,
        road: Some((*road).into()),
        metres: Some(leg),
    });
    let road = at.checked_sub(1).map_or("TEST Start", |i| DEMO_TURNS[i].1);
    Some(Guidance {
        state: if arrived {
            GuidanceState::Arrived
        } else {
            GuidanceState::Active
        },
        app: None,
        road: Some(road.into()),
        destination: Some("TEST Arrive".into()),
        turns: turns.collect(),
        metres_to_turn: Some(metres),
        metres_left: Some(metres + leg * (last - at) as u32),
        seconds_left: Some(u64::from((DEMO_S - 5).saturating_sub(second))),
        arrival: Some(arrival),
    })
}

/// Shows the demo route once, from when the car wants turns and stands still, and
/// `ready` says that they can go out.
/// It ends at the first movement, and when the speed is no longer known.
pub async fn demo(
    vehicle: VehicleBus,
    ready: impl Fn() -> bool,
    wanted: watch::Receiver<bool>,
    routes: watch::Sender<Option<Guidance>>,
) {
    let still = || vehicle.read(|v| stands_still(v, Stamp::now()));
    let mut tick = tokio::time::interval(DEMO_STEP);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if *wanted.borrow() && ready() && still() {
            break;
        }
    }
    tracing::info!("the demo route starts");
    let start = tokio::time::Instant::now();
    let arrival = unix_ms() / 1_000 + u64::from(DEMO_S - 5);
    let mut told = None;
    loop {
        let second = start.elapsed().as_secs() as u32;
        let route = demo_route(second, arrival).filter(|_| still());
        let over = route.is_none();
        if over || told != Some(second) {
            routes.send_replace(route);
        }
        if over {
            tracing::info!(second, "the demo route is over");
            return;
        }
        told = Some(second);
        tick.tick().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::{DataSource, VehicleReading, VehicleSample};

    fn drive(vehicle: &VehicleBus, mps: f32) {
        let sample = VehicleSample::SpeedMps(mps);
        vehicle.apply(&VehicleReading::now(DataSource::Iap2Location, sample));
    }

    /// The demo with a car that wants turns.
    fn demo_rig() -> (
        VehicleBus,
        watch::Sender<bool>,
        watch::Receiver<Option<Guidance>>,
    ) {
        let vehicle = VehicleBus::new(5_000);
        let (wanted, wants) = watch::channel(true);
        let (routes, told) = watch::channel(None);
        tokio::spawn(demo(vehicle.clone(), || true, wants, routes));
        (vehicle, wanted, told)
    }

    async fn route(told: &mut watch::Receiver<Option<Guidance>>) -> Option<Guidance> {
        told.changed().await.unwrap();
        told.borrow_and_update().clone()
    }

    #[tokio::test(start_paused = true)]
    async fn the_demo_shows_every_turn_in_a_minute_and_ends() {
        let (vehicle, _wanted, mut told) = demo_rig();
        drive(&vehicle, 0.0);
        let mut kinds = Vec::new();
        let first = route(&mut told).await.unwrap();
        let start = tokio::time::Instant::now();
        let mut next = Some(first);
        while let Some(shown) = next {
            let names = shown.turns.iter().map(|t| &t.road).chain([&shown.road]);
            for name in names.chain([&shown.destination]) {
                assert!(name.as_ref().unwrap().starts_with("TEST"));
            }
            assert!(shown.metres_to_turn.unwrap() <= 550);
            if kinds.last() != Some(&shown.turns[0].kind) {
                kinds.push(shown.turns[0].kind);
            }
            if shown.state == GuidanceState::Arrived {
                assert_eq!(shown.metres_left, Some(0));
            }
            next = route(&mut told).await;
        }
        assert_eq!(kinds, DEMO_TURNS.map(|(kind, _)| kind));
        assert_eq!(start.elapsed().as_secs(), 60);
        assert!(told.changed().await.is_err(), "it runs once");
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_movement_ends_the_demo() {
        let (vehicle, _wanted, mut told) = demo_rig();
        drive(&vehicle, 0.0);
        for _ in 0..5 {
            assert!(route(&mut told).await.is_some());
        }
        drive(&vehicle, 0.5);
        let moved = tokio::time::Instant::now();
        assert_eq!(route(&mut told).await, None);
        assert!(moved.elapsed() <= DEMO_STEP);
        drive(&vehicle, 0.0);
        assert!(told.changed().await.is_err(), "it does not come back");
    }

    #[tokio::test(start_paused = true)]
    async fn the_demo_waits_for_the_question_and_for_a_known_speed_of_zero() {
        let (vehicle, wanted, mut told) = demo_rig();
        let minute = Duration::from_secs(60);
        let quiet = tokio::time::timeout(minute, told.changed());
        assert!(quiet.await.is_err(), "the speed is not known");
        drive(&vehicle, 10.0);
        let quiet = tokio::time::timeout(minute, told.changed());
        assert!(quiet.await.is_err(), "the car drives");
        wanted.send_replace(false);
        drive(&vehicle, 0.0);
        let quiet = tokio::time::timeout(minute, told.changed());
        assert!(quiet.await.is_err(), "the car did not ask");
        wanted.send_replace(true);
        assert!(route(&mut told).await.is_some());
    }

    #[test]
    fn an_old_speed_is_no_speed() {
        let vehicle = VehicleBus::new(5_000);
        drive(&vehicle, 0.0);
        let now = Stamp::now();
        let later = Stamp::new(now.mono_ms + SPEED_MAX_AGE_MS + 1, now.unix_ms);
        assert!(vehicle.read(|v| stands_still(v, now)));
        assert!(!vehicle.read(|v| stands_still(v, later)));
    }

    fn at(position_ms: u32, playing: bool) -> NowPlayingUpdate {
        NowPlayingUpdate {
            title: "Song".into(),
            position_ms: Some(position_ms),
            playing,
            ..NowPlayingUpdate::default()
        }
    }

    #[test]
    fn a_running_track_is_told_once_and_a_jump_again() {
        let ten = Duration::from_secs(10);
        assert!(!is_news(&at(0, true), &at(10_400, true), ten));
        assert!(is_news(&at(0, true), &at(60_000, true), ten));
        assert!(is_news(&at(0, true), &at(10_000, false), ten));
        assert!(!is_news(&at(500, false), &at(500, false), ten));
    }

    #[test]
    fn every_second_is_told_and_a_small_step_back_is_not() {
        for (then, now, told) in [
            (0, 900, None),
            (900, 1_100, Some(1_100)),
            (14_390, 15_400, Some(15_400)),
            (12_010, 11_990, None),
            (12_900, 11_100, Some(11_100)),
        ] {
            assert_eq!(new_time(&at(then, true), &at(now, true)), told);
        }
        let unknown = NowPlayingUpdate::default();
        assert_eq!(new_time(&unknown, &unknown), None);
    }

    /// The display in the truck stood still at the first time it got.
    #[tokio::test(start_paused = true)]
    async fn the_time_goes_out_for_every_second_of_a_song_and_not_in_a_pause() {
        use carlink_core::{CoreEvent, apps::NowPlaying};
        let hub = Hub::new(20);
        let (tell, mut told) = mpsc::channel(16);
        tokio::spawn(run(hub.clone(), tell));
        let plays = |position_ms, playing| {
            let now = NowPlaying {
                title: "Song".into(),
                duration_ms: Some(200_000),
                position_ms: Some(position_ms),
                playing,
                updated_unix_ms: unix_ms(),
                ..NowPlaying::default()
            };
            hub.on_core(CoreEvent::NowPlaying(Some(Arc::new(now))));
        };
        // The clock of the song is the real one, so the test moves the song itself.
        let mut heard = Vec::new();
        for (second, playing) in (14..20).map(|s| (s, true)).chain([(20, false); 5]) {
            plays(second * 1_000 + 100, playing);
            tokio::time::sleep(Duration::from_secs(1)).await;
            while let Ok(command) = told.try_recv() {
                heard.push(match command {
                    Iap2Command::NowPlaying(now) => {
                        ("song", now.position_ms.unwrap() / 1_000, now.playing)
                    }
                    Iap2Command::PlayingTime(ms) => ("time", ms / 1_000, true),
                    other => panic!("{other:?}"),
                });
            }
        }
        let mut wanted = vec![("song", 14, true)];
        wanted.extend((15..20).map(|s| ("time", s, true)));
        wanted.push(("song", 20, false));
        assert_eq!(heard, wanted);
    }

    #[test]
    fn the_car_is_told_about_every_call() {
        assert_eq!(calls(&CallState::default()), []);
        let party = |number: &str, incoming| {
            Some(WaitingCall {
                number: Some(number.into()),
                name: None,
                incoming,
            })
        };
        let state = CallState {
            status: CallStatus::Active,
            incoming: true,
            number: Some("1".into()),
            held: party("2", false),
            waiting: party("3", true),
            ..CallState::default()
        };
        let told: Vec<_> = calls(&state)
            .into_iter()
            .map(|c| (c.number.unwrap(), c.status, c.incoming))
            .collect();
        assert_eq!(
            told,
            [
                ("1".into(), CallStatus::Active, true),
                ("2".into(), CallStatus::Held, false),
                ("3".into(), CallStatus::Incoming, true),
            ]
        );
    }
}
