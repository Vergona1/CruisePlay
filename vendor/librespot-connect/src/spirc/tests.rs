//! The real event loop, without a network: every request goes to a closed local port, and
//! the lists come from [ContextResolver::answers]. The time is paused, so what waits for an
//! answer that never comes is over at once.

use super::*;
use crate::{
    Options, PlayingTrack,
    core::{SessionConfig, SpotifyId, dealer::protocol::Command},
    playback::{
        audio_backend::{Sink, SinkResult},
        config::PlayerConfig,
        convert::Converter,
        decoder::AudioPacket,
        mixer::{Mixer, MixerConfig, NoOpVolume, softmixer::SoftMixer},
    },
    protocol::{context_page::ContextPage, context_track::ContextTrack},
    state::ConnectConfig,
};
use futures_util::stream::pending;
use rand::{Rng, SeedableRng, rngs::SmallRng};
use std::ops::Range;

struct Deaf;

impl Sink for Deaf {
    fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        Ok(())
    }
}

const LIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
const LONG: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5N";
const LOST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5P";

fn uri(n: usize) -> String {
    let id = SpotifyId::from_raw(&(n as u128 + 1).to_be_bytes()).unwrap();
    SpotifyUri::Track { id }.to_uri().unwrap()
}

fn episode(n: usize) -> String {
    uri(n).replace(":track:", ":episode:")
}

fn number(uri: &str) -> usize {
    (0..700).find(|i| self::uri(*i) == uri).unwrap()
}

fn uris(range: Range<usize>) -> Vec<String> {
    range.map(uri).collect()
}

fn page(tracks: Range<usize>) -> ContextPage {
    let track = |n| ContextTrack {
        uri: Some(uri(n)),
        uid: Some(format!("uid{n}")),
        ..Default::default()
    };
    ContextPage {
        tracks: tracks.map(track).collect(),
        ..Default::default()
    }
}

fn list(uri: &str, pages: Vec<ContextPage>) -> Context {
    Context {
        uri: Some(uri.into()),
        pages,
        ..Default::default()
    }
}

/// A page that has to be asked for.
fn page_at(uri: &str) -> ContextPage {
    ContextPage {
        page_url: Some(format!("hm://some/{}", uri.replace(':', "/"))),
        ..Default::default()
    }
}

fn task() -> (SpircTask, Spirc, PlayerEventChannel) {
    let config = SessionConfig {
        proxy: "http://127.0.0.1:9".parse().ok(),
        autoplay: Some(false),
        ..SessionConfig::default()
    };
    assert!(config.proxy.is_some());
    let session = Session::new(config, None);
    let player = Player::new(
        PlayerConfig::default(),
        session.clone(),
        Box::new(NoOpVolume),
        || Box::new(Deaf) as Box<dyn Sink>,
    );
    let told = player.get_player_event_channel();
    let mixer: Arc<dyn Mixer> = Arc::new(SoftMixer::open(MixerConfig::default()).unwrap());

    let view = watch::Sender::new(SpircView::default());
    let (commands, rx) = mpsc::unbounded_channel();

    let mut context_resolver = ContextResolver::new(session.clone());
    let answers = &mut context_resolver.answers;
    answers.insert(LIST.into(), list(LIST, vec![page(0..20)]));
    // three pages, the last two come later
    let later = ["spotify:album:second", "spotify:album:third"];
    let pages = vec![page(0..50), page_at(later[0]), page_at(later[1])];
    answers.insert(LONG.into(), list(LONG, pages));
    answers.insert(later[0].into(), list(later[0], vec![page(50..100)]));
    answers.insert(later[1].into(), list(later[1], vec![page(100..200)]));

    let task = SpircTask {
        view: view.clone(),
        wait_for_command: true,
        player,
        mixer,
        connect_state: ConnectState::new(ConnectConfig::default(), &session),
        connect_established: true,
        play_request_id: None,
        play_status: SpircPlayStatus::Stopped,
        connection_id_update: Box::pin(pending()),
        connect_state_update: Box::pin(pending()),
        connect_state_volume_update: Box::pin(pending()),
        connect_state_logout_request: Box::pin(pending()),
        playlist_update: Box::pin(pending()),
        session_update: Box::pin(pending()),
        connect_state_command: Box::pin(pending()),
        user_attributes_update: Box::pin(pending()),
        user_attributes_mutation: Box::pin(pending()),
        commands: Some(rx),
        waiting: VecDeque::new(),
        player_events: None,
        context_resolver,
        shutdown: false,
        session,
        transfer_state: None,
        transfer_asked: None,
        told_options: None,
        autoplay: None,
        stop_after_track: false,
        update_volume: false,
        update_state: false,
        spirc_id: 0,
    };
    (task, Spirc { commands, view }, told)
}

