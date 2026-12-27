//! The music of the phone on its way to the media sink, with a cushion
//! ([`carlink_media::cushion`]) in between.
//!
//! The media sink runs on the clock of the system, so this plays by that clock and keeps only
//! [`LEAD`] in the pipe behind it. What waits here can be dropped at once, what is in the pipe
//! cannot, and is kept short for this player ([`LocalAudio::playback_short`]): when it falls
//! behind, the sound waits here, where the cushion evens it out. Calls and the assistant do not
//! come this way.

use std::sync::Arc;
use std::time::Duration;

use carlink_core::{AudioFormat, LocalAudio, PcmChunk};
use carlink_media::cushion::Cushion;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::time::{Instant, MissedTickBehavior};

/// Blocks on their way to the cushion.
const QUEUE: usize = 64;
const TICK: Duration = Duration::from_millis(10);
/// Frames of one block, and of a millisecond.
const BLOCK: usize = 480;
const PER_MS: u64 = 48;
/// So much is given to the player before it is needed: this thread may wake up late.
const LEAD: Duration = Duration::from_millis(40);
/// Trouble is written into the log this often.
const REPORT: Duration = Duration::from_secs(60);

/// Opens the way to `sink`. The sound stops, without a click, as soon as the sender is
/// dropped; the sender finds out when the player has gone. With `cushion_ms` 0 the blocks go
/// to the player as they come.
pub async fn open(
    runtime: &Handle,
    graph: &Arc<dyn LocalAudio>,
    sink: &str,
    cushion_ms: u32,
) -> Option<mpsc::Sender<PcmChunk>> {
    let (graph, sink) = (graph.clone(), sink.to_owned());
    // There the player gets the priority of the sound.
    let opened = runtime.spawn(async move {
        if cushion_ms == 0 {
            graph.playback(&sink, AudioFormat::MEDIA).await
        } else {
            graph.playback_short(&sink, AudioFormat::MEDIA).await
        }
    });
    let player = opened.await.ok()?.ok()?;
    if cushion_ms == 0 {
        return Some(player);
    }
    let (blocks, waiting) = mpsc::channel(QUEUE);
    runtime.spawn(run(Cushion::new(cushion_ms), waiting, player));
    Some(blocks)
}

async fn run(
    mut cushion: Cushion,
    mut blocks: mpsc::Receiver<PcmChunk>,
    player: mpsc::Sender<PcmChunk>,
) {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // When the first frame was given to the player, and how many since.
    let mut given: Option<(Instant, u64)> = None;
    let mut slow = Duration::ZERO;
    let mut report = Instant::now() + REPORT;
    loop {
        tokio::select! {
            // What has arrived counts before what is to be played.
            biased;
            block = blocks.recv() => match block {
                Some(block) => cushion.push(&block.samples),
                None => break,
            },
            () = player.closed() => break,
            _ = tick.tick() => {
                if !give(&mut cushion, &player, &mut given, &mut slow) {
                    break;
                }
                if Instant::now() >= report {
                    report += REPORT;
                    log(&mut cushion, &mut slow);
                }
            }
        }
    }
    let end = cushion.finish();
    if !end.is_empty() {
        let end = PcmChunk::new(AudioFormat::MEDIA, end);
        let _ = player.send_timeout(end, LEAD * 2).await;
    }
    log(&mut cushion, &mut slow);
}

/// Gives the player what is due now. `false` when it has gone. `slow` grows by what it did not
/// take in time.
fn give(
    cushion: &mut Cushion,
    player: &mpsc::Sender<PcmChunk>,
    given: &mut Option<(Instant, u64)>,
    slow: &mut Duration,
) -> bool {
    let now = Instant::now();
    let Some((began, frames)) = given else {
        // The player starts meanwhile. Silence that it got now would make all that follows late.
        let first = cushion.pull(BLOCK);
        if !cushion.is_playing() {
            return !player.is_closed();
        }
        let lead = LEAD.as_millis() as usize * PER_MS as usize;
        *given = Some((now, BLOCK as u64));
        return [vec![0; lead * 2], first].into_iter().all(|samples| {
            let sent = player.try_send(PcmChunk::new(AudioFormat::MEDIA, samples));
            !matches!(sent, Err(TrySendError::Closed(_)))
        });
    };
    let behind = |began: Instant, frames: u64| {
        let gone = now.saturating_duration_since(began);
        gone.saturating_sub(Duration::from_millis(frames / PER_MS))
    };
    // So late that the player ran out of sound: it is not made up for, or what is in the pipe
    // would grow each time.
    let late = behind(*began, *frames).saturating_sub(LEAD);
    *began += late;
    while behind(*began, *frames) >= TICK {
        let Ok(place) = player.try_reserve() else {
            // It does not take the sound as fast as it should. That waits here.
            *began += TICK;
            *slow += TICK;
            return !player.is_closed();
        };
        place.send(PcmChunk::new(AudioFormat::MEDIA, cushion.pull(BLOCK)));
        *frames += BLOCK as u64;
    }
    true
}

