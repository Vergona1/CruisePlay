//! What did not load is asked for again by itself: at once when Spotify or the internet is
//! back, and else after a pause that grows. It happens only where somebody looks, and only
//! for what may work the next time. Nobody has to press "Try again" for it.

use std::time::Duration;

use carlink_core::ServiceError;

/// The pauses after one failure after the other, ms. The last one stays.
const PAUSES_MS: [u64; 4] = [5_000, 15_000, 30_000, 60_000];

/// Why something is asked for again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    /// The connection is back: it is loading.
    Back,
    /// The pause is over. What is shown stays until there is an answer.
    Pause,
}

/// One thing that is asked for, and how often it failed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Again {
    /// Failures since it was asked for by hand or the connection came back.
    failed: usize,
    /// When it is asked for again; `None` while it is on its way, or there is no use.
    next: Option<(u64, Due)>,
    /// Nobody asked for what is on its way.
    by_itself: bool,
}

impl Again {
    /// There is an error in place of an answer.
    pub(crate) fn failed(&mut self, error: &ServiceError, now_ms: u64) {
        match error.is_retryable() {
            true => self.after_a_pause(now_ms),
            false => *self = Self::default(),
        }
    }

    /// The same for one that can pass.
    pub(crate) fn after_a_pause(&mut self, now_ms: u64) {
        let pause = PAUSES_MS[self.failed.min(PAUSES_MS.len() - 1)];
        self.failed += 1;
        self.next = Some((now_ms + pause, Due::Pause));
        self.by_itself = false;
    }

    /// Spotify or the internet is there again.
    pub(crate) fn came_back(&mut self) {
        self.failed = 0;
        if self.next.is_some() {
            self.at_once();
        }
    }

    /// The same for something that was given up.
    pub(crate) fn at_once(&mut self) {
        *self = Self {
            next: Some((0, Due::Back)),
            ..Self::default()
        };
    }

    /// It has to be asked for now. Says so once.
    pub(crate) fn take_due(&mut self, now_ms: u64) -> Option<Due> {
        let (_, due) = self.next.filter(|(at, _)| now_ms >= *at)?;
        (self.next, self.by_itself) = (None, true);
        Some(due)
    }

    /// The same for something on the screen, which is drawn again when it is due.
    pub(crate) fn watch(&mut self, ctx: &egui::Context, now_ms: u64) -> Option<Due> {
        if let Some(left) = self.due_in(now_ms) {
            ctx.request_repaint_after(Duration::from_millis(left));
        }
        self.take_due(now_ms)
    }

    /// How long until [`Self::take_due`] has something, ms.
    pub(crate) fn due_in(&self, now_ms: u64) -> Option<u64> {
        self.next.map(|(at, _)| at.saturating_sub(now_ms).max(1))
    }

    /// It failed this often.
    pub(crate) const fn failures(&self) -> usize {
        self.failed
    }

    /// What is on its way was not asked for by hand, so there is no word about it.
    pub(crate) const fn by_itself(&self) -> bool {
        self.by_itself
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_grow_and_begin_anew_when_the_connection_is_back() {
        let mut again = Again::default();
        let offline = ServiceError::unavailable("no internet");
        assert_eq!((again.due_in(0), again.take_due(u64::MAX)), (None, None));
        let mut now = 1_000;
        for pause in [5_000, 15_000, 30_000, 60_000, 60_000, 60_000] {
            again.failed(&offline, now);
            assert_eq!(again.due_in(now), Some(pause));
            assert_eq!(again.take_due(now + pause - 1), None);
            now += pause;
            assert_eq!(again.take_due(now), Some(Due::Pause));
            assert_eq!(again.take_due(now + 600_000), None, "it is on its way");
            assert!(again.by_itself());
        }
        // On its way already: not twice.
        again.came_back();
        assert_eq!(again.take_due(now), None);
        again.failed(&offline, now);
        assert_eq!(again.due_in(now), Some(5_000));
        again.came_back();
        assert_eq!(again.take_due(now), Some(Due::Back));
    }

    #[test]
    fn what_cannot_pass_is_not_asked_for_again() {
        for error in [
            ServiceError::denied("needs Premium"),
            ServiceError::not_found("no such page"),
            ServiceError::not_supported("not here"),
            ServiceError::invalid("no page"),
            ServiceError::backend("no idea"),
        ] {
            let mut again = Again::default();
            again.failed(&ServiceError::timeout("too slow"), 0);
            again.failed(&error, 0);
            again.came_back();
            assert_eq!(again.take_due(u64::MAX), None, "{error}");
        }
    }
}
