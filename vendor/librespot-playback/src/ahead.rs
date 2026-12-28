//! The store of tracks that were loaded long before they are played, and of the last ones that
//! were played. It takes the time and gives the work, so it is tested without a network.

use std::{
    future::Future,
    mem,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use crate::core::SpotifyUri;

/// Why a track is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Missing {
    /// Nobody has it: asking again does not help.
    NotThere,
    /// The network or the server did not answer, so it is asked for again.
    NoAnswer,
}

pub(crate) type Load<S> = Pin<Box<dyn Future<Output = Result<S, Missing>> + Send>>;

/// A track whose file is fetched in pieces.
pub(crate) trait Pieces {
    /// Bytes.
    fn size(&self) -> usize;
    fn duration(&self) -> Duration;
    /// The bytes that are there from the start on without a gap.
    fn here(&self) -> usize;
    fn ask(&self, start: usize, length: usize);
    /// From now on nothing is fetched that was not asked for.
    fn only_what_is_asked(&self);

    fn is_all_here(&self) -> bool {
        self.here() >= self.size()
    }
}

/// How much is loaded ahead.
pub struct AheadLimits {
    /// Minutes of music after the track that plays.
    pub minutes: u32,
    /// Tracks after the one that plays.
    pub tracks: usize,
    /// Bytes, with the track that plays and the ones that were played.
    pub bytes: u64,
    /// The memory that is free, in bytes; `None` when nobody can tell.
    pub memory: Option<Box<dyn Fn() -> Option<u64> + Send>>,
}

impl Default for AheadLimits {
    fn default() -> Self {
        Self {
            minutes: 60,
            tracks: 6,
            bytes: 128 << 20,
            memory: None,
        }
    }
}

const PIECE: usize = 1 << 20;
/// A piece of which nothing comes is asked for again after this.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// Without another piece for this long, the file is given up and opened anew.
const STANDS_STILL: Duration = Duration::from_secs(25);
/// Opening a track may take this long. A network that went away may never answer.
const LOAD_LIMIT: Duration = Duration::from_secs(45);
/// A track that failed waits this long; the ones after it come first.
const TRY_AGAIN: Duration = Duration::from_secs(30);
/// How long everything waits after the first failures in a row.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
/// These come as fast as they can, the ones after them with pauses: the maps, the calls and
/// the servers want something too.
const AT_ONCE: usize = 3;
const PAUSE_OF_LOADS: Duration = Duration::from_secs(2);
const PAUSE_OF_PIECES: Duration = Duration::from_secs(2);
/// Tracks that were played and stay for the way back.
const KEPT: usize = 4;
/// Below the first nothing more is loaded, below the second something is given back.
const MEMORY: (u64, u64) = (1536 << 20, 1024 << 20);
const MEMORY_LOOK: Duration = Duration::from_secs(5);

enum State<S> {
    /// Not before this time.
    Waiting(Instant),
    Loading(Load<S>, Instant),
    /// With the bytes that were there when it was last looked at.
    Here(S, usize),
    /// Opened once, and too big for what was left.
    Big(usize),
    NotThere,
}

struct Entry<S> {
    uri: SpotifyUri,
    state: State<S>,
}

struct Behind<S> {
    uri: SpotifyUri,
    track: S,
    played: bool,
}

/// The file that is fetched now.
struct Filling {
    uri: SpotifyUri,
    since: Instant,
    /// The end of the piece asked for, and when.
    asked: Option<(usize, Instant)>,
}

pub(crate) enum Taken<S> {
    Track(S),
    Loading(Load<S>),
    Nothing,
}

pub(crate) struct Ahead<S> {
    /// In the order they will be played.
    tracks: Vec<Entry<S>>,
    /// Whole tracks that do not come next: first some that were passed over, then the ones that
    /// were played, the last of them at the end.
    behind: Vec<Behind<S>>,
    limits: AheadLimits,
    filling: Option<Filling>,
    /// Failures since something came.
    failures: usize,
    failing_since: Option<Instant>,
    /// The size of the track that plays, and how much of it is there.
    playing: (usize, usize),
    /// Nothing is opened, and no further piece is asked for, before these.
    next_load: Instant,
    next_piece: Instant,
    memory_looked: Option<Instant>,
    memory_is_short: bool,
}

