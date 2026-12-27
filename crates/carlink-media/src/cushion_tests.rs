use super::*;

/// Frames of one tick of the player, 10 ms.
const TICK: usize = 480;
/// What `pw-cat` hands on at once, and one cycle of the sound server.
const PORTION: usize = 1_024;
const CYCLE: usize = 256;

/// Made-up music that never pauses.
fn music(at: usize) -> Frame {
    let t = at as f64 / SECOND as f64 * 2.0 * PI;
    let left = 6_000.0 * (t * 220.0).sin() + 3_000.0 * (t * 1_330.0).sin();
    let right = 6_000.0 * (t * 330.0).cos() + 2_000.0 * (t * 2_210.0).sin();
    [left as i16, right as i16]
}

/// Frames in a row that nobody hears, each as (where, how long).
fn holes(out: &[i16]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut run = 0;
    for (i, frame) in out.as_chunks::<2>().0.iter().enumerate() {
        if loudness(*frame) <= ZERO {
            run += 1;
            continue;
        }
        if run >= HOLE.0 {
            found.push((i - run, run));
        }
        run = 0;
    }
    found
}

/// The largest step from one sample to the next.
fn click(out: &[i16]) -> i32 {
    let left: Vec<i32> = out.iter().step_by(2).map(|s| i32::from(*s)).collect();
    left.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .max()
        .unwrap_or(0)
}

/// Steps in the music itself stay below this.
const SMOOTH: i32 = 900;

/// The receive buffer of PipeWire 1.4.2 in small: it begins again only when its target is
/// there, and gives silence until then. The target follows the latest packet.
struct Server {
    waits: usize,
    next: usize,
    target: usize,
    buffering: bool,
}

impl Server {
    fn new() -> Self {
        Self {
            waits: 0,
            next: 0,
            target: 20 * PER_MS,
            buffering: true,
        }
    }

    fn cycle(&mut self, out: &mut Vec<i16>) {
        self.buffering &= self.waits < self.target;
        let given = if self.buffering {
            0
        } else {
            self.waits.min(CYCLE)
        };
        for i in 0..CYCLE {
            out.extend(if i < given {
                music(self.next + i)
            } else {
                SILENT
            });
        }
        self.next += given;
        self.waits -= given;
        self.buffering |= given < CYCLE;
    }
}

/// Music from the phone through the sound server and the cushion. `late(ms)` tells whether
/// the radio is stuck at that time. Returns what the cushion gave, from its first sound on.
fn drive(cushion: &mut Cushion, seconds: usize, late: impl Fn(usize) -> bool) -> Vec<i16> {
    let mut server = Server::new();
    let (mut sent, mut arrived) = (0, 0);
    let mut recorded = Vec::new();
    let mut out = Vec::new();
    for cycle in 1..=seconds * SECOND / CYCLE {
        let now = cycle * CYCLE;
        // Packets of 640 frames; the ones that are held up come all at once.
        while sent + 640 <= now {
            sent += 640;
        }
        if !late(now / PER_MS) {
            server.waits += sent - arrived;
            arrived = sent;
        }
        server.cycle(&mut recorded);
        if recorded.len() >= PORTION * 2 {
            cushion.push(&recorded);
            recorded.clear();
        }
        while out.len() / 2 + TICK <= now {
            out.extend(cushion.pull(TICK));
        }
    }
    let first = out.iter().position(|s| *s != 0).unwrap_or(out.len());
    out.split_off(first - first % 2)
}

fn stuck(from: usize, length: usize) -> impl Fn(usize) -> bool {
    move |ms| (from..from + length).contains(&ms)
}

#[test]
fn undisturbed_music_goes_through_as_it_is() {
    let mut cushion = Cushion::new(200);
    let mut out = Vec::new();
    for block in 0..500 {
        let frames = (block * TICK..(block + 1) * TICK).flat_map(music);
        cushion.push(&frames.collect::<Vec<_>>());
        out.extend(cushion.pull(TICK));
    }
    let silent = (200 * PER_MS - TICK) * 2;
    assert!(out[..silent].iter().all(|s| *s == 0), "it gathers first");
    let same = (0..450 * TICK).flat_map(music).skip(FADE * 2);
    let given = out[silent..].iter().skip(FADE * 2).copied();
    assert!(given.zip(same).all(|(a, b)| a == b));
    assert!(!cushion.take_stats().trouble());
}

#[test]
fn without_a_cushion_the_server_leaves_holes() {
    // What the following tests take away.
    let mut server = Server::new();
    let mut out = Vec::new();
    for cycle in 0..400 {
        let on_time = !(100..130).contains(&cycle);
        if on_time {
            server.waits += CYCLE * if cycle == 130 { 31 } else { 1 };
        }
        server.cycle(&mut out);
    }
    let found = holes(&out);
    assert_eq!(found.len(), 2, "the start and the stall: {found:?}");
}