/// Everything the player told until now. It has a thread of its own, so a mark is sent after it.
fn told_by(player: &Player, told: &mut PlayerEventChannel) -> Vec<PlayerEvent> {
    const MARK: u16 = 4242;
    player.emit_volume_changed_event(MARK);
    let began = std::time::Instant::now();
    let mut events = Vec::new();
    while began.elapsed() < Duration::from_secs(20) {
        match told.try_recv() {
            Ok(PlayerEvent::VolumeChanged { volume: MARK }) => return events,
            Ok(event) => events.push(event),
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("the player does not answer");
}

/// The loop runs, and this plays the part of the player.
struct Bench {
    spirc: Spirc,
    real_player: Arc<Player>,
    player: mpsc::UnboundedSender<PlayerEvent>,
    remote: mpsc::UnboundedSender<RequestReply>,
    cluster: mpsc::UnboundedSender<Result<ClusterUpdate, Error>>,
    told: PlayerEventChannel,
    request: u64,
    here: String,
}

impl Bench {
    async fn new() -> Self {
        Self::with(|_| ()).await
    }

    async fn with(prepare: impl FnOnce(&mut SpircTask)) -> Self {
        let (mut task, spirc, told) = task();
        let (player, player_events) = mpsc::unbounded_channel();
        task.player_events = Some(player_events);
        let (remote, mut requests) = mpsc::unbounded_channel();
        task.connect_state_command = Box::pin(futures_util::stream::poll_fn(move |cx| {
            requests.poll_recv(cx)
        }));
        let (cluster, mut updates) = mpsc::unbounded_channel();
        task.connect_state_update = Box::pin(futures_util::stream::poll_fn(move |cx| {
            updates.poll_recv(cx)
        }));
        prepare(&mut task);
        let here = task.session.device_id().to_string();
        let real_player = task.player.clone();
        tokio::spawn(async move { task.serve().await });
        let bench = Self {
            spirc,
            real_player,
            player,
            remote,
            cluster,
            told,
            request: 0,
            here,
        };
        bench.settle().await;
        bench
    }

    /// Until everything is done that was asked for.
    async fn settle(&self) {
        sleep(Duration::from_secs(60)).await;
    }

    /// The player starts what was loaded last.
    async fn sounds(&mut self) {
        self.request += 1;
        let play_request_id = self.request;
        let track_id = SpotifyUri::from_uri(&self.view().current.unwrap()).unwrap();
        let events = [
            PlayerEvent::PlayRequestIdChanged { play_request_id },
            PlayerEvent::Playing {
                play_request_id,
                track_id,
                position_ms: 0,
            },
        ];
        for event in events {
            self.player.send(event).unwrap();
        }
        self.settle().await;
    }

    /// The track that plays is over.
    async fn ends(&mut self) {
        let track_id = SpotifyUri::from_uri(&self.view().current.unwrap()).unwrap();
        let play_request_id = self.request;
        let event = PlayerEvent::EndOfTrack {
            play_request_id,
            track_id,
        };
        self.player.send(event).unwrap();
        self.settle().await;
    }

    async fn plays(&mut self, uri: &str, options: LoadRequestOptions) {
        let request = LoadRequest::from_context_uri(uri.into(), options);
        self.spirc.load(request).unwrap();
        self.settle().await;
        self.sounds().await;
    }

    async fn asks(&self, command: Command) -> bool {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let request = Request {
            message_id: 1,
            sent_by_device_id: "phone".into(),
            command,
        };
        self.remote.send((request, tx)).unwrap();
        self.settle().await;
        matches!(rx.recv().await, Some(Reply::Success))
    }

    fn view(&self) -> SpircView {
        self.spirc.view()
    }

    fn now(&self) -> usize {
        number(&self.view().current.unwrap())
    }

    fn next(&self) -> Vec<usize> {
        self.view().next.iter().map(|t| number(&t.uri)).collect()
    }

    /// The options that the player was told last, and whether it was stopped.
    fn heard(&mut self) -> (Option<bool>, Option<(bool, bool)>, bool) {
        let mut heard = (None, None, false);
        for event in told_by(&self.real_player, &mut self.told) {
            match event {
                PlayerEvent::ShuffleChanged { shuffle } => heard.0 = Some(shuffle),
                PlayerEvent::RepeatChanged { context, track } => heard.1 = Some((context, track)),
                PlayerEvent::Stopped { .. } => heard.2 = true,
                _ => {}
            }
        }
        heard
    }
}

fn with(options: Options) -> LoadRequestOptions {
    LoadRequestOptions {
        start_playing: true,
        context_options: Some(LoadContextOptions::Options(options)),
        ..Default::default()
    }
}

fn plain() -> LoadRequestOptions {
    with(Options::default())
}

fn at(n: usize) -> LoadRequestOptions {
    LoadRequestOptions {
        playing_track: Some(PlayingTrack::Uri(uri(n))),
        ..plain()
    }
}

fn shuffled() -> LoadRequestOptions {
    with(Options {
        shuffle: true,
        ..Options::default()
    })
}

#[tokio::test(start_paused = true)]
async fn previous_on_the_first_song_starts_it_anew() {
    let mut bench = Bench::new().await;
    bench.plays(LIST, plain()).await;
    bench.heard();
    bench.spirc.prev().unwrap();
    bench.settle().await;
    assert_eq!(bench.now(), 0);
    assert_eq!(bench.next()[..3], [1, 2, 3]);
    assert!(!bench.heard().2, "it plays on");
}

#[tokio::test(start_paused = true)]
async fn after_the_end_of_a_list_play_starts_it_again() {
    type Start = fn(&Spirc) -> Result<(), Error>;
    let starts: [Start; 3] = [Spirc::play, Spirc::play_pause, |spirc| spirc.transfer(None)];
    for start in starts {
        let (mut task, spirc, _told) = task();
        task.handle_activate();
        let request = LoadRequest::from_tracks(uris(0..2), plain());
        task.handle_load(request, None, None).await.unwrap();
        task.handle_next(true).unwrap();
        task.handle_next(true).unwrap();
        assert!(matches!(task.play_status, SpircPlayStatus::Stopped));
        assert_eq!(task.connect_state.current_track(|t| t.uri.clone()), uri(0));

        start(&spirc).unwrap();
        let command = task.commands.as_mut().unwrap().recv().await.unwrap();
        let _ = task.handle_command(command).await;
        assert!(matches!(
            task.play_status,
            SpircPlayStatus::LoadingPlay { position_ms: 0 }
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_that_does_not_come_changes_nothing() {
    for wanted in [None, Some(PlayingTrack::Uri(uri(77)))] {
        let mut bench = Bench::new().await;
        bench.plays(LIST, at(4)).await;
        bench.spirc.repeat(true).unwrap();
        bench.spirc.add_to_queue(uri(300)).unwrap();
        bench.settle().await;
        let before = bench.view();

        let options = LoadRequestOptions {
            playing_track: wanted,
            ..shuffled()
        };
        let request = LoadRequest::from_context_uri(LOST.into(), options);
        let began = Instant::now();
        bench.spirc.load(request).unwrap();
        while bench.view().loads_failed == 0 {
            sleep(Duration::from_millis(100)).await;
            assert!(began.elapsed() < Duration::from_secs(8));
        }
        bench.settle().await;

        let after = bench.view();
        assert_eq!(after.loads_failed, 1);
        assert_eq!(after.next, before.next);
        assert_eq!(after.context_uri.as_deref(), Some(LIST));
        assert!(after.repeat_context && !after.shuffle);
        bench.spirc.next().unwrap();
        bench.settle().await;
        assert_eq!(bench.now(), 300);
        bench.spirc.next().unwrap();
        bench.settle().await;
        assert_eq!(bench.now(), 5);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_list_that_comes_makes_this_the_active_device() {
    let mut bench = Bench::new().await;
    let mut changes = bench.spirc.changes();
    let request = LoadRequest::from_context_uri(LOST.into(), plain());
    bench.spirc.load(request).unwrap();
    let failed = changes.wait_for(|view| view.loads_failed == 1);
    tokio::time::timeout(Duration::from_secs(8), failed)
        .await
        .unwrap()
        .unwrap();
    assert!(!bench.view().active, "the phone keeps the music");
    bench.plays(LIST, plain()).await;
    assert!(bench.view().active);
    assert_eq!(bench.now(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_pause_or_another_list_does_not_wait_for_a_slow_one() {
    let slow = || LoadRequest::from_context_uri(LOST.into(), shuffled());
    let moment = || sleep(Duration::from_millis(500));
    let mut bench = Bench::new().await;
    bench.plays(LIST, at(4)).await;
    bench.spirc.load(slow()).unwrap();
    moment().await;
    // This waits, as it is meant for the new list
    bench.spirc.repeat(true).unwrap();
    moment().await;
    assert!(!bench.view().repeat_context);
    let other = LoadRequest::from_context_uri(LONG.into(), plain());
    bench.spirc.load(other).unwrap();
    bench.settle().await;
    assert_eq!(bench.view().context_uri.as_deref(), Some(LONG));
    assert_eq!((bench.now(), bench.view().loads_failed), (0, 0));

    let (mut task, spirc, _told) = task();
    let list = LoadRequest::from_context_uri(LIST.into(), at(4));
    task.handle_load(list, None, None).await.unwrap();
    spirc.pause().unwrap();
    let began = Instant::now();
    task.handle_command(SpircCommand::Load(slow()))
        .await
        .unwrap();
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(task.connect_state.context_uri(), LIST);
    let waits = task.waiting.pop_front().unwrap();
    assert!(matches!(waits, SpircCommand::Pause));
    // nobody answers its state update here
    let _ = task.handle_command(waits).await;
    assert!(matches!(
        task.play_status,
        SpircPlayStatus::LoadingPause { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn the_options_are_told_as_they_are() {
    let mut bench = Bench::new().await;
    bench.plays(LIST, plain()).await;
    bench.spirc.repeat(true).unwrap();
    bench.settle().await;
    assert_eq!(bench.heard(), (Some(false), Some((true, false)), false));

    // a new list starts without it
    bench.plays(LONG, plain()).await;
    assert_eq!(bench.heard().1, Some((false, false)));

    // repeating a song ends when another one is picked
    bench.spirc.repeat_track(true).unwrap();
    bench.settle().await;
    assert_eq!(bench.heard().1, Some((false, true)));
    bench.ends().await;
    assert_eq!(bench.now(), 0);
    bench.sounds().await;
    bench.spirc.next().unwrap();
    bench.settle().await;
    assert_eq!(bench.now(), 1);
    assert_eq!(bench.heard().1, Some((false, false)));

    // nothing is told twice
    bench.sounds().await;
    assert_eq!(bench.heard(), (None, None, false));

    // another device starts a list in random order
    let play = serde_json::json!({
        "endpoint": "play",
        "context": { "uri": LIST, "url": format!("context://{LIST}") },
        "play_origin": {},
        "options": {
            "player_options_override": { "shuffling_context": true, "repeating_context": true },
            "license": "premium"
        },
        "logging_params": {}
    });
    let play = serde_json::from_value(play).unwrap();
    assert!(bench.asks(play).await);
    assert_eq!(bench.heard(), (Some(true), Some((true, false)), false));
    let view = bench.view();
    assert!(view.shuffle && view.repeat_context && !view.repeat_track);
}

#[tokio::test(start_paused = true)]
async fn a_transfer_tells_its_options() {
    let (mut task, spirc, mut told) = task();
    let mut transfer = TransferState::new();
    let options = transfer.options.mut_or_insert_default();
    options.shuffling_context = Some(true);
    options.repeating_context = Some(true);
    transfer.playback.mut_or_insert_default().current_track =
        MessageField::some(page(3..4).tracks.remove(0));
    let session = transfer.current_session.mut_or_insert_default();
    let context = session.context.mut_or_insert_default();
    context.uri = Some("-".into());
    context.pages = vec![page(0..20)];
    task.handle_transfer(transfer).unwrap();
    task.show_state();

    assert!(spirc.view().shuffle && spirc.view().repeat_context);
    let mut shuffles = Vec::new();
    for event in told_by(&task.player, &mut told) {
        if let PlayerEvent::ShuffleChanged { shuffle } = event {
            shuffles.push(shuffle);
        }
    }
    assert_eq!(shuffles, [true], "never the wrong value in between");
}

#[tokio::test(start_paused = true)]
async fn next_works_while_a_shuffled_list_still_comes() {
    let (mut task, spirc, _told) = task();
    task.handle_activate();
    let request = LoadRequest::from_context_uri(LONG.into(), shuffled());
    task.handle_load(request, None, None).await.unwrap();
    assert!(task.context_resolver.next_is_default(), "more pages come");
    task.show_state();
    assert_eq!(spirc.view().next.len(), 49);
    task.handle_next(true).unwrap();
    assert!(matches!(
        task.play_status,
        SpircPlayStatus::LoadingPlay { .. }
    ));
    let playing = task.connect_state.current_track(|t| t.uri.clone());

    while task.context_resolver.has_next() {
        let next = task.context_resolver.get_next_context(Vec::new).await;
        task.handle_next_context(next);
    }
    // the last page mixes all of them, and the song that plays goes on
    assert_eq!(task.connect_state.current_track(|t| t.uri.clone()), playing);
    let mut heard = vec![number(&playing)];
    while task.connect_state.next_track().unwrap().is_some() {
        heard.push(number(&task.connect_state.current_track(|t| t.uri.clone())));
    }
    assert!(heard.iter().take(60).any(|n| *n >= 100));
    heard.sort_unstable();
    assert_eq!(heard, (0..200).collect::<Vec<_>>(), "each song once");
}

#[tokio::test(start_paused = true)]
async fn shuffle_off_goes_on_in_the_order_of_the_list() {
    let (mut task, _spirc, _told) = task();
    task.handle_activate();
    let request = LoadRequest::from_context_uri(LONG.into(), shuffled());
    task.handle_load(request, None, None).await.unwrap();
    // one more page, and one that is still missing
    let next = task.context_resolver.get_next_context(Vec::new).await;
    task.handle_next_context(next);
    for _ in 0..3 {
        task.handle_next(true).unwrap();
    }
    let heard = task.connect_state.current_track(|t| t.uri.clone());
    task.handle_shuffle(false).unwrap();
    assert_eq!(task.connect_state.current_track(|t| t.uri.clone()), heard);
    let next = task.connect_state.next_shown(5);
    let next: Vec<_> = next.iter().map(|t| number(&t.uri)).collect();
    let after = number(&heard) + 1;
    assert_eq!(next, (after..100).take(5).collect::<Vec<_>>());
}

#[tokio::test(start_paused = true)]
async fn a_repeated_list_waits_for_its_last_page() {
    let (mut task, _spirc, _told) = task();
    task.handle_activate();
    let repeat = with(Options {
        repeat: true,
        ..Options::default()
    });
    let request = LoadRequest::from_context_uri(LONG.into(), repeat);
    task.handle_load(request, None, None).await.unwrap();
    while task.context_resolver.has_next() {
        let next = task.context_resolver.get_next_context(Vec::new).await;
        task.handle_next_context(next);
    }
    for n in (1..200).chain(0..20) {
        task.connect_state.next_track().unwrap();
        let now = task.connect_state.current_track(|t| t.uri.clone());
        assert_eq!(number(&now), n);
    }
}

#[tokio::test(start_paused = true)]
async fn similar_songs_have_no_shuffle_and_no_repeat() {
    let (mut task, spirc, mut told) = task();
    task.handle_activate();
    let request = LoadRequest::from_tracks(uris(0..2), plain());
    task.handle_load(request, None, None).await.unwrap();
    let similar = list("spotify:station:made-up", vec![page(100..150)]);
    let state = &mut task.connect_state;
    state
        .update_context(similar, ContextType::Autoplay)
        .unwrap();
    state.fill_up_next_tracks().unwrap();
    task.show_state();
    let from: Vec<_> = spirc.view().next.iter().map(|t| t.from).collect();
    assert_eq!(from[..2], [TrackOrigin::List, TrackOrigin::Similar]);
    for _ in 0..3 {
        task.handle_next(true).unwrap();
    }
    task.show_state();
    assert_eq!(spirc.view().from, TrackOrigin::Similar);
    assert_eq!(spirc.view().last_of_list, Some(uri(1)));

    told_by(&task.player, &mut told);
    assert!(task.handle_shuffle(true).is_err());
    assert!(task.handle_repeat_context(true).is_err());
    task.show_state();
    assert!(!spirc.view().shuffle && !spirc.view().repeat_context);
    for event in told_by(&task.player, &mut told) {
        assert!(!matches!(
            event,
            PlayerEvent::ShuffleChanged { .. } | PlayerEvent::RepeatChanged { .. }
        ));
    }
    assert_eq!(spirc.view().next.len(), 48, "they go on");
}

#[tokio::test(start_paused = true)]
async fn each_round_of_a_shuffled_list_has_all_songs_in_a_new_order() {
    let mut bench = Bench::new().await;
    let repeat = with(Options {
        shuffle: true,
        repeat: true,
        ..Options::default()
    });
    bench.plays(LIST, repeat).await;
    let mut heard = vec![bench.now()];
    for _ in 0..59 {
        bench.spirc.next().unwrap();
        bench.settle().await;
        heard.push(bench.now());
    }
    let rounds: Vec<_> = heard.chunks(20).collect();
    for round in &rounds {
        let mut round = round.to_vec();
        round.sort_unstable();
        assert_eq!(round, (0..20).collect::<Vec<_>>());
    }
    assert!(rounds[0] != rounds[1] && rounds[1] != rounds[2]);
    assert!(heard.windows(2).all(|two| two[0] != two[1]));
}

#[tokio::test(start_paused = true)]
async fn previous_and_the_queue_lose_no_song() {
    let mut bench = Bench::new().await;
    bench.plays(LONG, plain()).await;
    for _ in 0..5 {
        bench.spirc.next().unwrap();
        bench.settle().await;
    }
    for _ in 0..3 {
        bench.spirc.prev().unwrap();
        bench.settle().await;
    }
    assert_eq!(bench.now(), 2);
    for n in 300..305 {
        bench.spirc.add_to_queue(uri(n)).unwrap();
    }
    bench.settle().await;
    let mut heard = Vec::new();
    for _ in 0..(5 + 197) {
        bench.spirc.next().unwrap();
        bench.settle().await;
        heard.push(bench.now());
    }
    assert_eq!(heard, (300..305).chain(3..200).collect::<Vec<_>>());
}

#[tokio::test(start_paused = true)]
async fn repeat_changes_only_what_follows_the_list() {
    let mut bench = Bench::new().await;
    bench.plays(LIST, at(17)).await;
    bench.spirc.add_to_queue(uri(300)).unwrap();
    bench.settle().await;
    assert_eq!(bench.next(), [300, 18, 19]);
    bench.spirc.repeat(true).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..5], [300, 18, 19, 0, 1]);
    bench.spirc.next().unwrap();
    bench.spirc.repeat(false).unwrap();
    bench.settle().await;
    assert_eq!((bench.now(), bench.next()), (300, vec![18, 19]));
}

#[tokio::test(start_paused = true)]
async fn the_queue_can_be_changed() {
    let mut bench = Bench::new().await;
    bench.plays(LIST, at(4)).await;
    // the same song twice
    for n in [300, 301, 300, 302] {
        bench.spirc.add_to_queue(uri(n)).unwrap();
    }
    bench.settle().await;
    let view = bench.view();
    assert_eq!(bench.next()[..6], [300, 301, 300, 302, 5, 6]);
    let from: Vec<_> = view.next.iter().map(|t| t.from).collect();
    assert_eq!(from[3..5], [TrackOrigin::Queue, TrackOrigin::List]);
    let uid = |i: usize| view.next[i].uid.clone();

    bench.spirc.remove_queued(uid(2)).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [300, 301, 302, 5]);
    bench.spirc.move_queued(uid(3), Some(uid(0))).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [302, 300, 301, 5]);
    bench.spirc.move_queued(uid(3), None).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [300, 301, 302, 5]);

    // not one of the list, and none that is gone
    bench.spirc.remove_queued(uid(4)).unwrap();
    bench.spirc.move_queued(uid(0), Some(uid(2))).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [300, 301, 302, 5]);

    // one of the queue plays, the others stay
    bench.spirc.skip_to(uri(301), Some(uid(1))).unwrap();
    bench.settle().await;
    assert_eq!((bench.now(), bench.view().from), (301, TrackOrigin::Queue));
    assert_eq!(bench.view().last_of_list, Some(uri(4)));
    assert_eq!(bench.next()[..3], [300, 302, 5]);

    // one of the list plays, and the queue is still next
    let seven = bench.view().next[4].clone();
    bench.spirc.skip_to(seven.uri, Some(seven.uid)).unwrap();
    bench.settle().await;
    assert_eq!(bench.now(), 7);
    assert_eq!(bench.next()[..3], [300, 302, 8]);

    bench.spirc.clear_queue().unwrap();
    bench.settle().await;
    assert_eq!(bench.next(), (8..20).collect::<Vec<_>>());
    bench.spirc.prev().unwrap();
    bench.settle().await;
    assert_eq!(bench.now(), 6);
}

#[tokio::test(start_paused = true)]
async fn a_song_that_is_not_in_the_list_does_not_restart_it() {
    let mut bench = Bench::new().await;
    let options = LoadRequestOptions {
        queued_track: Some(uri(500)),
        queue: vec![uri(501)],
        ..at(12)
    };
    bench.plays(LIST, options).await;
    let view = bench.view();
    assert_eq!((bench.now(), view.from), (500, TrackOrigin::Queue));
    assert_eq!(view.context_uri.as_deref(), Some(LIST));
    assert_eq!(view.last_of_list, Some(uri(12)));
    assert_eq!(bench.next()[..3], [501, 13, 14]);

    // shuffle on and off again finds the place too
    bench.spirc.shuffle(true).unwrap();
    bench.settle().await;
    assert_eq!(bench.now(), 500);
    bench.spirc.shuffle(false).unwrap();
    bench.settle().await;
    assert_eq!((bench.now(), &bench.next()[..3]), (500, &[501, 13, 14][..]));
}

#[tokio::test(start_paused = true)]
async fn similar_songs_go_on_as_such() {
    let mut bench = Bench::new().await;
    let options = LoadRequestOptions {
        similar: uris(400..410),
        ..at(19)
    };
    bench.plays(LIST, options).await;
    let view = bench.view();
    assert_eq!((bench.now(), view.from), (400, TrackOrigin::Similar));
    assert_eq!(view.context_uri.as_deref(), Some(LIST));
    assert_eq!(view.last_of_list, Some(uri(19)));
    assert_eq!(bench.next(), (401..410).collect::<Vec<_>>());

    // turned off, this one is the last
    bench.spirc.set_autoplay(Some(false)).unwrap();
    bench.settle().await;
    assert!(bench.next().is_empty());
}

#[tokio::test(start_paused = true)]
async fn similar_songs_can_be_switched_while_the_list_plays() {
    let mut bench = Bench::with(|task| {
        // the closed port gives none, so they are there already
        let similar = list("spotify:station:made-up", vec![page(100..150)]);
        task.autoplay = Some(true);
        let request = LoadRequest::from_tracks(uris(0..4), plain());
        let LoadRequest { context, .. } = request;
        let PlayContext::Tracks(tracks) = context else {
            unreachable!()
        };
        task.handle_activate();
        task.load_context_from_tracks(tracks).unwrap();
        let state = &mut task.connect_state;
        state.set_current_track(0).unwrap();
        state.reset_playback_to_position(Some(0)).unwrap();
        state
            .update_context(similar, ContextType::Autoplay)
            .unwrap();
        state.fill_up_next_tracks().unwrap();
        task.load_track(true, 0).unwrap();
    })
    .await;
    bench.spirc.activate().unwrap();
    bench.settle().await;
    bench.sounds().await;
    assert_eq!(bench.next()[..5], [1, 2, 3, 100, 101]);
    bench.spirc.set_autoplay(Some(false)).unwrap();
    bench.settle().await;
    assert_eq!(bench.next(), [1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn the_music_stops_after_the_song() {
    let (mut task, spirc, _told) = task();
    task.handle_activate();
    let request = LoadRequest::from_tracks(uris(0..5), plain());
    task.handle_load(request, None, None).await.unwrap();
    for repeat in [false, true] {
        task.connect_state.set_repeat_track(repeat);
        task.play_request_id = Some(1);
        task.stop_after_track = true;
        let track_id = SpotifyUri::from_uri(&uri(0)).unwrap();
        let event = PlayerEvent::EndOfTrack {
            play_request_id: 1,
            track_id,
        };
        task.connect_state.set_status(&SpircPlayStatus::Playing {
            nominal_start_time: 0,
            preloading_of_next_track_triggered: false,
        });
        task.handle_player_event(event).unwrap();
        assert!(matches!(
            task.play_status,
            SpircPlayStatus::LoadingPause { position_ms: 0 }
        ));
        task.show_state();
        // the next song waits, and only once
        assert_eq!(spirc.view().current, Some(uri(1)));
        assert!(!spirc.view().stops_after_track);
    }
}

#[tokio::test(start_paused = true)]
async fn a_stop_after_the_track_ends_with_the_music() {
    for taken in [true, false] {
        let (mut task, spirc, _told) = task();
        task.handle_activate();
        let request = LoadRequest::from_tracks(uris(0..2), plain());
        task.handle_load(request, None, None).await.unwrap();
        task.stop_after_track = true;
        if taken {
            // the phone takes the music. Nobody answers here, so this fails half-way
            let _ = task.handle_disconnect().await;
        } else {
            task.handle_next(true).unwrap();
            assert!(task.stop_after_track, "it is for the next one then");
            task.handle_next(true).unwrap();
        }
        task.show_state();
        assert!(!spirc.view().stops_after_track);

        // what plays here next is not cut short
        task.handle_activate();
        let request = LoadRequest::from_tracks(uris(0..5), plain());
        task.handle_load(request, None, None).await.unwrap();
        task.play_request_id = Some(1);
        let event = PlayerEvent::EndOfTrack {
            play_request_id: 1,
            track_id: SpotifyUri::from_uri(&uri(0)).unwrap(),
        };
        task.handle_player_event(event).unwrap();
        assert!(matches!(
            task.play_status,
            SpircPlayStatus::LoadingPlay { position_ms: 0 }
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn the_music_ends_here_when_the_farewell_does_not_get_through() {
    let (mut task, spirc, _told) = task();
    task.handle_activate();
    let request = LoadRequest::from_tracks(uris(0..5), plain());
    task.handle_load(request, None, None).await.unwrap();
    assert!(task.connect_state.is_active());

    let mut cluster = Cluster::new();
    cluster.active_device_id = "the phone".into();
    let update = ClusterUpdate {
        cluster: MessageField::some(cluster),
        ..Default::default()
    };
    // nobody answers here
    assert!(task.handle_cluster_update(update).await.is_err());
    assert!(matches!(task.play_status, SpircPlayStatus::Stopped));
    assert!(!task.connect_state.is_active());
    task.show_state();
    assert!(!spirc.view().active);
}

#[tokio::test(start_paused = true)]
async fn a_faster_episode_has_the_right_place() {
    let (mut task, _spirc, _told) = task();
    task.handle_activate();
    let request = LoadRequest::from_tracks(vec![episode(1), uri(2)], plain());
    task.handle_load(request, None, None).await.unwrap();
    let minute_ago = |task: &SpircTask| SpircPlayStatus::Playing {
        nominal_start_time: task.now_ms() - 60_000,
        preloading_of_next_track_triggered: false,
    };
    let near = |a: u32, b: u32| a.abs_diff(b) < 500;

    task.play_status = minute_ago(&task);
    assert!(near(task.position(), 60_000));
    task.handle_episode_speed(150);
    assert!(near(task.position(), 60_000), "no jump");
    task.connect_state.set_status(&task.play_status);
    assert_eq!(task.connect_state.player().playback_speed, 1.5);
    task.play_status = minute_ago(&task);
    assert!(near(task.position(), 90_000));

    // songs are never faster
    task.handle_next(true).unwrap();
    task.play_status = minute_ago(&task);
    assert!(near(task.position(), 60_000));
    assert_eq!(task.connect_state.player().playback_speed, 1.);
}

#[tokio::test(start_paused = true)]
async fn the_devices_of_the_account_are_known() {
    let bench = Bench::new().await;
    bench.spirc.activate().unwrap();
    let device = |name: &str, can_play| DeviceInfo {
        name: name.into(),
        can_play,
        device_type: crate::protocol::devices::DeviceType::SPEAKER.into(),
        ..Default::default()
    };
    let mut cluster = Cluster::new();
    cluster.active_device_id = bench.here.clone();
    let devices = [
        (bench.here.as_str(), device("Car", true)),
        ("b", device("Kitchen", true)),
        ("c", device("Lamp", false)),
    ];
    cluster.device = devices.map(|(id, d)| (id.to_string(), d)).into();
    let update = ClusterUpdate {
        cluster: MessageField::some(cluster),
        ..Default::default()
    };
    bench.cluster.send(Ok(update)).unwrap();
    bench.settle().await;
    let view = bench.view();
    assert!(view.active);
    let devices: Vec<_> = view.devices.iter().map(|d| (&*d.name, d.active)).collect();
    assert_eq!(devices, [("Car", true), ("Kitchen", false)]);
    assert_eq!(view.devices[1].kind, "SPEAKER");
}

/// Songs of a list are lower than 300, those of the queue higher.
fn queue_of(next: &[usize]) -> &[usize] {
    let queued = next.iter().take_while(|n| (300..400).contains(*n)).count();
    assert!(
        next[queued..].iter().all(|n| !(300..400).contains(n)),
        "the queue is in one piece: {next:?}"
    );
    &next[..queued]
}

#[tokio::test(start_paused = true)]
async fn the_queue_stays_in_front_after_previous() {
    async fn at_five() -> Bench {
        let mut bench = Bench::new().await;
        bench.plays(LIST, at(6)).await;
        for n in [300, 301] {
            bench.spirc.add_to_queue(uri(n)).unwrap();
        }
        bench.spirc.prev().unwrap();
        bench.settle().await;
        assert_eq!(bench.now(), 5);
        assert_eq!(bench.next()[..4], [300, 301, 6, 7]);
        bench
    }

    let bench = at_five().await;
    bench.spirc.shuffle(true).unwrap();
    bench.settle().await;
    assert_eq!(queue_of(&bench.next()), [300, 301]);

    let bench = at_five().await;
    let eight = bench.view().next[4].clone();
    assert_eq!(eight.uri, uri(8));
    bench.spirc.skip_to(eight.uri, Some(eight.uid)).unwrap();
    bench.settle().await;
    assert_eq!((bench.now(), &bench.next()[..3]), (8, &[300, 301, 9][..]));

    let bench = at_five().await;
    bench.spirc.add_to_queue(uri(302)).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [300, 301, 302, 6]);
    let first = bench.view().next[0].uid.clone();
    bench.spirc.move_queued(first, None).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..4], [301, 302, 300, 6]);
}

#[tokio::test]
async fn a_queue_that_is_longer_than_the_next_songs_keeps_its_order() {
    let (mut task, _spirc, _told) = task();
    task.load_context_from_tracks(uris(0..20)).unwrap();
    let state = &mut task.connect_state;
    state.set_current_track(5).unwrap();
    state.reset_playback_to_position(Some(5)).unwrap();
    for n in 300..390 {
        let track = state.queued_track(&uri(n)).unwrap();
        state.add_to_queue(track, false);
    }
    state.prev_track().unwrap();
    let mut heard = Vec::new();
    for _ in 0..93 {
        state.next_track().unwrap();
        heard.push(number(&state.current_track(|t| t.uri.clone())));
    }
    assert_eq!(heard, (300..390).chain(5..8).collect::<Vec<_>>());
}

#[tokio::test(start_paused = true)]
async fn similar_songs_that_are_off_can_be_turned_off_again() {
    let mut bench = Bench::new().await;
    let options = LoadRequestOptions {
        similar: uris(400..410),
        queue: uris(300..302),
        ..at(19)
    };
    bench.plays(LIST, options).await;
    bench.spirc.set_autoplay(Some(false)).unwrap();
    bench.settle().await;
    assert_eq!((bench.now(), bench.next()), (400, vec![300, 301]));
    bench.ends().await;
    bench.sounds().await;
    assert_eq!((bench.now(), bench.next()), (300, vec![301]));
    bench.spirc.set_autoplay(Some(false)).unwrap();
    bench.settle().await;
    bench.ends().await;
    assert_eq!((bench.now(), bench.next()), (301, vec![]));
    bench.sounds().await;
    // and the list can still be repeated
    bench.spirc.repeat(true).unwrap();
    bench.settle().await;
    assert_eq!(bench.next()[..2], [0, 1]);
}

#[tokio::test(start_paused = true)]
async fn similar_songs_that_are_off_do_not_follow_a_list_that_was_repeated() {
    let (mut task, _spirc, _told) = task();
    task.load_context_from_tracks(uris(0..4)).unwrap();
    let state = &mut task.connect_state;
    let similar = list("spotify:station:made-up", vec![page(400..410)]);
    state.set_current_track(0).unwrap();
    state
        .update_context(similar, ContextType::Autoplay)
        .unwrap();
    state.set_repeat_context(true);
    state.reset_playback_to_position(Some(0)).unwrap();
    state.drop_similar().unwrap();
    let next = |state: &ConnectState| -> Vec<_> {
        let next = state.next_shown(200);
        next.iter().map(|t| number(&t.uri)).collect()
    };
    assert_eq!(next(state)[..5], [1, 2, 3, 0, 1], "still repeated");
    state.handle_set_repeat_context(false).unwrap();
    assert_eq!(next(state), [1, 2, 3]);
}

#[tokio::test(start_paused = true)]
async fn more_similar_songs_do_not_become_a_part_of_the_list() {
    let mut bench = Bench::with(|task| {
        let similar = page(400..410);
        let later = page(410..415);
        // the songs have no list of their own, and one like it is asked for with this
        let answer = list("spotify:station:made-up", vec![similar, later]);
        let answers = &mut task.context_resolver.answers;
        answers.insert("spotify:web-api".into(), answer);
        task.autoplay = Some(true);
    })
    .await;
    let request = LoadRequest::from_tracks(uris(0..2), plain());
    bench.spirc.load(request).unwrap();
    bench.settle().await;
    bench.sounds().await;
    let similar: Vec<_> = (400..415).collect();
    assert_eq!(bench.next(), [&[1][..], &similar].concat());
    for _ in 0..15 {
        bench.spirc.next().unwrap();
        bench.settle().await;
    }
    // they are nearly over, and more of them came
    assert_eq!((bench.now(), bench.next().len()), (413, 1 + 15));
    assert_eq!(bench.view().next[5].from, TrackOrigin::Similar);
}

/// These pages do not come before `lost` is over.
fn gap(task: &mut SpircTask, pages: &[&str], lost: Duration) {
    let till = Instant::now() + lost;
    let pages = pages.iter().map(|page| (page.to_string(), till));
    task.context_resolver.gaps.extend(pages);
}

const SECOND: &str = "spotify:album:second";
const THIRD: &str = "spotify:album:third";

#[tokio::test(start_paused = true)]
async fn a_page_that_does_not_come_is_asked_for_again() {
    for pages in [&[SECOND][..], &[THIRD], &[SECOND, THIRD]] {
        let lost = Duration::from_secs(200);
        let mut bench = Bench::with(|task| gap(task, pages, lost)).await;
        bench.plays(LONG, plain()).await;
        let mut heard = vec![bench.now()];
        for _ in 1..200 {
            bench.spirc.next().unwrap();
            bench.settle().await;
            heard.push(bench.now());
        }
        assert_eq!(heard, (0..200).collect::<Vec<_>>());
    }
}

#[tokio::test(start_paused = true)]
async fn a_page_that_comes_while_the_last_song_plays_is_not_too_late() {
    let lost = Duration::from_secs(3600);
    let mut bench = Bench::with(|task| gap(task, &[SECOND], lost)).await;
    bench.plays(LONG, at(49)).await;
    assert_eq!((bench.now(), bench.next()), (49, vec![]));
    sleep(lost).await;
    assert_eq!(bench.next()[..2], [50, 51]);
    bench.ends().await;
    assert_eq!(bench.now(), 50);
}

#[tokio::test(start_paused = true)]
async fn music_that_was_moved_here_goes_on_without_the_whole_list() {
    async fn moved(song: usize, shuffle: bool, lost: Duration) -> Bench {
        let mut bench = Bench::with(|task| {
            gap(task, &[SECOND], lost);
            let mut transfer = TransferState::new();
            let options = transfer.options.mut_or_insert_default();
            options.shuffling_context = Some(shuffle);
            transfer.playback.mut_or_insert_default().current_track =
                MessageField::some(page(song..song + 1).tracks.remove(0));
            let session = transfer.current_session.mut_or_insert_default();
            session.context.mut_or_insert_default().uri = Some(LONG.into());
            task.handle_transfer(transfer).unwrap();
        })
        .await;
        bench.sounds().await;
        assert_eq!(bench.now(), song);
        bench
    }

    let bench = moved(3, false, Duration::from_secs(1200)).await;
    assert_eq!(bench.next()[..2], [4, 5]);
    sleep(Duration::from_secs(1200)).await;
    assert_eq!(bench.next(), (4..54).collect::<Vec<_>>());

    let bench = moved(3, true, Duration::from_secs(1200)).await;
    assert!(bench.next().iter().all(|n| *n < 50) && bench.next().len() == 49);
    sleep(Duration::from_secs(1200)).await;
    assert!(bench.next().iter().any(|n| *n >= 50));

    // the song is in the part that is missing
    let mut bench = moved(60, false, Duration::from_secs(300)).await;
    assert!(bench.next().is_empty());
    sleep(Duration::from_secs(300)).await;
    assert_eq!(bench.next()[..2], [61, 62]);
    bench.ends().await;
    assert_eq!(bench.now(), 61);

    let mut bench = moved(60, false, Duration::from_secs(1_000_000)).await;
    bench.heard();
    bench.ends().await;
    assert_eq!(bench.now(), 0);
    assert!(!bench.heard().2, "it plays on");
}

#[tokio::test(start_paused = true)]
async fn the_list_of_music_that_was_moved_here_is_asked_for_again() {
    async fn moved(lost: Duration) -> Bench {
        let mut bench = Bench::with(|task| {
            gap(task, &[LONG], lost);
            let mut transfer = TransferState::new();
            transfer.playback.mut_or_insert_default().current_track =
                MessageField::some(page(3..4).tracks.remove(0));
            let session = transfer.current_session.mut_or_insert_default();
            session.context.mut_or_insert_default().uri = Some(LONG.into());
            // these were queued on the phone
            transfer.queue.mut_or_insert_default().tracks = page(300..302).tracks;
            task.handle_transfer(transfer).unwrap();
        })
        .await;
        bench.sounds().await;
        assert_eq!(bench.now(), 3);
        bench
    }

    for seconds in [0, 3, 150] {
        let mut bench = moved(Duration::from_secs(seconds)).await;
        sleep(Duration::from_secs(150)).await;
        assert_eq!(bench.next()[..4], [300, 301, 4, 5], "{seconds} s");
        bench.ends().await;
        assert_eq!(bench.now(), 300);
    }

    // The song is over first. Its list still finds its place.
    let mut bench = moved(Duration::from_secs(600)).await;
    bench.heard();
    bench.ends().await;
    assert!(bench.heard().2);
    assert_eq!(bench.now(), 3);
    sleep(Duration::from_secs(600)).await;
    assert_eq!(bench.next()[..3], [300, 301, 4]);

    // Another list was picked meanwhile.
    let mut bench = moved(Duration::from_secs(600)).await;
    bench.plays(LIST, plain()).await;
    sleep(Duration::from_secs(900)).await;
    assert_eq!((bench.now(), bench.next()[0]), (0, 1));
    assert_eq!(bench.view().context_uri.as_deref(), Some(LIST));
}

#[tokio::test(start_paused = true)]
async fn another_device_ends_the_music_here_also_without_an_answer() {
    let mut bench = Bench::new().await;
    bench.plays(LIST, plain()).await;
    bench.heard();
    let mut update = ClusterUpdate::new();
    update.cluster.mut_or_insert_default().active_device_id = "speaker".into();
    // each message to Spotify fails here
    bench.cluster.send(Ok(update)).unwrap();
    bench.settle().await;
    assert!(!bench.view().active);
    assert!(bench.heard().2, "the player was stopped");
}

#[tokio::test(start_paused = true)]
async fn a_list_with_a_missing_page_has_an_end() {
    let forever = Duration::from_secs(1_000_000);
    let no_more = |task: &mut SpircTask| gap(task, &[SECOND, THIRD], forever);
    // it is repeated as far as it is there
    let mut bench = Bench::with(no_more).await;
    let repeat = LoadRequestOptions {
        playing_track: Some(PlayingTrack::Uri(uri(49))),
        ..with(Options {
            repeat: true,
            ..Options::default()
        })
    };
    bench.plays(LONG, repeat).await;
    bench.heard();
    bench.ends().await;
    assert_eq!((bench.now(), &bench.next()[..2]), (0, &[1, 2][..]));
    assert!(!bench.heard().2, "it plays on");

    // or similar songs follow
    let mut bench = Bench::with(|task| {
        no_more(task);
        task.autoplay = Some(true);
    })
    .await;
    bench.plays(LONG, at(49)).await;
    let similar = bench.view().next;
    assert!(similar.iter().all(|t| t.from == TrackOrigin::Similar));
    assert!(!similar.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_late_page_of_a_shuffled_list_repeats_no_song() {
    let lost = Duration::from_secs(1200);
    let mut bench = Bench::with(|task| gap(task, &[SECOND], lost)).await;
    bench.plays(LONG, shuffled()).await;
    let mut heard = vec![bench.now()];
    for _ in 1..200 {
        bench.spirc.next().unwrap();
        bench.settle().await;
        heard.push(bench.now());
    }
    assert!(heard[..15].iter().all(|n| *n < 50), "the others came later");
    assert!(heard[25..60].iter().any(|n| *n >= 100), "and were mixed in");
    let mut all = heard.clone();
    all.sort_unstable();
    assert_eq!(all, (0..200).collect::<Vec<_>>(), "each song once");
    // the order of the list is still known
    let place = heard[199];
    bench.spirc.shuffle(false).unwrap();
    bench.settle().await;
    let after: Vec<_> = (place + 1..200).take(50).collect();
    assert_eq!(bench.next(), after);
}

#[tokio::test(start_paused = true)]
async fn music_that_was_paused_on_its_way_here_arrives_paused() {
    for (between, plays) in [
        (None, true),
        (Some(SpircCommand::Pause), false),
        (Some(SpircCommand::Play), true),
    ] {
        let (mut task, _spirc, _told) = task();
        // nobody answers here
        let asked = task.handle_command(SpircCommand::Transfer(None)).await;
        assert!(asked.is_err());
        if let Some(command) = between {
            task.handle_command(command).await.unwrap();
        }
        let mut transfer = TransferState::new();
        transfer.playback.mut_or_insert_default().current_track =
            MessageField::some(page(3..4).tracks.remove(0));
        let session = transfer.current_session.mut_or_insert_default();
        let context = session.context.mut_or_insert_default();
        context.uri = Some("-".into());
        context.pages = vec![page(0..20)];
        task.handle_transfer(transfer).unwrap();
        let started = matches!(task.play_status, SpircPlayStatus::LoadingPlay { .. });
        assert_eq!(started, plays);
    }
}

/// Whatever is tapped, the queue stays in front in its order, and the music goes on.
#[tokio::test(start_paused = true)]
async fn no_order_of_taps_loses_the_queue() {
    for seed in 0..8 {
        let mut rng = SmallRng::seed_from_u64(seed);
        let lost = Duration::from_secs(rng.random_range(0..2000));
        let mut bench = Bench::with(|task| gap(task, &[SECOND], lost)).await;
        let list = [LIST, LONG][seed as usize % 2];
        let similar = if seed % 3 == 0 {
            uris(400..460)
        } else {
            Vec::new()
        };
        let options = LoadRequestOptions {
            similar,
            ..at(rng.random_range(0..20))
        };
        bench.plays(list, options).await;
        let mut queue: Vec<usize> = Vec::new();
        let mut newest = 300;
        for step in 0..40 {
            let view = bench.view();
            let next = bench.next();
            match rng.random_range(0..12) {
                0..3 if !next.is_empty() => {
                    bench.spirc.next().unwrap();
                    if !queue.is_empty() {
                        queue.remove(0);
                    }
                }
                3..6 => bench.spirc.prev().unwrap(),
                6 | 7 if newest < 399 => {
                    bench.spirc.add_to_queue(uri(newest)).unwrap();
                    queue.push(newest);
                    newest += 1;
                }
                8 => bench.spirc.shuffle(rng.random()).unwrap(),
                9 => bench.spirc.repeat(rng.random()).unwrap(),
                10 if !next.is_empty() => {
                    let at = rng.random_range(0..next.len().min(20));
                    let track = view.next[at].clone();
                    if at < queue.len() {
                        queue.remove(at);
                    }
                    bench.spirc.skip_to(track.uri, Some(track.uid)).unwrap();
                }
                11 if rng.random() => bench.spirc.set_autoplay(Some(false)).unwrap(),
                _ if !queue.is_empty() => {
                    let from = rng.random_range(0..queue.len());
                    let uid = view.next[from].uid.clone();
                    bench.spirc.move_queued(uid, None).unwrap();
                    let moved = queue.remove(from);
                    queue.push(moved);
                }
                _ => {}
            }
            bench.settle().await;
            let context = format!("seed {seed}, step {step}");
            assert!(bench.view().current.is_some(), "{context}");
            assert_eq!(queue_of(&bench.next()), queue, "{context}");
        }
    }
}