impl<S: Pieces> Ahead<S> {
    pub fn new(now: Instant) -> Self {
        Self {
            tracks: Vec::new(),
            behind: Vec::new(),
            limits: AheadLimits::default(),
            filling: None,
            failures: 0,
            failing_since: None,
            playing: (0, 0),
            next_load: now,
            next_piece: now,
            memory_looked: None,
            memory_is_short: false,
        }
    }

    pub fn limit(&mut self, limits: AheadLimits) {
        self.limits = limits;
        self.memory_looked = None;
        self.memory_is_short = false;
    }

    /// Whether [`Self::poll`] has to be called again without any other reason.
    pub fn has_work(&self) -> bool {
        !self.tracks.is_empty()
    }

    /// Since when nothing comes although it is asked for.
    pub fn failing_since(&self) -> Option<Instant> {
        self.failing_since
    }

    /// The tracks to come that are open, in order.
    pub fn ahead(&self) -> impl Iterator<Item = (&SpotifyUri, &S)> {
        self.tracks.iter().filter_map(|t| match &t.state {
            State::Here(track, _) => Some((&t.uri, track)),
            _ => None,
        })
    }

    /// The tracks that were played, the last one at the end.
    pub fn behind(&self) -> impl Iterator<Item = (&SpotifyUri, &S)> {
        let played = self.behind.iter().filter(|b| b.played);
        played.map(|b| (&b.uri, &b.track))
    }

    pub fn is_not_there(&self, uri: &SpotifyUri) -> bool {
        let mut tracks = self.tracks.iter();
        tracks.any(|t| t.uri == *uri && matches!(t.state, State::NotThere))
    }

    /// These come next. What is not named any more goes, but for a few whole ones.
    pub fn want(&mut self, list: Vec<SpotifyUri>, now: Instant) {
        if list.is_empty() {
            self.tracks.clear();
            self.behind.clear();
            self.forget_failure();
            return;
        }
        let mut before = mem::take(&mut self.tracks);
        for uri in list {
            if self.tracks.iter().any(|t| t.uri == uri) {
                continue;
            }
            let state = if let Some(at) = before.iter().position(|t| t.uri == uri) {
                before.remove(at).state
            } else if let Some(at) = self.behind.iter().position(|b| b.uri == uri) {
                let track = self.behind.remove(at).track;
                let size = track.size();
                State::Here(track, size)
            } else {
                State::Waiting(now)
            };
            self.tracks.push(Entry { uri, state });
        }
        for Entry { uri, state } in before {
            if let State::Here(track, _) = state {
                self.put_behind(uri, track, false);
            }
        }
        self.forget_failure();
    }

    /// This one comes first, whatever else is wanted.
    pub fn want_first(&mut self, uri: SpotifyUri, now: Instant) {
        let state = match self.take_out(&uri) {
            Taken::Track(track) => State::Here(track, 0),
            Taken::Loading(load) => State::Loading(load, now),
            Taken::Nothing => State::Waiting(now),
        };
        self.tracks.insert(0, Entry { uri, state });
    }

    /// Keeps a track that was played, for the way back.
    pub fn keep(&mut self, uri: SpotifyUri, track: S) {
        self.put_behind(uri, track, true);
    }

    fn put_behind(&mut self, uri: SpotifyUri, track: S, played: bool) {
        self.behind.retain(|b| b.uri != uri);
        if !track.is_all_here() || self.tracks.iter().any(|t| t.uri == uri) {
            return;
        }
        let at = if played { self.behind.len() } else { 0 };
        self.behind.insert(at, Behind { uri, track, played });
        if self.behind.len() > KEPT {
            self.behind.remove(0);
        }
    }