#[test]
fn a_late_packet_is_not_heard() {
    for length in [30, 60, 100, 150] {
        let mut cushion = Cushion::new(200);
        let out = drive(&mut cushion, 8, stuck(4_000, length));
        assert_eq!(holes(&out), [], "{length} ms late");
        let stats = cushion.take_stats();
        assert_eq!((stats.mended, stats.gaps), (1, 0), "{length} ms: {stats:?}");
        assert!(click(&out) < SMOOTH, "{length} ms: {}", click(&out));
        assert_eq!(cushion.length_ms(), 200, "nobody heard it");
    }
}

#[test]
fn it_is_whole_again_before_the_next_late_packet() {
    let mut cushion = Cushion::new(200);
    // Twice, 50 s apart.
    let late = |ms: usize| ms > 10_000 && (0..100).contains(&(ms % 50_000));
    let out = drive(&mut cushion, 140, late);
    assert_eq!(holes(&out), []);
    let level = cushion.level_ms();
    assert!((150..=250).contains(&level), "{level} ms wait at the end");
}

#[test]
fn a_very_late_packet_is_one_soft_pause_and_the_next_one_is_not_heard() {
    let mut cushion = Cushion::new(200);
    // The server keeps what it had to wait for, so the second one has to be longer.
    let late = |ms: usize| (4_000..4_300).contains(&ms) || (70_000..70_500).contains(&ms);
    let out = drive(&mut cushion, 75, late);
    let found = holes(&out);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(click(&out) < SMOOTH, "{}", click(&out));
    let stats = cushion.take_stats();
    assert_eq!((stats.mended, stats.gaps), (1, 1), "{stats:?}");
    assert!((300..=400).contains(&cushion.length_ms()));
}

#[test]
fn a_recording_that_is_late_is_not_heard_either() {
    for (stall, heard) in [(20, 0), (60, 0), (150, 0), (400, 1)] {
        let mut cushion = Cushion::new(200);
        let (mut sent, mut out) = (0, Vec::new());
        for tick in 0..2_000 {
            // Nothing arrives, and then all of it.
            if !(300..300 + stall / 10).contains(&tick) {
                let until = (tick + 1) * TICK;
                cushion.push(&(sent..until).flat_map(music).collect::<Vec<_>>());
                sent = until;
            }
            out.extend(cushion.pull(TICK));
        }
        let first = out.iter().position(|s| *s != 0).unwrap();
        assert_eq!(holes(&out[first..]).len(), heard, "{stall} ms");
        assert!(click(&out) < SMOOTH, "{stall} ms: {}", click(&out));
        let stats = cushion.take_stats();
        assert_eq!(stats.gaps as usize, heard, "{stall} ms: {stats:?}");
        assert!(cushion.level_ms() <= cushion.length_ms() + 60);
    }
}

#[test]
fn two_clocks_that_do_not_run_alike_leave_no_hole_and_no_growing_delay() {
    // 0.24 % for five minutes is as much as 0.02 % in an hour: 720 ms.
    for ahead in [1.0024, 0.9976] {
        let mut cushion = Cushion::new(200);
        let (mut sent, mut heard) = (0, false);
        let block: Vec<i16> = (0..SECOND).flat_map(music).collect();
        for tick in 1..=30_000usize {
            let until = (tick as f64 * TICK as f64 * ahead) as usize;
            while sent < until {
                let from = sent % SECOND;
                let to = (from + until - sent).min(SECOND);
                cushion.push(&block[from * 2..to * 2]);
                sent += to - from;
            }
            cushion.pull(TICK);
            heard |= cushion.is_playing();
            assert!(!heard || cushion.is_playing(), "{ahead}: dry at {tick}");
            let level = cushion.level_ms();
            assert!(!heard || (120..=280).contains(&level), "{ahead}: {level}");
        }
        assert!(!cushion.take_stats().trouble());
    }
}

#[test]
fn the_change_of_speed_leaves_the_tone_clean() {
    let mut cushion = Cushion::new(200);
    let tone = |at: usize| {
        let s = (at as f64 / SECOND as f64 * 2.0 * PI * 3_000.0).sin() * 10_000.0;
        [s as i16; 2]
    };
    cushion.push(&(0..15_000).flat_map(tone).collect::<Vec<_>>());
    (cushion.bend, cushion.correcting) = (BEND, true);
    let out: Vec<f64> = cushion
        .pull(12_000)
        .iter()
        .step_by(2)
        .map(|s| f64::from(*s))
        .collect();
    // A clean sine keeps x[n-1] + x[n+1] = 2 cos(w) x[n].
    let w = 2.0 * PI * 3_000.0 * (1.0 + BEND) / SECOND as f64;
    let worst = out[FADE..11_000]
        .windows(3)
        .map(|x| (x[0] + x[2] - 2.0 * w.cos() * x[1]).abs())
        .fold(0.0, f64::max);
    assert!(worst < 20.0, "{worst}");
}

