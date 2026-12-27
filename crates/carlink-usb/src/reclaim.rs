//! The host-phase supervisor, without any USB (spec 01 section 5.2 and the
//! re-attach rules of `docs/ARCHITECTURE.md` section 5.2).
//!
//! [`supervise`] watches one host phase: when a pump fails or the car leaves
//! the bus it drops the attachment, has the car claimed again and reports the
//! new attachment with a fresh byte pipe. What it needs from the USB side is
//! the [`Attacher`] trait, so the rules are tested here with a scripted car.
//!
//! Every claim of the car (the first one and each re-claim) gets a generation
//! number. A pump sends its generation with its report. When the supervisor
//! drops an attachment it moves to the next generation, so a report that a
//! pump of the old attachment sent late is recognised and ignored instead of
//! tearing down the freshly re-claimed one.

use std::fmt::Display;
use std::future::Future;
use std::time::Duration;

use carlink_core::shutdown::Shutdown;
use carlink_core::transport::{BytePipe, HostReattach, NetLink};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::HostEnd;

/// Poll interval of the supervisor's presence check.
const PRESENCE_POLL: Duration = Duration::from_millis(500);

/// An attachment that lived this long was no part of a quick row of drops: the
/// re-claims before it no longer count.
const RAN_WELL: Duration = Duration::from_secs(60);

/// Runs `attempt` up to `tries` times, `pause` apart, and returns its first
/// success or its last error. A new try begins only within `begin_within` of
/// the first one, and only while `present` says that the device is still there.
pub async fn try_again<T, E, F>(
    what: &str,
    tries: u32,
    begin_within: Duration,
    pause: Duration,
    present: impl Fn() -> bool,
    mut attempt: impl FnMut() -> F,
) -> Result<T, E>
where
    E: Display,
    F: Future<Output = Result<T, E>>,
{
    let started = Instant::now();
    let mut done = 1;
    loop {
        let error = match attempt().await {
            Ok(value) => return Ok(value),
            Err(e) => e,
        };
        if done >= tries || started.elapsed() + pause >= begin_within {
            return Err(error);
        }
        tracing::warn!("usb: {what} failed (try {done} of {tries}): {error}");
        tokio::time::sleep(pause).await;
        if !present() {
            return Err(error);
        }
        done += 1;
    }
}

/// Why a pump ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PumpEnd {
    /// The consumer closed its side of the byte pipe.
    ConsumerGone,
    /// The transfers failed beyond their budget, or the device is gone.
    Failed(String),
}

/// What a pump sends when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PumpReport {
    /// Generation of the attachment the pump belongs to.
    pub generation: u32,
    /// Pump name for the log.
    pub pump: &'static str,
    /// Why it ended.
    pub end: PumpEnd,
}

/// The generation of the current attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Generation(u32);

impl Generation {
    /// The generation of the first attachment.
    pub fn first() -> Self {
        Self(0)
    }

    /// The number pumps of the current attachment report with.
    pub fn current(self) -> u32 {
        self.0
    }

    /// Moves to the next generation: every report of the attachment that is
    /// being replaced becomes stale. Wraps around; only equality matters.
    pub fn bump(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }

    /// `true` when `report` comes from a pump of the current attachment.
    pub fn accepts(self, report: &PumpReport) -> bool {
        report.generation == self.0
    }
}

/// The sending side of `HostSession::reattached`, with the re-claim budget.
#[derive(Debug)]
pub struct ReattachSignal {
    tx: mpsc::Sender<HostReattach>,
    max: u32,
    /// Re-claims since a link last ran well.
    used: u32,
    /// Generation of the newest attachment. Never goes back.
    generation: u32,
}

impl ReattachSignal {
    /// A signal that allows `max` re-claims in quick succession. The channel
    /// holds all of them, so a slow consumer never loses one.
    pub fn new(max: u32) -> (Self, mpsc::Receiver<HostReattach>) {
        let (tx, rx) = mpsc::channel(max.max(1) as usize);
        let signal = Self {
            tx,
            max,
            used: 0,
            generation: 0,
        };
        (signal, rx)
    }