    pub fn take(&mut self, uri: &SpotifyUri) -> Taken<S> {
        let taken = self.take_out(uri);
        self.forget_failure();
        taken
    }

    fn take_out(&mut self, uri: &SpotifyUri) -> Taken<S> {
        if let Some(at) = self.tracks.iter().position(|t| t.uri == *uri) {
            return match self.tracks.remove(at).state {
                State::Here(track, _) => Taken::Track(track),
                State::Loading(load, _) => Taken::Loading(load),
                _ => Taken::Nothing,
            };
        }
        match self.behind.iter().position(|b| b.uri == *uri) {
            Some(at) => Taken::Track(self.behind.remove(at).track),
            None => Taken::Nothing,
        }
    }

    /// Another way to the network: what failed is tried at once.
    pub fn try_anew(&mut self, now: Instant) {
        self.works_again();
        self.next_load = now;
        for track in &mut self.tracks {
            match &mut track.state {
                State::Waiting(until) => *until = now,
                State::Loading(_, since) if now.duration_since(*since) > ASK_AGAIN => {
                    track.state = State::Waiting(now);
                }
                _ => (),
            }
        }
    }

    /// The track that plays has so many of its bytes. New ones show that the network is
    /// there. Tells whether that is news.
    pub fn plays(&mut self, size: usize, here: usize) -> bool {
        let before = mem::replace(&mut self.playing, (size, here));
        before.0 == size && here > before.1 && self.works_again()
    }

    /// Something came. Tells whether nothing did before.
    fn works_again(&mut self) -> bool {
        self.failures = 0;
        self.failing_since.take().is_some()
    }

    /// When nothing is left to load, nothing will come that ends the failure.
    fn forget_failure(&mut self) {
        let is_open = |track: &Entry<S>| match &track.state {
            State::Waiting(_) | State::Loading(..) => true,
            State::Here(track, _) => !track.is_all_here(),
            State::Big(_) | State::NotThere => false,
        };
        if !self.tracks.iter().any(is_open) {
            self.works_again();
        }
    }

    /// Goes on with the work and tells whether something changed. `free`: the track that
    /// plays has all it needs. `playing`: its bytes. `open` begins to open a track, or not.
    pub fn poll(
        &mut self,
        cx: &mut Context<'_>,
        now: Instant,
        free: bool,
        playing: usize,
        mut open: impl FnMut(&SpotifyUri) -> Option<Load<S>>,
    ) -> bool {
        let mut news = self.look_at_memory(now, playing);
        for at in 0..self.tracks.len() {
            let State::Loading(load, since) = &mut self.tracks[at].state else {
                continue;
            };
            let since = *since;
            match load.as_mut().poll(cx) {
                Poll::Ready(Ok(track)) => {
                    let size = track.size();
                    self.tracks[at].state =
                        if (playing + self.bytes() + size) as u64 <= self.limits.bytes {
                            track.only_what_is_asked();
                            State::Here(track, 0)
                        } else {
                            State::Big(size)
                        };
                    news = true;
                }
                Poll::Ready(Err(Missing::NotThere)) => {
                    self.tracks[at].state = State::NotThere;
                    news = true;
                }
                Poll::Ready(Err(Missing::NoAnswer)) => {
                    self.failed(at, since, now);
                    news = true;
                }
                Poll::Pending if now.duration_since(since) >= LOAD_LIMIT => {
                    self.failed(at, since, now);
                    news = true;
                }
                Poll::Pending => (),
            }
        }
        if !free {
            self.filling = None;
            return news;
        }

        let bytes = playing + self.bytes();
        let (mut lead, mut whole) = (Duration::ZERO, 0);
        for at in 0..self.tracks.len() {
            let size = match &self.tracks[at].state {
                State::NotThere => continue,
                State::Loading(..) => break,
                State::Here(track, have) if *have >= track.size() => {
                    lead += track.duration();
                    whole += 1;
                    continue;
                }
                State::Here(..) => {
                    news |= self.fill(at, whole, now);
                    break;
                }
                State::Waiting(until) if now < *until => continue,
                State::Waiting(_) => 0,
                State::Big(size) => *size,
            };
            if size > 0 && (bytes + size) as u64 > self.limits.bytes {
                if size as u64 > self.limits.bytes / 4 {
                    continue;
                }
                break;
            }
            if now < self.next_load
                || lead >= Duration::from_secs(u64::from(self.limits.minutes) * 60)
                || whole >= self.limits.tracks
                || bytes as u64 >= self.limits.bytes
                || self.memory_is_short
            {
                break;
            }
            if let Some(load) = open(&self.tracks[at].uri) {
                self.tracks[at].state = State::Loading(load, now);
                if whole >= AT_ONCE {
                    self.next_load = now + PAUSE_OF_LOADS;
                }
                // It is asked for the first time here, so that it wakes us up.
                cx.waker().wake_by_ref();
            }
            break;
        }
        news
    }