#[test]
fn a_pause_of_the_song_stays_a_pause() {
    // It fades out in 20 ms, is silent for 300 ms, and starts with full strength.
    let quiet = 100 * TICK..130 * TICK;
    let song = |at: usize| {
        let left = quiet.start.saturating_sub(at);
        if quiet.contains(&at) {
            return SILENT;
        }
        let part = if left > 0 && left < 20 * PER_MS {
            left as f32 / (20 * PER_MS) as f32
        } else {
            1.0
        };
        music(at).map(|s| (f32::from(s) * part) as i16)
    };
    let mut cushion = Cushion::new(200);
    let mut out = Vec::new();
    for block in 0..400 {
        cushion.push(
            &(block * TICK..(block + 1) * TICK)
                .flat_map(song)
                .collect::<Vec<_>>(),
        );
        out.extend(cushion.pull(TICK));
    }
    let first = out.iter().position(|s| *s != 0).unwrap();
    let found = holes(&out[first..]);
    assert_eq!(found.len(), 1);
    assert!((290..=325).contains(&(found[0].1 / PER_MS)), "{found:?}");
    assert!(!cushion.take_stats().trouble());
}

#[test]
fn a_long_silence_costs_nothing_and_the_end_is_no_hole() {
    let mut cushion = Cushion::new(200);
    let push = |cushion: &mut Cushion, sound: bool, from: usize| {
        let frames = (from * TICK..(from + 1) * TICK).flat_map(|at| match sound {
            true => music(at),
            false => SILENT,
        });
        cushion.push(&frames.collect::<Vec<_>>());
        cushion.pull(TICK)
    };
    for block in 0..200 {
        push(&mut cushion, true, block);
    }
    // The phone is paused for a minute, and goes on.
    for block in 0..6_000 {
        push(&mut cushion, false, block);
    }
    assert!((170..=240).contains(&cushion.level_ms()));
    for block in 0..200 {
        push(&mut cushion, true, block);
    }
    // Nothing more comes: what waits is still played.
    let rest = cushion.pull(SECOND * 5);
    assert!(rest[..150 * PER_MS * 2].iter().any(|s| *s != 0));
    assert!(!cushion.is_playing());
    let stats = cushion.take_stats();
    assert_eq!(stats.gaps, 0, "{stats:?}");
    // The next song gathers again, the whole cushion.
    for _ in 0..30 {
        push(&mut cushion, true, 0);
    }
    assert!(cushion.is_playing() && cushion.level_ms() > 150);
}

#[test]
fn it_stops_at_once_and_softly() {
    let mut cushion = Cushion::new(200);
    cushion.push(&(0..SECOND / 2).flat_map(music).collect::<Vec<_>>());
    let mut out = cushion.pull(TICK);
    let end = cushion.finish();
    assert_eq!(end.len() / 2, FADE, "5 ms");
    out.extend(end);
    assert!(click(&out) < SMOOTH && out[out.len() - 2].abs() < 200);
    assert_eq!(cushion.level_ms(), 0);
    assert!(cushion.pull(TICK).iter().all(|s| *s == 0));
    assert!(cushion.finish().is_empty());
}

#[test]
fn a_short_sound_is_played_too() {
    let mut cushion = Cushion::new(200);
    cushion.pull(SECOND * 3);
    cushion.push(&(0..TICK * 5).flat_map(music).collect::<Vec<_>>());
    let early = cushion.pull(200 * PER_MS);
    assert!(early.iter().all(|s| *s == 0), "more may come");
    assert!(cushion.pull(SECOND).iter().any(|s| *s != 0));
}

#[test]
fn a_flood_does_not_make_it_late() {
    let mut cushion = Cushion::new(200);
    cushion.push(&(0..SECOND * 3).flat_map(music).collect::<Vec<_>>());
    assert!(cushion.level_ms() <= 600);
    assert!(cushion.take_stats().cut_ms > 2_000);
}

#[test]
fn it_gets_shorter_again_when_it_is_calm() {
    let mut cushion = Cushion::new(200);
    cushion.target = 220 * PER_MS;
    // Four minutes and 50 seconds later.
    cushion.calm = 290;
    let block: Vec<i16> = (0..SECOND).flat_map(music).collect();
    let mut lengths = Vec::new();
    for second in 0..75 {
        for tick in 0..100 {
            cushion.push(&block[tick * TICK * 2..(tick + 1) * TICK * 2]);
            cushion.pull(TICK);
        }
        if second % 25 == 0 {
            lengths.push(cushion.length_ms());
        }
    }
    assert_eq!(lengths, [220, 210, 200]);
    assert!((180..=225).contains(&cushion.level_ms()));
    assert_eq!(cushion.take_stats().gaps, 0);
}