    /// Gives the budget back when the attachment that just ended had lived long
    /// enough: single drops in a long drive must not add up to its end.
    fn attachment_ended(&mut self, lived: Duration) {
        if lived >= RAN_WELL {
            self.used = 0;
        }
    }

    /// Whether another re-claim is allowed.
    pub fn budget_left(&self) -> bool {
        self.used < self.max
    }

    /// Reports a new attachment. `false` when the consumer is gone.
    pub fn send(&mut self, iap2: BytePipe, net: NetLink) -> bool {
        self.used += 1;
        self.generation = self.generation.wrapping_add(1);
        self.tx
            .try_send(HostReattach {
                generation: self.generation,
                iap2,
                net,
            })
            .is_ok()
    }

    /// Resolves when the consumer dropped the `HostSession`.
    async fn abandoned(&self) {
        self.tx.closed().await;
    }
}

/// The USB side of one host phase, as the supervisor sees it.
pub trait Attacher: Send {
    /// Whether the attached device still exists.
    fn present(&self) -> bool;

    /// Stops the pumps, closes this side's ends of the byte pipe and releases
    /// the claims. All of that has happened when the future resolves.
    fn detach(&mut self) -> impl Future<Output = ()> + Send;

    /// Waits for the car, claims it and starts pumps that report with
    /// `generation`. Returns the consumer's end of a new byte pipe and the IP
    /// link, or how the host phase ends when the car did not come back in time.
    fn reattach(
        &mut self,
        generation: u32,
    ) -> impl Future<Output = Result<(BytePipe, NetLink), HostEnd>> + Send;
}