    /// Fetches the next piece. `whole` tracks before this one are there.
    fn fill(&mut self, at: usize, whole: usize, now: Instant) -> bool {
        let Entry { uri, state } = &mut self.tracks[at];
        let State::Here(track, have) = state else {
            return false;
        };
        let size = track.size();
        let before = *have;
        *have = track.here();
        let mut news = false;
        if *have > before {
            self.failures = 0;
            news = self.failing_since.take().is_some();
        }
        if *have >= size {
            self.filling = None;
            return true;
        }

        let filling = match &mut self.filling {
            Some(filling) if filling.uri == *uri => filling,
            filling => filling.insert(Filling {
                uri: uri.clone(),
                since: now,
                asked: None,
            }),
        };
        if *have > before {
            filling.since = now;
        }
        if now.duration_since(filling.since) >= STANDS_STILL {
            let since = filling.since;
            self.failed(at, since, now);
            return true;
        }
        let again = match filling.asked {
            Some((end, when)) if *have < end => now >= when.max(filling.since) + ASK_AGAIN,
            _ => whole < AT_ONCE || now >= self.next_piece,
        };
        if again {
            let length = PIECE.min(size - *have);
            track.ask(*have, length);
            filling.asked = Some((*have + length, now));
            self.next_piece = now + PAUSE_OF_PIECES;
        }
        news
    }

    fn failed(&mut self, at: usize, since: Instant, now: Instant) {
        self.tracks[at].state = State::Waiting(now + TRY_AGAIN);
        self.next_load = now + PAUSES[self.failures.min(PAUSES.len() - 1)];
        self.failures += 1;
        self.failing_since.get_or_insert(since);
        self.filling = None;
    }

    /// What the open files take.
    fn bytes(&self) -> usize {
        let ahead = self.ahead().map(|(_, track)| track.size());
        let behind = self.behind.iter().map(|b| b.track.size());
        ahead.chain(behind).sum()
    }

    /// The files lie in the memory, and the maps, Android and the picture need it more.
    fn look_at_memory(&mut self, now: Instant, playing: usize) -> bool {
        while !self.behind.is_empty() && (playing + self.bytes()) as u64 > self.limits.bytes {
            self.behind.remove(0);
        }
        let Some(memory) = &self.limits.memory else {
            return false;
        };
        if self.tracks.is_empty()
            || (self.memory_looked).is_some_and(|at| now.duration_since(at) < MEMORY_LOOK)
        {
            return false;
        }
        self.memory_looked = Some(now);
        let Some(free) = memory() else {
            // Nobody knows, so little is taken.
            self.memory_is_short = self.ahead().count() >= AheadLimits::default().tracks;
            return false;
        };
        self.memory_is_short = free < MEMORY.0;
        if free >= MEMORY.1 {
            return false;
        }
        self.behind.clear();
        let mut left = self.ahead().count();
        let goal = left.min(2 + left.saturating_sub(2) / 2);
        for track in self.tracks.iter_mut().rev() {
            if left > goal && matches!(track.state, State::Here(..)) {
                track.state = State::Waiting(now);
                left -= 1;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests;