fn log(cushion: &mut Cushion, slow: &mut Duration) {
    let slow = std::mem::take(slow);
    if !slow.is_zero() {
        tracing::info!(
            slow_ms = slow.as_millis() as u64,
            level_ms = cushion.level_ms(),
            "the player of the phone's music fell behind"
        );
    }
    let stats = cushion.take_stats();
    if stats.trouble() {
        tracing::info!(
            heard = stats.gaps,
            heard_ms = stats.gaps_ms,
            longest_ms = stats.longest_ms,
            mended = stats.mended,
            mended_ms = stats.mended_ms,
            cut_ms = stats.cut_ms,
            lowest_ms = stats.lowest_ms,
            cushion_ms = cushion.length_ms(),
            "holes in the sound of the phone"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Loud all the time, never silent.
    fn block() -> PcmChunk {
        PcmChunk::new(AudioFormat::MEDIA, vec![9_000; BLOCK * 2])
    }

    /// Everything that the player got.
    fn heard(player: &mut mpsc::Receiver<PcmChunk>) -> Vec<i16> {
        let mut all = Vec::new();
        while let Ok(chunk) = player.try_recv() {
            all.extend(chunk.samples);
        }
        all
    }

    fn ms(samples: usize) -> usize {
        samples / 2 / PER_MS as usize
    }

    fn start() -> (mpsc::Sender<PcmChunk>, mpsc::Receiver<PcmChunk>) {
        let (blocks, waiting) = mpsc::channel(QUEUE);
        let (player, played) = mpsc::channel(1_000);
        tokio::spawn(run(Cushion::new(200), waiting, player));
        (blocks, played)
    }

    async fn play(blocks: &mpsc::Sender<PcmChunk>, count: usize) {
        for _ in 0..count {
            blocks.send(block()).await.unwrap();
            tokio::time::sleep(TICK).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_plays_by_the_clock_and_stops_at_once() {
        let (blocks, mut played) = start();
        play(&blocks, 15).await;
        assert!(heard(&mut played).is_empty(), "the player starts empty");
        play(&blocks, 185).await;
        let sound = heard(&mut played);
        let silent = sound.iter().position(|s| *s != 0).unwrap();
        assert_eq!(ms(silent), 40, "the lead");
        assert!(
            (1_780..=1_860).contains(&ms(sound.len())),
            "{}",
            ms(sound.len())
        );
        assert!(sound[silent + 1_000..].iter().all(|s| *s == 9_000));

        // The assistant, a call, or another player: 200 ms still wait here.
        drop(blocks);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let rest = heard(&mut played);
        assert!(ms(rest.len()) <= 15, "{} ms more", ms(rest.len()));
        assert!(rest.last().unwrap().abs() < 100);
        assert!(played.is_closed(), "and the player may go");
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_recording_is_not_heard_and_adds_no_delay() {
        let (blocks, mut played) = start();
        play(&blocks, 100).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        for _ in 0..15 {
            blocks.send(block()).await.unwrap();
        }
        play(&blocks, 100).await;
        let sound = heard(&mut played);
        let first = sound.iter().position(|s| *s != 0).unwrap();
        assert!(sound[first + 1_000..].iter().all(|s| *s == 9_000));
        assert!((1_900..=2_010).contains(&ms(sound.len())));
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_that_loses_time_adds_no_delay_for_good() {
        let (blocks, waiting) = mpsc::channel(QUEUE);
        // As `playback_short` does it: 4 blocks, and 60 ms in the pipe.
        let (player, mut played) = mpsc::channel(4);
        tokio::spawn(run(Cushion::new(200), waiting, player));
        let mut pipe = std::collections::VecDeque::new();
        // It loses 2 ms every second, for 2 minutes: 240 ms together. Each block of the phone
        // is a little louder than the last, so what is played tells how old it is.
        for block in 0..12_000_i16 {
            let sound = PcmChunk::new(AudioFormat::MEDIA, vec![1_000 + block; BLOCK * 2]);
            blocks.send(sound).await.unwrap();
            tokio::time::sleep(TICK).await;
            while pipe.len() < 60 * 96
                && let Ok(chunk) = played.try_recv()
            {
                pipe.extend(chunk.samples);
            }
            let lost = if block % 100 == 0 { 2 * 96 } else { 0 };
            let part = pipe.len().min(BLOCK * 2 - lost);
            let last = pipe.drain(..part).next_back().unwrap_or(0);
            let late = i32::from(block + 1_000 - last) * 10;
            // 200 ms in the cushion, up to 110 behind it, and what the speed evens out.
            assert!(block < 100 || late <= 350, "{late} ms, block {block}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_that_takes_nothing_does_not_pile_the_sound_up() {
        let (blocks, waiting) = mpsc::channel(QUEUE);
        let (player, mut played) = mpsc::channel(16);
        let task = tokio::spawn(run(Cushion::new(200), waiting, player));
        play(&blocks, 500).await;
        assert!(ms(heard(&mut played).len()) <= 200);
        // It goes on, with a short cushion again.
        for _ in 0..100 {
            play(&blocks, 1).await;
            heard(&mut played);
        }
        drop(played);
        tokio::time::sleep(TICK * 2).await;
        assert!(task.is_finished() && blocks.is_closed());
    }
}