/// Watches the pumps and the car's presence, re-claims the car when it can and
/// ends the host phase when it cannot. `ended` is set after the last
/// attachment is released and before the re-attach channel closes.
pub async fn supervise<A: Attacher>(
    mut car: A,
    mut reports: mpsc::UnboundedReceiver<PumpReport>,
    mut signal: ReattachSignal,
    ended: watch::Sender<Option<HostEnd>>,
    mut shutdown: Shutdown,
) {
    let mut generation = Generation::first();
    let mut since = Instant::now();
    let end = loop {
        // How the phase ends if the car cannot be claimed again.
        let otherwise = tokio::select! {
            biased;
            () = shutdown.wait() => break HostEnd::Shutdown,
            () = signal.abandoned() => {
                tracing::info!("usb: the consumer dropped the host session; ending the host phase");
                break HostEnd::TransferError;
            }
            Some(report) = reports.recv() => {
                if !generation.accepts(&report) {
                    // A pump of an attachment that was already replaced.
                    tracing::debug!(
                        "usb: ignoring late report {report:?} (current generation {})",
                        generation.current()
                    );
                    continue;
                }
                match report.end {
                    PumpEnd::ConsumerGone => {
                        tracing::info!(
                            "usb: the consumer closed the iAP2 pipe; ending the host phase"
                        );
                        break HostEnd::TransferError;
                    }
                    PumpEnd::Failed(why) => {
                        tracing::warn!(
                            "usb: host pump {} ended: {why}; re-claiming the car",
                            report.pump
                        );
                        HostEnd::TransferError
                    }
                }
            }
            () = tokio::time::sleep(PRESENCE_POLL) => {
                if car.present() {
                    continue;
                }
                tracing::warn!("usb: the car's device disappeared; waiting for it to return");
                HostEnd::Disconnected
            }
        };
        signal.attachment_ended(since.elapsed());
        // The consumer must see the old pipe close before anything else.
        generation.bump();
        car.detach().await;
        if !signal.budget_left() {
            tracing::warn!(
                "usb: {} re-claims in quick succession; ending the session",
                signal.used
            );
            break otherwise;
        }
        let claimed = tokio::select! {
            biased;
            () = shutdown.wait() => break HostEnd::Shutdown,
            () = signal.abandoned() => break HostEnd::TransferError,
            claimed = car.reattach(generation.current()) => claimed,
        };
        match claimed {
            Ok((pipe, net)) => {
                if !signal.send(pipe, net) {
                    break HostEnd::TransferError;
                }
                since = Instant::now();
                tracing::warn!(
                    "usb: car re-claimed ({} of {}); iAP2 link must restart",
                    signal.used,
                    signal.max
                );
            }
            Err(end) => break end,
        }
    };
    car.detach().await;
    let _ = ended.send(Some(end));
    drop(signal);
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use bytes::Bytes;
    use carlink_core::shutdown::ShutdownHandle;

    use super::*;

    fn failed(generation: u32, pump: &'static str) -> PumpReport {
        PumpReport {
            generation,
            pump,
            end: PumpEnd::Failed("ENODEV".into()),
        }
    }

    #[test]
    fn late_reports_of_a_replaced_attachment_are_ignored() {
        let mut g = Generation::first();
        let old_in = failed(g.current(), "iap2-in");
        let old_out = failed(g.current(), "iap2-out");
        // The first report ends the attachment; the supervisor bumps and re-claims.
        assert!(g.accepts(&old_in));
        g.bump();
        // The second pump of the old attachment reports after the re-claim.
        assert!(!g.accepts(&old_out));
        assert!(!g.accepts(&old_in));
        // A pump of the new attachment is heard.
        assert!(g.accepts(&failed(g.current(), "ncm-rx")));
    }

    #[test]
    fn every_bump_makes_the_previous_generation_stale() {
        let mut g = Generation::first();
        for _ in 0..5 {
            let before = g.current();
            g.bump();
            assert_ne!(g.current(), before);
            assert!(!g.accepts(&failed(before, "x")));
        }
    }

    #[test]
    fn the_counter_wraps_without_panicking() {
        let mut g = Generation(u32::MAX);
        g.bump();
        assert_eq!(g.current(), 0);
        assert!(!g.accepts(&failed(u32::MAX, "x")));
    }

    /// What the scripted car does at a re-claim.
    enum Step {
        /// Comes back with a netdev of this index.
        Back(u32),
        /// Does not come back.
        Gone,
        /// Never answers (the re-claim is still running).
        Hang,
    }

    struct FakeCar {
        present: Arc<AtomicBool>,
        /// The host side of the live pipe.
        live: Option<BytePipe>,
        steps: VecDeque<Step>,
        /// Receives the host side of each new pipe, and the pump generation.
        tap: mpsc::UnboundedSender<(u32, mpsc::Sender<Bytes>)>,
    }

    fn net(ifindex: u32) -> NetLink {
        NetLink {
            ifname: "carlink0".into(),
            ifindex,
            mac: crate::TAP_MAC,
        }
    }

    impl Attacher for FakeCar {
        fn present(&self) -> bool {
            self.present.load(Ordering::Relaxed)
        }

        async fn detach(&mut self) {
            self.live = None;
        }

        async fn reattach(&mut self, generation: u32) -> Result<(BytePipe, NetLink), HostEnd> {
            assert!(self.live.is_none(), "the old pipe must be closed first");
            match self.steps.pop_front() {
                Some(Step::Back(ifindex)) => {
                    let (host, consumer) = BytePipe::pair(4);
                    let _ = self.tap.send((generation, host.tx.clone()));
                    self.live = Some(host);
                    self.present.store(true, Ordering::Relaxed);
                    Ok((consumer, net(ifindex)))
                }
                Some(Step::Hang) => std::future::pending().await,
                Some(Step::Gone) | None => Err(HostEnd::Disconnected),
            }
        }
    }

    struct Rig {
        first_pipe: BytePipe,
        reattached: mpsc::Receiver<HostReattach>,
        ended: watch::Receiver<Option<HostEnd>>,
        reports: mpsc::UnboundedSender<PumpReport>,
        present: Arc<AtomicBool>,
        hosts: mpsc::UnboundedReceiver<(u32, mpsc::Sender<Bytes>)>,
        shutdown: ShutdownHandle,
    }

    fn rig(max: u32, steps: Vec<Step>) -> Rig {
        let (host, first_pipe) = BytePipe::pair(4);
        let present = Arc::new(AtomicBool::new(true));
        let (tap, hosts) = mpsc::unbounded_channel();
        let car = FakeCar {
            present: Arc::clone(&present),
            live: Some(host),
            steps: steps.into(),
            tap,
        };
        let (signal, reattached) = ReattachSignal::new(max);
        let (reports, report_rx) = mpsc::unbounded_channel();
        let (ended_tx, ended) = watch::channel(None);
        let (shutdown, listener) = ShutdownHandle::new();
        tokio::spawn(supervise(car, report_rx, signal, ended_tx, listener));
        Rig {
            first_pipe,
            reattached,
            ended,
            reports,
            present,
            hosts,
            shutdown,
        }
    }

    #[tokio::test]
    async fn a_failed_pump_closes_the_old_pipe_and_hands_out_a_fresh_one() {
        let mut r = rig(3, vec![Step::Back(9)]);
        r.reports.send(failed(0, "iap2-in")).unwrap();
        assert!(r.first_pipe.rx.recv().await.is_none());
        assert!(r.first_pipe.tx.is_closed());
        let mut new = r.reattached.recv().await.unwrap();
        assert_eq!(new.generation, 1);
        assert_eq!(new.net.ifindex, 9);
        assert_eq!(*r.ended.borrow(), None);
        // The new pipe is live and carries only new bytes.
        let (pump_generation, host) = r.hosts.recv().await.unwrap();
        assert_eq!(pump_generation, 1);
        host.send(Bytes::from_static(b"new")).await.unwrap();
        assert_eq!(new.iap2.rx.recv().await.unwrap().as_ref(), b"new");
    }

    #[tokio::test]
    async fn a_vanished_device_is_noticed_without_a_pump_report() {
        let mut r = rig(3, vec![Step::Back(1)]);
        r.present.store(false, Ordering::Relaxed);
        assert!(r.first_pipe.rx.recv().await.is_none());
        assert_eq!(r.reattached.recv().await.unwrap().generation, 1);
    }

    #[tokio::test]
    async fn a_late_report_does_not_end_the_new_attachment() {
        let mut r = rig(3, vec![Step::Back(1), Step::Back(2)]);
        r.reports.send(failed(0, "iap2-in")).unwrap();
        r.reports.send(failed(0, "iap2-out")).unwrap();
        let first = r.reattached.recv().await.unwrap();
        assert_eq!(first.generation, 1);
        r.reports.send(failed(1, "ncm-rx")).unwrap();
        let second = r.reattached.recv().await.unwrap();
        // The stale report did not use up a re-claim in between.
        assert_eq!((second.generation, second.net.ifindex), (2, 2));
    }

    #[tokio::test]
    async fn a_car_that_stays_away_ends_the_phase_before_the_channel_closes() {
        let mut r = rig(3, vec![Step::Gone]);
        r.reports.send(failed(0, "iap2-in")).unwrap();
        assert!(r.reattached.recv().await.is_none());
        assert_eq!(*r.ended.borrow(), Some(HostEnd::Disconnected));
    }

    #[tokio::test]
    async fn the_re_claim_budget_ends_the_phase() {
        for max in [0u32, 2] {
            let steps = (0..5).map(Step::Back).collect();
            let mut r = rig(max, steps);
            // Nobody reads the channel meanwhile: it must hold every re-claim.
            for generation in 0..=max {
                r.reports.send(failed(generation, "iap2-in")).unwrap();
                if generation < max {
                    assert_eq!(r.hosts.recv().await.unwrap().0, generation + 1);
                }
            }
            r.ended.wait_for(Option::is_some).await.unwrap();
            assert_eq!(*r.ended.borrow(), Some(HostEnd::TransferError));
            for generation in 1..=max {
                assert_eq!(r.reattached.recv().await.unwrap().generation, generation);
            }
            assert!(r.reattached.recv().await.is_none());
        }
    }

    /// Runs [`try_again`] with the values of the NCM set-up. Try number
    /// `good_at` succeeds, each try takes `takes`, and the device leaves the
    /// bus after try `gone_after`. Returns the result, the number of tries and
    /// the time it all took.
    async fn tries(
        good_at: u32,
        takes: Duration,
        gone_after: u32,
    ) -> (Result<u32, String>, u32, Duration) {
        let made = std::cell::Cell::new(0);
        let started = Instant::now();
        let result = try_again(
            "test",
            3,
            Duration::from_millis(1_000),
            Duration::from_millis(200),
            || made.get() < gone_after,
            || {
                made.set(made.get() + 1);
                let n = made.get();
                async move {
                    tokio::time::sleep(takes).await;
                    if n == good_at {
                        Ok(n)
                    } else {
                        Err(format!("error {n}"))
                    }
                }
            },
        )
        .await;
        (result, made.get(), started.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_set_up_is_tried_again_for_a_short_time_only() {
        let ms = Duration::from_millis;
        // The first one works: no pause, no second try.
        assert_eq!(tries(1, ms(0), 9).await, (Ok(1), 1, ms(0)));
        assert_eq!(tries(2, ms(0), 9).await, (Ok(2), 2, ms(200)));
        // Never more than three, and the last error counts.
        let last = |n: u32| Err(format!("error {n}"));
        assert_eq!(tries(9, ms(0), 9).await, (last(3), 3, ms(400)));
        // The car waits: no third try after a second, and none at all after a
        // slow first one. That one does not wait for the pause either.
        assert_eq!(tries(9, ms(500), 9).await, (last(2), 2, ms(1_200)));
        assert_eq!(tries(2, ms(800), 9).await, (last(1), 1, ms(800)));
        // The device left the bus during the pause.
        assert_eq!(tries(2, ms(0), 1).await, (last(1), 1, ms(200)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_that_ran_well_gets_its_re_claims_back() {
        let mut r = rig(2, (0..8).map(Step::Back).collect());
        for generation in 0..5 {
            tokio::time::sleep(RAN_WELL).await;
            r.reports.send(failed(generation, "iap2-in")).unwrap();
            let again = r.reattached.recv().await.expect("survives the drop");
            assert_eq!(again.generation, generation + 1, "goes on rising");
        }
        // Drops in quick succession still end it.
        r.reports.send(failed(5, "iap2-in")).unwrap();
        assert_eq!(r.reattached.recv().await.unwrap().generation, 6);
        tokio::time::sleep(RAN_WELL / 2).await;
        r.reports.send(failed(6, "iap2-in")).unwrap();
        assert!(r.reattached.recv().await.is_none());
        assert_eq!(*r.ended.borrow(), Some(HostEnd::TransferError));
    }

    #[tokio::test]
    async fn dropping_the_session_ends_the_phase_even_during_a_re_claim() {
        for steps in [vec![], vec![Step::Hang]] {
            let re_claiming = !steps.is_empty();
            let mut r = rig(3, steps);
            if re_claiming {
                r.reports.send(failed(0, "iap2-in")).unwrap();
                assert!(r.first_pipe.rx.recv().await.is_none());
            }
            drop(r.reattached);
            r.ended.wait_for(Option::is_some).await.unwrap();
            assert!(r.first_pipe.tx.is_closed());
        }
    }

    #[tokio::test]
    async fn a_consumer_that_closes_the_pipe_is_not_a_lost_car() {
        let mut r = rig(3, vec![Step::Back(1)]);
        r.reports
            .send(PumpReport {
                generation: 0,
                pump: "iap2-out",
                end: PumpEnd::ConsumerGone,
            })
            .unwrap();
        r.ended.wait_for(Option::is_some).await.unwrap();
        assert!(r.reattached.recv().await.is_none(), "no re-claim");
    }

    #[tokio::test]
    async fn shutdown_ends_the_phase_as_shutdown() {
        for steps in [vec![], vec![Step::Hang]] {
            let mut r = rig(3, steps);
            r.reports.send(failed(7, "stale")).unwrap();
            r.shutdown.trigger();
            r.ended.wait_for(Option::is_some).await.unwrap();
            assert_eq!(*r.ended.borrow(), Some(HostEnd::Shutdown));
        }
    }
}
