//! The in-process Spotify Connect device (spec 06 section 2), built on
//! librespot. Only compiled with the cargo feature `librespot`.
//!
//! **Compiled on the development machine, never built for the Pi or run** (its
//! TLS stack needs a C compiler for the target): this module is written against
//! the librespot 0.8.0 sources and must be built and tried on the Pi. The logic
//! that does not touch librespot lives in `spotify_device.rs` and is tested
//! in every build.
//!
//! What it does:
//!
//! - Shows up in the Spotify app of a phone on the same Wi-Fi (see
//!   `discovery.rs`). Picking it there signs it in, also when somebody else is
//!   signed in.
//! - Signs in with librespot's reusable credentials
//!   (`<data_dir>/spotify/credentials.json`, mode 0600). Without them it uses
//!   the refresh token of an earlier device sign-in, and without that it waits
//!   for the Spotify app or for [`ConnectDevice::begin_login`] (browser on the
//!   Pi, PKCE, loopback redirect). Credentials and tokens are never logged.
//! - Keeps a new sign-in only after Spotify said that the account is Premium: it would
//!   take the place of one that works. Nothing plays from an account without Premium. A
//!   stored one stays, because the subscription may come back, and is tried again at the next
//!   start, or when somebody wants music or signs in.
//! - Takes commands from the car screen directly ([`LocalPlayer`]).
//! - Appears as a Connect device named `apps.spotify.device_name`, type
//!   automobile, at the configured bitrate and always at full volume: the knob
//!   of the car sets how loud it is.
//! - Plays 44.1 kHz s16 stereo into a `pw-cat --playback --target
//!   <media.media_sink>` child, so no C audio back end is linked.
//! - Reconnects with a growing delay when the session ends.
//! - Loads the next songs while one plays. When the connection is lost, the player goes on
//!   with them ([`Coast`]); a new session takes the queue back at the start of a song.
//!
//! The device runs on its own thread with a single-threaded runtime: the
//! librespot event loop is kept off the daemon's worker threads, and nothing
//! here needs the librespot futures to be `Send`.
//!
//! Known hazard (see the README): librespot 0.8.0 calls `std::process::exit`
//! in a few places (internal player state errors, a sink whose `stop` fails). Inside the
//! daemon that ends the whole process. The sink below therefore never reports a failed
//! `stop`. When its `start` fails, the player only pauses.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use carlink_core::apps::{MediaSource, NowPlaying, RepeatMode};
use carlink_core::config::Config;
use carlink_core::event::{CoreEvent, EventBus};
use carlink_core::music::{MusicDevice, MusicOrigin, SoundSettings};
use carlink_core::patience::{Patience, Say};
use carlink_core::shutdown::Shutdown;
use carlink_core::{ServiceError, ServiceResult, ToastLevel, fsutil};
use librespot_connect::{
    ConnectConfig, LoadContextOptions, LoadRequest, LoadRequestOptions, NextTrack, Options,
    PlayingTrack, Spirc, SpircView, TrackOrigin,
};
use librespot_core::authentication::Credentials;
use librespot_core::config::DeviceType;
use librespot_core::error::ErrorKind;
use librespot_core::{Session, SessionConfig, SpotifyUri};
use librespot_metadata::audio::{AudioItem, UniqueFields};
use librespot_metadata::image::ImageSize;
use librespot_oauth::OAuthClientBuilder;
use librespot_playback::audio_backend::{Sink, SinkError, SinkResult};
use librespot_playback::config::{Bitrate, PlayerConfig};
use librespot_playback::convert::Converter;
use librespot_playback::decoder::AudioPacket;
use librespot_playback::mixer::softmixer::SoftMixer;
use librespot_playback::mixer::{Mixer, MixerConfig, NoOpVolume};
use librespot_playback::player::{
    Awaited, LoadedSong, LoadedSongs, Player, PlayerEvent, PlayerEventChannel,
};
use librespot_protocol::authentication::AuthenticationType;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot, watch};

use crate::accounts::{LoginEnd, LoginStarted, SignIn};
use crate::discovery;
use crate::encode::random_token;
use crate::process::ChildEnv;
use crate::spotify::{
    self, CallbackEnd, FAILED_PAGE, LOGIN_TTL, Login, SIGNED_IN_PAGE, code_challenge,
    code_verifier, form_body, parse_token_reply, respond, wait_for_callback,
};
use crate::spotify_catalog::{Saved, SessionCatalog};
use crate::spotify_device::{self as plan, Premium, Standing};
use crate::spotify_likes::Likes;
use crate::spotify_local::{
    Coast, Elsewhere, Load, Loaded, LocalCommand, LocalPlayer, LocalState, NextSong, Place,
    Playback, PlayedList, Starts, Stock, Trail, device_kind, page_of,
};
use crate::spotify_pages::{Catalog, PLAYING_COVER, TrackRecord, best_picture};
use crate::spotify_pictures::picture_address;
use crate::way_out::{WayOut, way_out};

mod room;

use room::Room;

/// How long a stopping `pw-cat` gets to play out its buffer before it is killed.
const SINK_DRAIN: Duration = Duration::from_millis(300);

/// How often a new sign-in is checked until it can be stored.
const PROOF_POLL: Duration = Duration::from_secs(1);

/// How often the way to Spotify is looked at.
const LINE_POLL: Duration = Duration::from_secs(2);

/// How long a song plays before the next ones are loaded: not for every one that is skipped.
const AHEAD_AFTER_MS: u64 = 8_000;

/// How often the loading ahead is looked after.
const CARE: Duration = Duration::from_secs(5);

/// How long a new session may take to start the next song after the connection was lost, and
/// how long when nothing else is loaded.
const ADOPT_WAIT: Duration = Duration::from_secs(6);
const ADOPT_ALONE: Duration = Duration::from_secs(20);

/// How often it is looked whether something sounds.
const LISTEN: Duration = Duration::from_secs(1);

/// How long the next song may be late, and one that somebody chose, before a loaded one plays.
const LATE: Duration = Duration::from_secs(4);
const CHOSEN_LATE: Duration = Duration::from_secs(10);

/// Previous goes to the song before only this early in a song, as Spotify does.
const BACK_WITHIN_MS: u64 = 3_000;

/// The store is told in the log when it did not change for this long.
const STEADY: Duration = Duration::from_secs(20);

/// How long another device may take to go on with the music.
const HAND_OVER: Duration = Duration::from_secs(10);

/// What librespot calls a list that it was given song by song.
const SONG_BY_SONG: &str = "spotify:web-api";

/// How long the Connect event loop gets to say goodbye at shutdown.
const SPIRC_GOODBYE: Duration = Duration::from_secs(3);

/// How long Spotify may take to answer a token request.
const TOKEN_BUDGET: Duration = Duration::from_secs(20);

/// Longest wait for a connection to Spotify.
const CONNECT_BUDGET: Duration = Duration::from_secs(40);

/// How long somebody who wants music waits for what Spotify says of the account now.
const LOOK_WAIT: Duration = Duration::from_secs(8);

/// Right after the last answer it would be the same.
const LOOK_PAUSE: Duration = Duration::from_secs(10);

const NOT_NEXT: &str = "That song is not up next any more";

/// What the stored refresh token gave.
enum Refreshed {
    Credentials(Credentials),
    /// There is no token, or Spotify refused it.
    SignedOut,
    /// Spotify did not answer; the token may still be good.
    TryAgain,
}

/// librespot's sink: PCM into the stdin of a `pw-cat` child.
struct PwCatSink {
    program: PathBuf,
    args: Vec<String>,
    env: ChildEnv,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    bytes: Vec<u8>,
}

impl PwCatSink {
    fn new(program: PathBuf, sink: &str, env: ChildEnv) -> Self {
        Self {
            program,
            args: plan::pw_cat_args(sink),
            env,
            child: None,
            stdin: None,
            bytes: Vec::new(),
        }
    }

    fn spawn(&mut self) -> std::io::Result<()> {
        self.close();
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .envs(self.env.pairs())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        self.stdin = child.stdin.take();
        self.child = Some(child);
        Ok(())
    }

    /// Ends the child: closes its input so it plays out, then makes sure it
    /// is gone. Never fails (a failed `stop` would end the whole process).
    fn close(&mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + SINK_DRAIN;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }

    fn write_bytes(&mut self) -> std::io::Result<()> {
        match self.stdin.as_mut() {
            Some(pipe) => pipe.write_all(&self.bytes),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "pw-cat is not running",
            )),
        }
    }
}

impl Sink for PwCatSink {
    fn start(&mut self) -> SinkResult<()> {
        self.spawn()
            .map_err(|e| SinkError::ConnectionRefused(format!("pw-cat did not start: {e}")))
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.close();
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        match packet {
            AudioPacket::Samples(samples) => {
                let pcm = converter.f64_to_s16(&samples);
                plan::s16le_into(&pcm, &mut self.bytes);
            }
            // Only with the passthrough decoder, which is not enabled.
            AudioPacket::Raw(raw) => {
                self.bytes.clear();
                self.bytes.extend_from_slice(&raw);
            }
        }
        if self.write_bytes().is_ok() {
            return Ok(());
        }
        // pw-cat went away (PipeWire restart): start it again once and
        // repeat this packet. A second failure pauses the player.
        self.spawn()
            .and_then(|()| self.write_bytes())
            .map_err(|e| SinkError::OnWrite(format!("pw-cat: {e}")))
    }
}

impl Drop for PwCatSink {
    fn drop(&mut self) {
        self.close();
    }
}

#[async_trait::async_trait]
impl SignIn for Arc<ConnectDevice> {
    async fn begin(&self) -> ServiceResult<LoginStarted> {
        self.begin_login().await
    }

    async fn cancel(&self) {
        self.cancel_login().await;
    }

    async fn signed_in(&self) -> bool {
        ConnectDevice::signed_in(self).await
    }

    async fn give_address(&self, address: &str) -> ServiceResult<()> {
        let state = {
            let login = self.login.lock().await;
            login.as_ref().and_then(Login::waiting_state)
        };
        spotify::give_callback(&plan::device_redirect_uri(), state, address).await
    }
}

/// How one session ended.
enum SessionEnd {
    /// The daemon is stopping.
    Shutdown,
    /// Spotify refused the credentials.
    AuthFailed,
    /// The account is not Premium. Another try would end the same way.
    NoPremium,
    /// The session ended or could not be set up; try again later.
    Lost,
    /// Somebody signed in anew.
    Replaced,
}

/// The sign-in of a session, until Spotify has said that the account is Premium.
#[derive(Default)]
struct Unproven {
    /// It is a new one, and came with this refresh token.
    new: Option<Option<String>>,
    /// Spotify said so, and the sign-in is stored.
    proven: bool,
}

/// A sign-in that just happened and is not stored yet.
struct Fresh {
    credentials: Credentials,
    /// Refresh token of a sign-in in the browser on the Pi.
    refresh: Option<String>,
}

/// Without Spotify for longer than this it is worth a warning.
const NETWORK_PATIENCE: Duration = Duration::from_secs(120);

/// The store of songs, in numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Count {
    songs: usize,
    minutes: u64,
    mb: usize,
    failing: bool,
}

impl Count {
    fn of(songs: &LoadedSongs) -> Self {
        let whole = || songs.ahead.iter().filter(|song| song.is_whole());
        let ms: u64 = whole().map(|song| u64::from(song.duration_ms)).sum();
        Self {
            songs: whole().count(),
            minutes: ms / 60_000,
            mb: whole().map(LoadedSong::size).sum::<usize>() >> 20,
            failing: (songs.failing_since).is_some_and(|at| at.elapsed() >= STEADY),
        }
    }
}

#[derive(Debug, Default)]
struct Logged {
    told: Count,
    /// Another one since then.
    now: Option<(Count, Instant)>,
}

/// The Connect device. Cheap to share.
pub(crate) struct ConnectDevice {
    cfg: Arc<Config>,
    env: ChildEnv,
    events: EventBus,
    http: reqwest::Client,
    /// A sign-in that just completed, for the device thread.
    fresh: Mutex<Option<Fresh>>,
    /// What is known of the sign-in. Sent for every sign-in and refusal.
    standing: watch::Sender<Standing>,
    /// When Spotify last said that the account is not Premium.
    refused_at: Mutex<Option<tokio::time::Instant>>,
    /// Somebody wants music from such an account.
    look: Notify,
    /// The network may come long after the daemon.
    patience: Mutex<Patience>,
    /// The running Connect session.
    spirc: Mutex<Option<Spirc>>,
    /// Looks things up through the running session.
    catalog: Mutex<Option<Arc<SessionCatalog>>>,
    /// The running session itself, and the runtime it belongs to.
    session: Mutex<Option<(Session, Handle)>>,
    /// The library as it was read last. A new session asks only for what changed.
    saved: Arc<Saved>,
    /// Outlives a session that lost its connection.
    player: Mutex<Option<Arc<Player>>>,
    /// Gives the events of a new player to whoever follows them.
    players: mpsc::UnboundedSender<PlayerEventChannel>,
    /// The player itself ended.
    broken: Notify,
    /// The connection says nothing, and nobody has told it yet.
    silent: Notify,
    /// Where the loaded songs lie.
    room: Room,
    /// The songs that are to be loaded, as the player was told last.
    wanted: Mutex<Vec<String>>,
    /// What the log knows about the store.
    logged: Mutex<Logged>,
    /// Set from the loss of the connection until Spotify has the queue again.
    coast: Mutex<Option<Coast>>,
    /// A new session was asked to go on, and with what if it does not.
    adopting: Mutex<Option<(Instant, Coast)>>,
    /// The old queue while something else was picked and did not come yet.
    chosen: Mutex<Option<Coast>>,
    /// The songs that were played, for the way back.
    trail: Mutex<Trail>,
    /// The song is over and no other one came yet.
    ended: AtomicBool,
    /// The last play request that was over.
    over: AtomicU64,
    /// The play request the player is at.
    request: AtomicU64,
    /// What the player has loaded.
    playback: Mutex<Playback>,
    /// Whether it plays.
    playing: watch::Sender<bool>,
    /// What comes next, the devices and how it sounds.
    state: watch::Sender<LocalState>,
    starts: Mutex<Starts>,
    /// The player got something new that did not begin yet.
    loads: AtomicBool,
    /// Loads that failed in this session, as far as they were counted.
    failed: AtomicU64,
    /// The list that was given song by song, in another order than its own.
    ordered: Mutex<Option<PlayedList>>,
    /// Pause at the end of the song: asked for (`false`), or known to the session (`true`).
    stop_after: Mutex<Option<bool>>,
    /// Wakes the device thread when `fresh` was filled.
    signed_in: Notify,
    /// The owner wants a new connection.
    anew: Notify,
    /// The task waiting for the browser, while a sign-in runs.
    login: AsyncMutex<Option<Login>>,
}

impl std::fmt::Debug for ConnectDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No credentials in the debug output.
        f.debug_struct("ConnectDevice").finish_non_exhaustive()
    }
}

impl ConnectDevice {
    fn new(
        cfg: Arc<Config>,
        env: ChildEnv,
        events: EventBus,
        http: reqwest::Client,
        players: mpsc::UnboundedSender<PlayerEventChannel>,
    ) -> Self {
        let dir = plan::state_dir(&cfg);
        let stored =
            plan::credentials_file(&dir).is_file() || plan::refresh_token_file(&dir).is_file();
        let state = LocalState {
            sound: Some(in_steps(cfg.apps.spotify.sound())),
            ..LocalState::default()
        };
        Self {
            session: Mutex::new(None),
            state: watch::Sender::new(state),
            starts: Mutex::default(),
            loads: AtomicBool::new(false),
            failed: AtomicU64::new(0),
            ordered: Mutex::new(None),
            stop_after: Mutex::new(None),
            trail: Mutex::default(),
            player: Mutex::new(None),
            players,
            broken: Notify::new(),
            silent: Notify::new(),
            room: Room::find(cfg.media.xdg_runtime_dir.as_deref()),
            wanted: Mutex::default(),
            logged: Mutex::default(),
            coast: Mutex::new(None),
            adopting: Mutex::new(None),
            chosen: Mutex::new(None),
            ended: AtomicBool::new(false),
            over: AtomicU64::new(u64::MAX),
            request: AtomicU64::new(u64::MAX),
            standing: watch::Sender::new(Standing {
                stored,
                ..Standing::default()
            }),
            refused_at: Mutex::default(),
            look: Notify::new(),
            patience: Mutex::new(Patience::new(NETWORK_PATIENCE)),
            spirc: Mutex::new(None),
            catalog: Mutex::new(None),
            saved: Arc::default(),
            playback: Mutex::default(),
            playing: watch::channel(false).0,
            cfg,
            env,
            events,
            http,
            fresh: Mutex::new(None),
            signed_in: Notify::new(),
            anew: Notify::new(),
            login: AsyncMutex::new(None),
        }
    }

    /// Starts the device on its own thread. It stops when `shutdown` fires.
    pub(crate) fn spawn(
        cfg: Arc<Config>,
        env: ChildEnv,
        events: EventBus,
        http: reqwest::Client,
        shutdown: Shutdown,
    ) -> Arc<Self> {
        let (players, new_players) = mpsc::unbounded_channel();
        let device = Arc::new(Self::new(cfg, env, events, http, players));
        let runner = Arc::clone(&device);
        let started = std::thread::Builder::new()
            .name("spotify-connect".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(async {
                        let name = runner.cfg.apps.spotify.device_name.clone();
                        tokio::join!(
                            Arc::clone(&runner).run(shutdown.clone()),
                            runner.follow_player(new_players, shutdown.clone()),
                            discovery::run(&name, |c| runner.picked(c), shutdown),
                        );
                    }),
                    Err(e) => tracing::error!(error = %e, "Spotify device runtime did not start"),
                }
            });
        if let Err(e) = started {
            tracing::error!(error = %e, "Spotify device thread did not start");
        }
        device
    }

    fn dir(&self) -> PathBuf {
        plan::state_dir(&self.cfg)
    }

    /// `true` when a sign-in is stored or was just completed.
    pub(crate) async fn signed_in(&self) -> bool {
        self.standing.borrow().stored || lock(&self.fresh).is_some()
    }

    /// What is known of the sign-in, sent again for every sign-in and refusal.
    pub(crate) fn standing(&self) -> watch::Receiver<Standing> {
        self.standing.subscribe()
    }

    /// Spotify said this of the account, or is asked.
    fn premium(&self, premium: Premium) {
        self.standing.send_if_modified(|standing| {
            let news = standing.premium != premium;
            standing.premium = premium;
            news
        });
    }

    /// After a refusal the same account is asked for again only from here on.
    fn asks_again(&self) -> bool {
        self.standing.send_if_modified(|standing| {
            let missing = standing.premium == Premium::Missing;
            if missing {
                standing.premium = Premium::Asked;
            }
            missing
        })
    }

    /// The owner of a phone picked the car in the Spotify app.
    fn picked(&self, credentials: Credentials) {
        self.hand_over(Fresh {
            credentials,
            refresh: None,
        });
    }

    /// The client id librespot signs in with.
    fn client_id() -> String {
        SessionConfig::default().client_id
    }

    /// Starts the device sign-in and returns the authorize URL, to be opened
    /// in the browser on the Pi. A sign-in that is still waiting is cancelled
    /// first.
    pub(crate) async fn begin_login(self: &Arc<Self>) -> ServiceResult<LoginStarted> {
        let mut login = self.login.lock().await;
        if let Some(previous) = login.take() {
            previous.task.abort();
            let _ = previous.task.await;
        }
        let listener = TcpListener::bind(("127.0.0.1", plan::DEVICE_LOGIN_PORT))
            .await
            .map_err(|e| ServiceError::Unavailable(format!("callback port busy: {}", e.kind())))?;
        let verifier = code_verifier();
        let state = random_token();
        let redirect = plan::device_redirect_uri();
        let url = spotify::authorize_url_for(
            &self.cfg.apps.spotify.accounts_base,
            &Self::client_id(),
            &redirect,
            plan::DEVICE_SCOPES,
            &code_challenge(&verifier),
            &state,
        );
        let device = Arc::clone(self);
        let (ended, done) = oneshot::channel();
        let expected = state.clone();
        let task = tokio::spawn(async move {
            let end = match wait_for_callback(listener, plan::DEVICE_LOGIN_PATH, &state, LOGIN_TTL)
                .await
            {
                CallbackEnd::Code(code, stream) => {
                    match device.exchange_code(&code, &verifier, &redirect).await {
                        Ok(()) => {
                            tracing::info!("Spotify device sign-in completed");
                            respond(stream, "200 OK", SIGNED_IN_PAGE).await;
                            LoginEnd::SignedIn
                        }
                        Err(e) => {
                            tracing::warn!(kind = e.kind(), "Spotify device sign-in failed");
                            respond(stream, "502 Bad Gateway", FAILED_PAGE).await;
                            LoginEnd::Failed(e.message().to_string())
                        }
                    }
                }
                CallbackEnd::Refused => {
                    tracing::info!("Spotify device sign-in was refused");
                    LoginEnd::Refused
                }
                CallbackEnd::TimedOut => {
                    tracing::warn!("Spotify device sign-in timed out");
                    LoginEnd::TimedOut
                }
            };
            let _ = ended.send(end);
        });
        *login = Some(Login {
            task,
            state: expected,
        });
        tracing::info!("Spotify device sign-in started; waiting for the browser to return");
        Ok(LoginStarted { url, done })
    }

    /// Stops a sign-in that still waits and frees its port.
    async fn cancel_login(&self) {
        if let Some(waiting) = self.login.lock().await.take() {
            waiting.task.abort();
            let _ = waiting.task.await;
        }
    }

    /// Trades the code for tokens, keeps the refresh token on disk and hands
    /// the access token to the device thread.
    async fn exchange_code(&self, code: &str, verifier: &str, redirect: &str) -> ServiceResult<()> {
        let client_id = Self::client_id();
        let body = form_body(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", client_id.as_str()),
            ("code_verifier", verifier),
        ]);
        let url = format!(
            "{}/api/token",
            self.cfg.apps.spotify.accounts_base.trim_end_matches('/')
        );
        let response = self
            .http
            .post(url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                ServiceError::Unavailable(format!("Spotify sign-in: {}", e.without_url()))
            })?;
        if !response.status().is_success() {
            return Err(ServiceError::denied("Spotify refused the sign-in code"));
        }
        let v: Value = response
            .json()
            .await
            .map_err(|_| ServiceError::backend("Spotify sign-in reply was not JSON"))?;
        let reply = parse_token_reply(&v)
            .ok_or_else(|| ServiceError::backend("Spotify sign-in reply had no token"))?;
        self.hand_over(Fresh {
            credentials: Credentials::with_access_token(reply.access_token),
            refresh: reply.refresh_token,
        });
        Ok(())
    }

    fn hand_over(&self, fresh: Fresh) {
        *lock(&self.fresh) = Some(fresh);
        self.signed_in.notify_one();
    }

    /// Reads the stored reusable credentials.
    async fn load_credentials(&self) -> Option<Credentials> {
        let file = plan::credentials_file(&self.dir());
        let bytes = tokio::task::spawn_blocking(move || fsutil::read_optional(&file).ok())
            .await
            .ok()
            .flatten()
            .flatten()?;
        serde_json::from_slice(&bytes)
            .inspect_err(|_| tracing::warn!("the stored Spotify credentials are damaged"))
            .ok()
    }

    /// Stores the sign-in of a session, and what came with a new one.
    async fn keep(&self, session: &Session, fresh: Option<Option<String>>) {
        let credentials = Credentials {
            username: Some(session.username()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: session.auth_data(),
        };
        if fresh.is_none() && self.load_credentials().await.as_ref() == Some(&credentials) {
            self.premium(Premium::Fine);
            return;
        }
        let dir = self.dir();
        let written = tokio::task::spawn_blocking(move || {
            let bytes = serde_json::to_vec(&credentials).map_err(|e| e.to_string())?;
            fsutil::write_atomic_private(&plan::credentials_file(&dir), &bytes)
                .map_err(|e| e.to_string())?;
            if fresh == Some(None) {
                // The refresh token belongs to whoever was signed in before.
                let _ = std::fs::remove_file(plan::refresh_token_file(&dir));
            }
            Ok::<_, String>(fresh.flatten())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match written {
            Ok(refresh) => {
                if let Some(refresh) = refresh {
                    self.save_refresh(refresh).await;
                }
                tracing::info!("the Spotify sign-in of the player is stored");
                self.standing.send_replace(Standing {
                    stored: true,
                    premium: Premium::Fine,
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not store the Spotify sign-in of the player");
                self.standing.send_if_modified(|standing| {
                    standing.premium = Premium::Fine;
                    // Without a stored one it would be told as signed out.
                    standing.stored
                });
                self.events
                    .toast(ToastLevel::Warning, spotify::SAVE_FAILED_TOAST);
            }
        }
    }

    async fn save_refresh(&self, token: String) {
        let path = plan::refresh_token_file(&self.dir());
        let written = tokio::task::spawn_blocking(move || {
            fsutil::write_atomic_private(&path, token.as_bytes()).map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = written {
            tracing::warn!(error = %e, "could not save the Spotify device refresh token");
            self.events
                .toast(ToastLevel::Warning, spotify::SAVE_FAILED_TOAST);
        }
    }

    /// A new access token from the stored device refresh token, as
    /// credentials.
    async fn credentials_from_refresh(&self) -> Refreshed {
        let path = plan::refresh_token_file(&self.dir());
        let stored = tokio::task::spawn_blocking(move || std::fs::read_to_string(path).ok())
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let stored = stored.trim();
        if stored.is_empty() {
            return Refreshed::SignedOut;
        }
        let client_id = Self::client_id();
        let redirect = plan::device_redirect_uri();
        let scopes: Vec<&str> = plan::DEVICE_SCOPES.split(' ').collect();
        let client = match OAuthClientBuilder::new(&client_id, &redirect, scopes).build() {
            Ok(client) => client,
            Err(e) => {
                tracing::warn!(error = %e, "Spotify device token client could not be built");
                return Refreshed::SignedOut;
            }
        };
        let answer = tokio::time::timeout(TOKEN_BUDGET, client.refresh_token_async(stored)).await;
        match answer {
            Ok(Ok(token)) => {
                if !token.refresh_token.is_empty() && token.refresh_token != stored {
                    self.save_refresh(token.refresh_token.clone()).await;
                }
                Refreshed::Credentials(Credentials::with_access_token(token.access_token))
            }
            // The error text may quote the request: keep it out of the log.
            Ok(Err(e)) if plan::sign_in_is_void(&e.to_string()) => {
                tracing::warn!("Spotify refused the stored device sign-in");
                Refreshed::SignedOut
            }
            Ok(Err(_)) | Err(_) => {
                match lock(&self.patience).failed(false) {
                    Say::Info => tracing::info!("Spotify cannot be asked about the sign-in yet"),
                    Say::Warn => {
                        tracing::warn!(
                            "Spotify could not be asked about the stored device sign-in"
                        );
                    }
                    Say::Quiet => tracing::debug!("Spotify still cannot be asked"),
                }
                Refreshed::TryAgain
            }
        }
    }

    async fn run(self: Arc<Self>, shutdown: Shutdown) {
        let session = async |credentials, sign_in: &mut Unproven, shutdown: &mut Shutdown| {
            self.session(credentials, sign_in, shutdown).await
        };
        self.run_with(session, shutdown).await;
    }

    /// The device loop: find credentials, run a session, reconnect.
    async fn run_with(
        &self,
        session: impl AsyncFn(Credentials, &mut Unproven, &mut Shutdown) -> SessionEnd,
        mut shutdown: Shutdown,
    ) {
        let mut failures: u32 = 0;
        let mut told_owner = false;
        loop {
            let fresh = lock(&self.fresh).take();
            let (mut credentials, refresh) = match fresh {
                Some(fresh) => (Some(fresh.credentials), Some(fresh.refresh)),
                None => (self.load_credentials().await, None),
            };
            let mut try_again = false;
            if credentials.is_none() {
                match self.credentials_from_refresh().await {
                    Refreshed::Credentials(new) => credentials = Some(new),
                    Refreshed::SignedOut => {}
                    Refreshed::TryAgain => try_again = true,
                }
            }
            let Some(credentials) = credentials else {
                if try_again {
                    failures = failures.saturating_add(1);
                } else if !told_owner {
                    told_owner = true;
                    tracing::warn!("the Spotify Connect device has no sign-in");
                    let name = &self.cfg.apps.spotify.device_name;
                    self.events
                        .toast(ToastLevel::Info, plan::not_signed_in_toast(name));
                }
                tokio::select! {
                    _ = shutdown.wait() => return,
                    _ = self.signed_in.notified() => continue,
                    _ = self.anew.notified() => continue,
                    _ = tokio::time::sleep(plan::network_delay(failures)), if try_again => continue,
                    _ = self.events.internet_back(), if try_again => {
                        failures = 0;
                        continue;
                    }
                }
            };
            told_owner = false;

            let started = Instant::now();
            let new = refresh.is_some();
            let mut again = None;
            if let Some(refresh) = &refresh {
                again = Some(Fresh {
                    credentials: credentials.clone(),
                    refresh: refresh.clone(),
                });
            }
            let mut sign_in = Unproven {
                new: refresh,
                ..Unproven::default()
            };
            self.asks_again();
            let end = session(credentials, &mut sign_in, &mut shutdown).await;
            *lock(&self.catalog) = None;
            *lock(&self.session) = None;
            self.tell_online(false);
            self.session_over(matches!(end, SessionEnd::Lost));
            let unproven = new && !sign_in.proven;
            let lost = matches!(end, SessionEnd::Lost);
            match end {
                SessionEnd::Shutdown => return,
                SessionEnd::Replaced => {
                    failures = 0;
                    continue;
                }
                SessionEnd::AuthFailed if new => {
                    // Says nothing about the sign-in that is stored.
                    tracing::warn!("Spotify refused the new device sign-in");
                    self.standing.send_modify(|s| s.premium = Premium::Fine);
                    failures = failures.saturating_add(1);
                }
                SessionEnd::NoPremium => {
                    failures = 0;
                    tracing::warn!(
                        new_sign_in = unproven,
                        "the Spotify account has no Premium; nothing plays from it"
                    );
                    *lock(&self.refused_at) = Some(tokio::time::Instant::now());
                    let Standing { stored, premium } = *self.standing.borrow();
                    if unproven {
                        self.events
                            .toast(ToastLevel::Warning, plan::NOT_PREMIUM_TOAST);
                        // What is stored may belong to somebody else, and work.
                        self.premium(match stored {
                            true => Premium::Asked,
                            false => Premium::Missing,
                        });
                        told_owner = true;
                        continue;
                    }
                    if premium == Premium::Fine {
                        // Whoever asked again gets the answer there.
                        self.events.toast(ToastLevel::Warning, plan::NO_PREMIUM);
                    }
                    self.premium(Premium::Missing);
                    if !self.wanted_again(&mut shutdown).await {
                        return;
                    }
                    continue;
                }
                SessionEnd::AuthFailed => {
                    // The stored credentials are dead: forget them, so the
                    // next round uses the refresh token or asks the owner.
                    tracing::warn!("Spotify refused the device credentials");
                    let dir = self.dir();
                    let left = tokio::task::spawn_blocking(move || {
                        // Credentials made from the refresh token leave no
                        // file: then the token itself leads nowhere.
                        if std::fs::remove_file(plan::credentials_file(&dir)).is_err() {
                            let _ = std::fs::remove_file(plan::refresh_token_file(&dir));
                        }
                        plan::refresh_token_file(&dir).is_file()
                    })
                    .await
                    .unwrap_or(false);
                    self.standing.send_replace(Standing {
                        stored: left,
                        premium: Premium::Fine,
                    });
                    failures = failures.saturating_add(1);
                }
                SessionEnd::Lost => {
                    if unproven && let Some(again) = again {
                        // The network failed, not the sign-in: try it again,
                        // unless there is a newer one.
                        lock(&self.fresh).get_or_insert(again);
                    }
                    if started.elapsed() >= plan::STABLE_SESSION {
                        failures = 1;
                    } else {
                        failures = failures.saturating_add(1);
                    }
                }
            }
            let wait = match lost {
                true => plan::network_delay(failures),
                false => plan::reconnect_delay(failures),
            };
            tracing::info!(wait_s = wait.as_secs(), "Spotify device reconnects");
            tokio::select! {
                _ = shutdown.wait() => return,
                _ = tokio::time::sleep(wait) => {}
                _ = self.signed_in.notified() => {}
                _ = self.anew.notified() => {}
                // Not up to a minute later: the music is to go on with the Wi-Fi.
                _ = self.events.internet_back() => failures = 0,
            }
        }
    }

    /// Waits until somebody signs in, wants music or starts Spotify anew. Neither time nor
    /// the internet makes an account Premium. `false`: the daemon stops.
    async fn wanted_again(&self, shutdown: &mut Shutdown) -> bool {
        while lock(&self.fresh).is_none() {
            tokio::select! {
                _ = shutdown.wait() => return false,
                // It may be an old signal: only a sign-in that is there counts.
                _ = self.signed_in.notified() => {}
                _ = self.anew.notified() => break,
                _ = self.look.notified() => break,
            }
        }
        true
    }

    /// One Connect session, from sign-in to its end.
    async fn session(
        &self,
        credentials: Credentials,
        sign_in: &mut Unproven,
        shutdown: &mut Shutdown,
    ) -> SessionEnd {
        let spotify_cfg = &self.cfg.apps.spotify;
        let session_config = SessionConfig {
            device_id: plan::device_id(&spotify_cfg.device_name),
            tmp_dir: self.room.dir.clone(),
            ..SessionConfig::default()
        };
        let session = Session::new(session_config, None);
        let work = self.connect(&session, credentials, sign_in, shutdown);
        while_premium(&session, work).await
    }

    /// Connects a session and follows it to its end.
    async fn connect(
        &self,
        session: &Session,
        credentials: Credentials,
        sign_in: &mut Unproven,
        shutdown: &mut Shutdown,
    ) -> SessionEnd {
        let spotify_cfg = &self.cfg.apps.spotify;
        let mixer: Arc<dyn Mixer> = match SoftMixer::open(MixerConfig::default()) {
            Ok(mixer) => Arc::new(mixer),
            Err(e) => {
                tracing::warn!(error = %e, "Spotify device mixer did not open");
                return SessionEnd::Lost;
            }
        };
        let player = self.player_for(session);

        let connect_config = ConnectConfig {
            name: spotify_cfg.device_name.clone(),
            device_type: DeviceType::Automobile,
            initial_volume: u16::MAX,
            disable_volume: true,
            // What still plays here is newer than what Spotify remembers.
            wait_for_command: lock(&self.coast).is_some(),
            ..ConnectConfig::default()
        };
        // A network without internet may swallow the connection for minutes.
        let connecting = Spirc::new(connect_config, session.clone(), credentials, player, mixer);
        let Ok(connected) = tokio::time::timeout(CONNECT_BUDGET, connecting).await else {
            if let Say::Warn = lock(&self.patience).failed(false) {
                tracing::warn!("Spotify does not answer");
            }
            session.shutdown();
            return SessionEnd::Lost;
        };
        let (spirc, spirc_task) = match connected {
            Ok(pair) => pair,
            Err(e) => {
                // Only the kind: the message can carry account details.
                let kind = e.kind;
                let refused = matches!(
                    kind,
                    ErrorKind::PermissionDenied | ErrorKind::Unauthenticated
                );
                let say = lock(&self.patience).failed(false);
                match say {
                    _ if refused => tracing::warn!(?kind, "Spotify device could not connect"),
                    Say::Info => tracing::info!(?kind, "Spotify device cannot connect yet"),
                    Say::Warn => tracing::warn!(?kind, "Spotify device could not connect"),
                    Say::Quiet => tracing::debug!(?kind, "Spotify device still cannot connect"),
                }
                session.shutdown();
                return match e.kind {
                    ErrorKind::PermissionDenied | ErrorKind::Unauthenticated => {
                        SessionEnd::AuthFailed
                    }
                    _ => SessionEnd::Lost,
                };
            }
        };
        lock(&self.patience).over();
        tracing::info!(device = %spotify_cfg.device_name, "Spotify Connect device is online");
        let changes = spirc.changes();
        self.prepare_session(&spirc);
        *lock(&self.spirc) = Some(spirc);
        *lock(&self.session) = Some((session.clone(), Handle::current()));
        *lock(&self.catalog) = Some(Arc::new(SessionCatalog::new(
            session.clone(),
            Arc::clone(&self.saved),
        )));
        self.tell_online(true);

        self.follow(session, spirc_task, changes, sign_in, shutdown)
            .await
    }

    /// Follows a session that is connected.
    async fn follow(
        &self,
        session: &Session,
        spirc_task: impl Future<Output = ()>,
        mut changes: watch::Receiver<SpircView>,
        sign_in: &mut Unproven,
        shutdown: &mut Shutdown,
    ) -> SessionEnd {
        tokio::pin!(spirc_task);
        let mut proof = tokio::time::interval(PROOF_POLL);
        let mut line = tokio::time::interval(LINE_POLL);
        line.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut way = WayOut::default();
        // What was said about the connection before does not end this one.
        let _ = tokio::time::timeout(Duration::ZERO, self.silent.notified()).await;
        loop {
            tokio::select! {
                Ok(()) = changes.changed() => {
                    let view = changes.borrow_and_update().clone();
                    self.on_view(&view);
                }
                _ = line.tick() => {
                    // It comes a moment after the sign-in, together with the kind of account.
                    let known = session.get_user_attribute("type").is_some();
                    self.see_account(known.then(|| session.autoplay()));
                    // Its task may wait for ever on a line that is gone. A pick in the
                    // Spotify app and the play button then do nothing.
                    let why = if session.is_invalid() {
                        "Spotify stopped answering"
                    } else if way.moved(way_out()) {
                        "the car is on another network"
                    } else {
                        continue;
                    };
                    tracing::info!(why, "the Spotify device connects anew");
                    session.shutdown();
                    return SessionEnd::Lost;
                }
                _ = proof.tick(), if !sign_in.proven => {
                    // librespot sets this after it accepted the account.
                    if session.get_user_attribute("type").as_deref() == Some("premium") {
                        sign_in.proven = true;
                        self.keep(session, sign_in.new.take()).await;
                    }
                }
                _ = self.signed_in.notified() => {
                    if lock(&self.fresh).is_none() {
                        // The signal of the sign-in that this session uses.
                        continue;
                    }
                    let same = lock(&self.fresh).as_ref().is_some_and(|f| {
                        f.refresh.is_none() && f.credentials.username == Some(session.username())
                    });
                    if same {
                        // Picked again by the same person: the music goes on.
                        lock(&self.fresh).take();
                        continue;
                    }
                    self.say_goodbye();
                    let _ = tokio::time::timeout(SPIRC_GOODBYE, &mut spirc_task).await;
                    session.shutdown();
                    return SessionEnd::Replaced;
                }
                // The goodbye was said by `restart`.
                _ = self.anew.notified() => {
                    let _ = tokio::time::timeout(SPIRC_GOODBYE, &mut spirc_task).await;
                    session.shutdown();
                    return SessionEnd::Replaced;
                }
                _ = &mut spirc_task => {
                    tracing::warn!("Spotify Connect session ended");
                    session.shutdown();
                    return SessionEnd::Lost;
                }
                _ = shutdown.wait() => {
                    self.say_goodbye();
                    let _ = tokio::time::timeout(SPIRC_GOODBYE, &mut spirc_task).await;
                    session.shutdown();
                    return SessionEnd::Shutdown;
                }
                _ = self.broken.notified() => {
                    session.shutdown();
                    return SessionEnd::Lost;
                }
                _ = self.silent.notified() => {
                    session.shutdown();
                    return SessionEnd::Lost;
                }
            }
        }
    }

    /// The player for a new session. One that still has music goes on with it.
    fn player_for(&self, session: &Session) -> Arc<Player> {
        let mut kept = lock(&self.player);
        if let Some(player) = kept.as_ref().filter(|p| !p.is_invalid()) {
            player.set_session(session.clone());
            return Arc::clone(player);
        }
        let sound = self.sound();
        let config = PlayerConfig {
            bitrate: bitrate(sound),
            normalisation: sound.same_loudness,
            ..PlayerConfig::default()
        };
        let program = self.cfg.media.pw_cat_path.clone();
        let target = self.cfg.media.media_sink.clone();
        let env = self.env.clone();
        let player = Player::new(
            config,
            session.clone(),
            // Always full: the volume knob of the car is the one that counts.
            Box::new(NoOpVolume),
            move || Box::new(PwCatSink::new(program, &target, env)) as Box<dyn Sink>,
        );
        player.set_episode_speed(lock(&self.playback).speed());
        let spotify = &self.cfg.apps.spotify;
        let limits = (self.room).limits(spotify.ahead_minutes, spotify.ahead_max_mb);
        player.set_ahead(limits);
        lock(&self.wanted).clear();
        let _ = self.players.send(player.get_player_event_channel());
        *kept = Some(Arc::clone(&player));
        player
    }

    fn sound(&self) -> SoundSettings {
        let sound = self.state.borrow().sound;
        sound.unwrap_or_else(|| self.cfg.apps.spotify.sound())
    }

    /// What the account says about similar songs. Until it says so the last word counts.
    fn see_account(&self, similar: Option<bool>) {
        self.state.send_if_modified(|state| {
            let news = similar.is_some() && state.account_similar != similar;
            state.account_similar = similar.or(state.account_similar);
            news
        });
    }

    /// Tells a new session what the owner set.
    fn prepare_session(&self, spirc: &Spirc) {
        self.failed.store(0, Ordering::SeqCst);
        // It is offline when one of these fails, and that shows by itself.
        let _ = spirc.set_autoplay(self.sound().similar_songs);
        let _ = spirc.set_episode_speed(lock(&self.playback).speed());
        if let Some(known) = lock(&self.stop_after).as_mut() {
            *known = false;
            let _ = spirc.stop_after_track(true);
        }
    }

    /// The session changed something, or tells what became of a command.
    fn on_view(&self, view: &SpircView) {
        self.settle(view);
        let before = self.failed.swap(view.loads_failed, Ordering::SeqCst);
        lock(&self.starts).failed += view.loads_failed.saturating_sub(before);
        if view.loads_failed > before {
            self.choice_failed();
        }

        // Until the session has the queue again it knows nothing of what plays.
        let coasts = lock(&self.coast).is_some()
            || lock(&self.adopting).is_some()
            || lock(&self.chosen).is_some();
        let place = self.place(view).filter(|_| view.active && !coasts);
        let context = place.as_ref().and_then(|place| place.context.clone());
        if let Some(place) = place {
            let news = lock(&self.playback).placed(place);
            self.tell(news);
        }

        let me = plan::device_id(&self.cfg.apps.spotify.device_name);
        let devices = view.devices.iter().map(|d| MusicDevice {
            here: d.id == me,
            id: d.id.clone(),
            name: d.name.clone(),
            kind: device_kind(&d.kind),
            active: d.active,
        });
        let devices: Vec<_> = devices.collect();
        let next = view.next.iter().filter(|_| view.active).map(next_song);
        let next: Vec<_> = next.collect();
        self.state.send_if_modified(|state| {
            let mut news = state.devices != devices;
            state.devices = devices;
            if !coasts {
                news |= state.context_uri != context;
                state.context_uri = context;
                news |= state.comes_next(next);
            }
            news
        });

        let mut stop_after = lock(&self.stop_after);
        match *stop_after {
            Some(_) if view.stops_after_track => *stop_after = Some(true),
            // The song is over.
            Some(true) => {
                *stop_after = None;
                self.tell_stop(false);
            }
            _ => {}
        }
    }

    fn tell_stop(&self, on: bool) {
        self.state.send_if_modified(|state| {
            let news = state.stops_after_song != on;
            state.stops_after_song = on;
            news
        });
    }

    fn tell_online(&self, online: bool) {
        self.state.send_if_modified(|state| {
            let news = state.online != online;
            state.online = online;
            news
        });
    }

    /// Where the current song of a session stands.
    fn place(&self, view: &SpircView) -> Option<Place> {
        let context = match view.context_uri.as_deref()? {
            SONG_BY_SONG => self.own_order(view).map(|list| list.uri),
            context => page_of(context),
        };
        Some(Place {
            uri: view.current.clone()?,
            context,
            origin: origin(view.from),
            last_of_list: view.last_of_list.clone(),
            shuffle: view.shuffle,
            repeat: repeat(view),
        })
    }

    /// The list of a session that was given its songs one by one, when it was from here.
    fn own_order(&self, view: &SpircView) -> Option<PlayedList> {
        let ordered = lock(&self.ordered);
        let of_it = |list: &&PlayedList| {
            let last = view.last_of_list.as_ref();
            last.is_some_and(|last| list.songs.contains(last))
        };
        ordered.as_ref().filter(of_it).cloned()
    }

    /// What a session leaves behind that lost its connection.
    fn left_by(&self, view: SpircView) -> Coast {
        let ordered = match view.context_uri.as_deref() {
            Some(SONG_BY_SONG) => Some(self.own_order(&view)),
            _ => None,
        };
        let (context, order) = match ordered {
            None => (view.context_uri.clone(), Vec::new()),
            Some(Some(list)) => (Some(list.uri), list.songs),
            Some(None) => (None, Vec::new()),
        };
        Coast {
            order,
            last_of_list: view.last_of_list.clone(),
            shuffle: view.shuffle,
            repeat: repeat(&view),
            ..Coast::new(context, view.next.iter().map(next_song).collect())
        }
    }

    /// The session ended. What is loaded plays on when only the connection was `lost`.
    fn session_over(&self, lost: bool) {
        let view = lock(&self.spirc).take().map(|spirc| spirc.view());
        let loaded = lock(&self.playback).now().is_some();
        let healthy = lock(&self.player).as_ref().is_some_and(|p| !p.is_invalid());
        if lost && loaded && healthy {
            // The new session had no time to take the queue.
            let back = lock(&self.adopting).take().map(|(_, coast)| coast);
            let back = back.or_else(|| lock(&self.chosen).take());
            let mut coast = lock(&self.coast);
            if coast.is_none() {
                let active = view.filter(|view| view.active);
                *coast = back.or_else(|| active.map(|view| self.left_by(view)));
            }
            let coasts = coast.is_some();
            let dry = coast.as_ref().is_some_and(|coast| coast.dry);
            drop(coast);
            if coasts {
                let count = self.count();
                tracing::info!(
                    songs = count.songs,
                    minutes = count.minutes,
                    mb = count.mb,
                    "Spotify lost its connection; what is loaded plays on"
                );
                // Each try to connect ends here: what is over stays over.
                if dry || self.stays_paused() {
                } else if let Some(late) = self.awaited() {
                    self.leave(late);
                } else if self.ended.load(Ordering::SeqCst) {
                    self.advance(None);
                }
                return;
            }
        }
        *lock(&self.adopting) = None;
        let player = lock(&self.player).take();
        if let Some(player) = player {
            player.stop();
            // Its end waits for what it still loads, and without a network that can take
            // minutes. The next session must not wait for it.
            let end = std::thread::Builder::new().name("spotify-player-end".into());
            if let Err(e) = end.spawn(move || drop(player)) {
                tracing::debug!(error = %e, "the old Spotify player ended at once");
            }
        }
        self.stopped();
    }

    /// Follows the player, whatever becomes of the sessions.
    async fn follow_player(
        &self,
        mut players: mpsc::UnboundedReceiver<PlayerEventChannel>,
        mut shutdown: Shutdown,
    ) {
        // The other end is gone until there is a player.
        let mut events = mpsc::unbounded_channel().1;
        let mut open = false;
        let mut care = tokio::time::interval(CARE);
        care.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut listen = tokio::time::interval(LISTEN);
        listen.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait() => return,
                Some(new) = players.recv() => (events, open) = (new, true),
                _ = care.tick() => self.look_after(),
                _ = listen.tick() => self.listen(),
                event = events.recv(), if open => {
                    let Some(event) = event else {
                        open = false;
                        if lock(&self.player).as_ref().is_some_and(|p| p.is_invalid()) {
                            self.broken.notify_one();
                        }
                        continue;
                    };
                    self.on_player(event);
                }
            }
        }
    }

    /// The song that is to play and does not come.
    fn awaited(&self) -> Option<Awaited> {
        let songs = lock(&self.player).as_ref()?.loaded();
        songs.awaited.filter(|song| song.play)
    }

    fn count(&self) -> Count {
        let songs = lock(&self.player).as_ref().map(|p| p.loaded());
        Count::of(&songs.unwrap_or_default())
    }

    /// Nothing sounds, because a song does not come: a loaded one plays instead. A dead
    /// connection may take minutes to say so.
    fn listen(&self) {
        let online = lock(&self.spirc).is_some();
        if self.gives_up(online) {
            self.silent.notify_one();
        }
    }

    /// Whether a connection that is there does not bring the next song.
    fn gives_up(&self, online: bool) -> bool {
        let Some(late) = self.awaited() else {
            return false;
        };
        let known = lock(&self.playback).now().and_then(|now| now.uri);
        // It broke off, or the one before was over: nobody waits for just this one.
        let follows = self.ended.load(Ordering::SeqCst) || known == late.uri.to_uri().ok();
        let since = late.since.elapsed();
        if since < if follows { LATE } else { CHOSEN_LATE } {
            return false;
        }
        if self.falls_silent() {
            let count = self.count();
            tracing::info!(
                seconds = since.as_secs(),
                online,
                songs = count.songs,
                "the next song does not come"
            );
        }
        if lock(&self.adopting).is_some() {
            // See `look_after`.
            return false;
        }
        if online {
            return self.stock().goes_on();
        }
        if lock(&self.coast).as_ref().is_some_and(|coast| !coast.dry) {
            self.leave(late);
        }
        false
    }

    /// The screen is not to say that it plays. `true` when it did.
    fn falls_silent(&self) -> bool {
        let silent = {
            let mut state = lock(&self.playback);
            let now = state.now().filter(|now| now.playing);
            now.and_then(|now| {
                let at = u32::try_from(now.position_ms.unwrap_or(0)).unwrap_or(0);
                state.moved(at, false)
            })
        };
        let played = silent.is_some();
        if played {
            self.tell(silent);
            self.set_playing(false);
        }
        played
    }

    /// Whether somebody paused while a song did not come. It stays silent then, and that song
    /// is the next one.
    fn stays_paused(&self) -> bool {
        let songs = lock(&self.player).as_ref().map(|p| p.loaded());
        let late = songs.and_then(|songs| songs.awaited);
        let Some(late) = late.filter(|song| !song.play) else {
            return false;
        };
        self.put_off(late);
        let following = lock(&self.coast).as_mut().map(|coast| {
            coast.pause(true);
            coast.next.iter().cloned().collect()
        });
        self.state
            .send_if_modified(|state| following.is_some_and(|next| state.comes_next(next)));
        self.falls_silent();
        true
    }

    /// Plays what is loaded in place of a song that does not come.
    fn leave(&self, late: Awaited) {
        self.put_off(late);
        self.advance(None);
    }

    /// The song that does not come is the next one of the old queue.
    fn put_off(&self, late: Awaited) {
        if let (Some(coast), Ok(uri)) = (lock(&self.coast).as_mut(), late.uri.to_uri()) {
            let song = NextSong {
                uri,
                uid: None,
                origin: MusicOrigin::List,
            };
            coast.put_off(song, late.position_ms);
        }
    }

    /// Loads the next songs, and sees that music goes on after a new connection.
    fn look_after(&self) {
        self.log_store();
        // A song that is on its way is better than none.
        let alone = self.awaited().is_some() && !self.stock().goes_on();
        let wait = if alone { ADOPT_ALONE } else { ADOPT_WAIT };
        let late = {
            let mut adopting = lock(&self.adopting);
            let late = |(at, _): &mut (Instant, Coast)| at.elapsed() >= wait;
            adopting.take_if(late).map(|(_, coast)| coast)
        };
        if let Some(coast) = late {
            // It answered at first and then did not. What is loaded goes on.
            *lock(&self.coast) = Some(coast);
            if self.stays_paused() {
            } else if let Some(late) = self.awaited() {
                if lock(&self.spirc).is_some() {
                    // It has the queue and does not bring the song: it counts as lost.
                    self.silent.notify_one();
                } else {
                    self.leave(late);
                }
            } else if self.ended.load(Ordering::SeqCst) {
                self.advance(None);
            } else if let Some(player) = lock(&self.player).as_ref() {
                // It was paused in the middle of a song.
                player.play();
            }
            return;
        }
        let Some(view) = lock(&self.spirc).as_ref().map(Spirc::view) else {
            return;
        };
        self.settle(&view);
        // The old queue still counts until the session has it.
        let coast = lock(&self.coast).as_ref().map(|coast| {
            let next = coast.next.iter();
            next.map(|song| song.uri.clone()).collect::<Vec<_>>()
        });
        let next = match coast {
            Some(next) => next,
            None if view.active => view.next.into_iter().map(|song| song.uri).collect(),
            None => return,
        };
        self.load_ahead(next);
    }

    /// Tells the player which songs come next.
    fn load_ahead(&self, next: Vec<String>) {
        let plays = lock(&self.playback).now().is_some_and(|now| {
            now.playing && now.position_ms.is_some_and(|at| at >= AHEAD_AFTER_MS)
        });
        // In this order everywhere.
        let player = lock(&self.player);
        let mut wanted = lock(&self.wanted);
        if self.cfg.apps.spotify.ahead_minutes == 0 || !plays || next.is_empty() || *wanted == next
        {
            return;
        }
        if let Some(player) = player.as_ref() {
            let uris = next.iter().filter_map(|uri| SpotifyUri::from_uri(uri).ok());
            player.preload_ahead(uris.collect());
            *wanted = next;
        }
    }

    /// The store in numbers, whenever it stands still.
    fn log_store(&self) {
        let count = self.count();
        let mut logged = lock(&self.logged);
        if count == logged.told {
            logged.now = None;
            return;
        }
        match logged.now {
            Some((now, at)) if now == count => {
                if at.elapsed() >= STEADY {
                    *logged = Logged {
                        told: count,
                        now: None,
                    };
                    tracing::info!(
                        songs = count.songs,
                        minutes = count.minutes,
                        mb = count.mb,
                        failing = count.failing,
                        "songs loaded ahead"
                    );
                }
            }
            _ => logged.now = Some((count, Instant::now())),
        }
    }

    /// Forgets the old queue once the player follows Spotify again: also when the phone
    /// started other music here, which does not come by [`Self::send_coasting`].
    fn settle(&self, view: &SpircView) {
        let at = self.request.load(Ordering::SeqCst);
        if view.active && view.play_request_id.is_some_and(|own| own >= at) {
            *lock(&self.coast) = None;
            *lock(&self.chosen) = None;
        }
    }

    /// Something else was picked. The old queue counts again when that cannot be had.
    fn chose_other(&self) {
        let old = lock(&self.coast).take();
        if old.is_some() {
            *lock(&self.chosen) = old;
        }
    }

    /// What was picked cannot be had: the old song and its queue go on.
    fn choice_failed(&self) {
        let Some(coast) = lock(&self.chosen).take() else {
            return;
        };
        let over = self.ended.load(Ordering::SeqCst) && !coast.dry;
        *lock(&self.coast) = Some(coast);
        if over {
            // The old song ended while the new music was waited for.
            let spirc = lock(&self.spirc);
            self.song_over(spirc.as_ref(), true);
        }
    }

    /// The song is over, and no session has the queue: does what it would do.
    fn song_over(&self, spirc: Option<&Spirc>, whole: bool) {
        let stops = {
            let mut held = lock(&self.coast);
            let Some(coast) = held.as_mut() else {
                return;
            };
            let stops = lock(&self.stop_after).take().is_some();
            if stops {
                coast.pause(true);
            }
            stops
        };
        if stops {
            if let Some(spirc) = spirc {
                let _ = spirc.stop_after_track(false);
            }
            // In this order: whoever sees no timer any more sees the silence too.
            self.ran_dry();
            self.tell_stop(false);
            return;
        }
        let song = self.current_song().filter(|_| whole);
        if let Some((song, _)) = song.filter(|(song, _)| {
            let repeats = lock(&self.coast).as_ref().map(|coast| coast.repeat);
            repeats == Some(RepeatMode::One) && self.stock().has(&song.uri)
        }) {
            return self.go_on_with(spirc, &song, 0);
        }
        if let Some(coast) = lock(&self.coast).as_mut() {
            // It cannot repeat, and the one after it is not to do so in its place.
            coast.play_on();
        }
        self.advance(spirc);
    }

    /// The song that is loaded, and where in it.
    fn current_song(&self) -> Option<(NextSong, u32)> {
        let now = lock(&self.playback).now()?;
        let song = NextSong {
            uri: now.uri?,
            uid: None,
            origin: now.origin.unwrap_or(MusicOrigin::List),
        };
        let at = now.position_ms.unwrap_or(0);
        Some((song, u32::try_from(at).unwrap_or(0)))
    }

    /// Plays this song of the old queue: through a new session if there is one, else what is
    /// loaded of it.
    fn go_on_with(&self, spirc: Option<&Spirc>, song: &NextSong, position_ms: u32) {
        if let Some(spirc) = spirc {
            let load = self.hand_back(song, position_ms);
            self.adopt(spirc, load);
            return;
        }
        if let (Some(player), Ok(uri)) =
            (lock(&self.player).as_ref(), SpotifyUri::from_uri(&song.uri))
        {
            player.load(uri, true, position_ms);
        }
    }

    /// What a new session gets of the old queue. The queue is kept until the music plays
    /// there: the connection can break again before.
    fn hand_back(&self, song: &NextSong, position_ms: u32) -> Load {
        let coast = lock(&self.coast).take().unwrap_or_default();
        let load = coast.load(song, position_ms);
        *lock(&self.adopting) = Some((Instant::now(), coast));
        load
    }

    /// Goes to the next song after the connection was lost: through a new session if there
    /// is one, else with what is loaded. The caller holds no lock but that of `spirc`.
    fn advance(&self, spirc: Option<&Spirc>) {
        let stock = self.stock();
        let mut held = lock(&self.coast);
        let Some(coast) = held.as_mut() else {
            return;
        };
        if let Some(spirc) = spirc
            && let Some(load) = coast.load_next()
        {
            let kept = held.take().unwrap_or_default();
            drop(held);
            *lock(&self.adopting) = Some((Instant::now(), kept));
            self.adopt(spirc, load);
            return;
        }
        let next = coast.advance(&stock);
        let torn = stock.playing.filter(|song| next.is_none() && !song.whole);
        if let Some(song) = &torn {
            // It broke off in the middle, and is heard from its start later.
            let origin = lock(&self.playback).now().and_then(|now| now.origin);
            coast.first(NextSong {
                uri: song.uri.clone(),
                uid: None,
                origin: origin.unwrap_or(MusicOrigin::List),
            });
        }
        let place = next.as_ref().map(|song| coast.place(song));
        let following = coast.next.iter().cloned().collect();
        drop(held);
        if torn.is_some()
            && let Some(player) = lock(&self.player).as_ref()
        {
            player.pause();
        }
        self.state
            .send_if_modified(|state| state.comes_next(following));
        if let Some(place) = place {
            // The song is not there yet, so this is no news.
            let _ = lock(&self.playback).placed(place);
        }
        match next {
            Some(song) => {
                lock(&self.trail).forward(&song.uri);
                self.go_on_with(None, &song, 0);
            }
            None => self.ran_dry(),
        }
    }

    /// Gives the queue back to Spotify.
    fn adopt(&self, spirc: &Spirc, load: Load) {
        let songs = self.count().songs;
        tracing::info!(songs, "Spotify is connected again and goes on");
        if let Err(e) = self.load(spirc, load) {
            tracing::debug!(kind = ?e.kind, "the new session did not take the queue");
        }
    }

    /// Nothing more is loaded. The last song stays on the screen, at its end.
    fn ran_dry(&self) {
        tracing::info!("the loaded songs are over");
        let now = {
            let mut state = lock(&self.playback);
            let end = state.now().and_then(|now| now.duration_ms).unwrap_or(0);
            state.moved(u32::try_from(end).unwrap_or(0), false)
        };
        if let Some(now) = now {
            self.events
                .publish(CoreEvent::NowPlaying(Some(Arc::new(now))));
        }
        self.set_playing(false);
        if self.awaited().is_some()
            && let Some(player) = lock(&self.player).as_ref()
        {
            // It does not begin by itself when the phone has taken over.
            player.pause();
        }
    }

    /// Does what it can without Spotify, or with a session that does not have the queue yet.
    /// `None` for what only a session can do.
    fn send_coasting(
        &self,
        spirc: Option<&Spirc>,
        command: &LocalCommand,
    ) -> Option<ServiceResult<()>> {
        if let Some(spirc) = spirc {
            self.settle(&spirc.view());
        }
        if matches!(command, LocalCommand::Pause)
            && let Some((_, mut coast)) = lock(&self.adopting).take()
        {
            // Without this the music would start after the pause, when Spotify is late.
            coast.pause(self.ended.load(Ordering::SeqCst));
            *lock(&self.coast) = Some(coast);
            return None;
        }
        if matches!(command, LocalCommand::Pause)
            && let Some(mut coast) = lock(&self.chosen).take()
        {
            // The session gives up what was picked, and does not know what still plays.
            let ended = self.ended.load(Ordering::SeqCst);
            coast.pause(ended);
            *lock(&self.coast) = Some(coast);
            if ended {
                self.ran_dry();
            } else {
                self.pause_player();
            }
            return None;
        }
        let player = lock(&self.player).clone()?;
        let dry = lock(&self.coast).as_ref()?.dry;
        let over = || ServiceError::unavailable("No internet, and nothing more is loaded");
        match command {
            LocalCommand::Resume if dry => {
                if spirc.is_none() && !self.stock().goes_on() {
                    return Some(Err(over()));
                }
                self.advance(spirc);
            }
            LocalCommand::Resume => {
                let paused = lock(&self.playback).now().is_some_and(|now| !now.playing);
                match self.current_song().filter(|_| paused && spirc.is_some()) {
                    // Silent anyway: the best moment.
                    Some((song, at)) => self.go_on_with(spirc, &song, at),
                    None => player.play(),
                }
            }
            LocalCommand::Pause if dry => {
                // It is silent already, and does not go on with the internet.
                if let Some(coast) = lock(&self.coast).as_mut() {
                    coast.pause(true);
                }
            }
            LocalCommand::Pause => player.pause(),
            LocalCommand::Seek(ms) => player.seek(*ms),
            LocalCommand::Previous => {
                if !self.go_back(spirc) {
                    player.seek(0);
                }
            }
            LocalCommand::Next if spirc.is_none() && !self.stock().goes_on() => {
                return Some(Err(over()));
            }
            LocalCommand::Next => {
                if let Some(coast) = lock(&self.coast).as_mut() {
                    coast.skip();
                }
                self.advance(spirc);
            }
            LocalCommand::SkipTo { uri, .. } if spirc.is_none() && !self.stock().has(uri) => {
                return Some(Err(over()));
            }
            LocalCommand::SkipTo { uri, uid } => {
                let mut held = lock(&self.coast);
                if !held.as_mut()?.go_to(uri, uid.as_deref()) {
                    return Some(Err(ServiceError::not_found(NOT_NEXT)));
                }
                drop(held);
                self.advance(spirc);
            }
            _ if spirc.is_none() => return Some(Err(over())),
            LocalCommand::Shuffle(_)
            | LocalCommand::Repeat(_)
            | LocalCommand::Volume(_)
            | LocalCommand::Queue(_)
            | LocalCommand::RemoveQueued(_)
            | LocalCommand::MoveQueued { .. }
            | LocalCommand::ClearQueue => {
                return Some(Err(ServiceError::unavailable(
                    "Spotify can do that from the next song on",
                )));
            }
            // Nobody tells when that fails.
            LocalCommand::TakeOver => {
                *lock(&self.coast) = None;
                return None;
            }
            // Other music, see `chose_other`.
            _ => return None,
        }
        Some(Ok(()))
    }

    /// Goes back to the song that was played before this one, if this one has just begun and
    /// the other is still loaded. This one comes after it.
    fn go_back(&self, spirc: Option<&Spirc>) -> bool {
        let Some((shown, at)) = self.current_song() else {
            return false;
        };
        if u64::from(at) > BACK_WITHIN_MS {
            return false;
        }
        let songs = lock(&self.player).as_ref().map(|p| p.loaded());
        let songs = songs.unwrap_or_default();
        let whole = songs.behind.iter().chain(&songs.ahead);
        let whole = whole.filter(|song| song.is_whole());
        let there: Vec<_> = whole.filter_map(|song| song.uri.to_uri().ok()).collect();
        let list = |uri: String| NextSong {
            uri,
            uid: None,
            origin: MusicOrigin::List,
        };
        let (left, before) = {
            let mut trail = lock(&self.trail);
            let left = trail.now().map(String::from);
            let Some(before) = trail.back(|uri| there.iter().any(|song| song == uri)) else {
                return false;
            };
            (left, list(before))
        };
        // After two quick steps the first of them is not on the screen yet.
        let left = left.filter(|uri| *uri != shown.uri).map_or(shown, list);
        let told = lock(&self.coast).as_mut().map(|coast| {
            coast.first(left);
            coast.last_of_list = Some(before.uri.clone());
            (coast.place(&before), coast.next.iter().cloned().collect())
        });
        if let Some((place, next)) = told {
            self.state.send_if_modified(|state| state.comes_next(next));
            // The song is not there yet, so this is no news.
            let _ = lock(&self.playback).placed(place);
        }
        self.go_on_with(spirc, &before, 0);
        true
    }

    /// Pauses what the player plays, whoever started it.
    fn pause_player(&self) {
        let plays = lock(&self.playback).now().is_some_and(|now| now.playing);
        if let Some(player) = lock(&self.player).as_ref().filter(|_| plays) {
            player.pause();
        }
    }

    fn say_goodbye(&self) {
        if let Some(spirc) = lock(&self.spirc).as_ref() {
            let _ = spirc.shutdown();
        }
    }

    /// Follows the player and publishes what changed, ahead of the next Web
    /// API poll and also without one.
    fn on_player(&self, event: PlayerEvent) {
        let begins = matches!(event, PlayerEvent::Playing { .. });
        let placed = begins || matches!(event, PlayerEvent::TrackChanged { .. });
        match &event {
            PlayerEvent::PlayRequestIdChanged { play_request_id } => {
                self.request.store(*play_request_id, Ordering::SeqCst);
                self.loads.store(true, Ordering::SeqCst);
            }
            // A song for later that cannot be had stops nothing.
            PlayerEvent::Unavailable { .. } if self.stock().playing.is_some() => {}
            PlayerEvent::EndOfTrack {
                play_request_id, ..
            }
            | PlayerEvent::Unavailable {
                play_request_id, ..
            } => {
                self.ended.store(true, Ordering::SeqCst);
                // A song that breaks off says so again until another one plays.
                if self.over.swap(*play_request_id, Ordering::SeqCst) != *play_request_id {
                    let spirc = lock(&self.spirc);
                    if let Some(spirc) = spirc.as_ref() {
                        self.settle(&spirc.view());
                    }
                    let whole = matches!(event, PlayerEvent::EndOfTrack { .. });
                    self.song_over(spirc.as_ref(), whole);
                }
            }
            PlayerEvent::Playing { .. } => {
                self.ended.store(false, Ordering::SeqCst);
                *lock(&self.adopting) = None;
                if self.loads.load(Ordering::SeqCst) {
                    *lock(&self.chosen) = None;
                }
            }
            // The next song stands ready, but silence was wanted after the last one. It does
            // not begin by itself when the connection breaks later.
            PlayerEvent::Paused { .. } if self.loads.load(Ordering::SeqCst) => {
                self.ended.store(false, Ordering::SeqCst);
            }
            _ => {}
        }
        let changed = {
            let mut state = lock(&self.playback);
            match event {
                PlayerEvent::TrackChanged { audio_item } => {
                    lock(&self.trail).plays(&audio_item.uri);
                    state.loaded(describe(&audio_item));
                    None
                }
                PlayerEvent::Playing { position_ms, .. } => state.moved(position_ms, true),
                PlayerEvent::Paused { position_ms, .. } => state.moved(position_ms, false),
                PlayerEvent::Seeked { position_ms, .. }
                | PlayerEvent::PositionCorrection { position_ms, .. } => state.sought(position_ms),
                PlayerEvent::VolumeChanged { volume } => {
                    state.volume(volume);
                    state.now()
                }
                PlayerEvent::Stopped { .. } | PlayerEvent::SessionDisconnected { .. } => {
                    drop(state);
                    self.stopped();
                    None
                }
                _ => None,
            }
        };
        if let Some(now) = changed {
            let playing = now.playing;
            self.events
                .publish(CoreEvent::NowPlaying(Some(Arc::new(now))));
            self.set_playing(playing);
        }
        if placed {
            // The session may have told this before the player had the song.
            let view = lock(&self.spirc).as_ref().map(Spirc::view);
            if let Some(view) = view {
                self.on_view(&view);
            }
        }
        // Last: whoever waits for it looks at the song then.
        if begins && self.loads.swap(false, Ordering::SeqCst) {
            lock(&self.starts).begun += 1;
        }
    }

    /// Nothing is loaded in this player any more.
    fn stopped(&self) {
        *lock(&self.coast) = None;
        *lock(&self.chosen) = None;
        *lock(&self.stop_after) = None;
        self.state.send_if_modified(|state| {
            let had = state.stops_after_song || state.context_uri.is_some();
            state.stops_after_song = false;
            state.context_uri = None;
            state.comes_next(Vec::new()) || had
        });
        self.ended.store(false, Ordering::SeqCst);
        *lock(&self.trail) = Trail::default();
        lock(&self.wanted).clear();
        if let Some(player) = lock(&self.player).as_ref() {
            // They take room.
            player.preload_ahead(Vec::new());
        }
        let had = {
            let mut state = lock(&self.playback);
            let had = state.now().is_some();
            state.stopped();
            had
        };
        if had {
            self.events.publish(CoreEvent::NowPlaying(None));
        }
        self.set_playing(false);
    }

    /// Plays a list or a song. What plays goes on until the new one is there.
    fn load(&self, spirc: &Spirc, load: Load) -> Result<(), librespot_core::Error> {
        let options = LoadRequestOptions {
            start_playing: true,
            seek_to: load.position_ms,
            context_options: Some(LoadContextOptions::Options(Options {
                shuffle: load.shuffle,
                repeat: load.repeat != RepeatMode::Off,
                repeat_track: load.repeat == RepeatMode::One,
            })),
            playing_track: load.track.map(PlayingTrack::Uri),
            queued_track: load.queued,
            queue: load.queue,
            similar: load.similar,
        };
        if !load.order.is_empty() {
            *lock(&self.ordered) = Some(PlayedList {
                uri: load.context,
                title: String::new(),
                songs: load.order.clone(),
            });
            return spirc.load(LoadRequest::from_tracks(load.order, options));
        }
        let uri = match lock(&self.catalog).as_ref() {
            Some(catalog) => catalog.context_uri(&load.context),
            None => load.context,
        };
        spirc.load(LoadRequest::from_context_uri(uri, options))
    }

    /// Pauses at the end of the song, or not. Works without a session too.
    fn stop_after(&self, spirc: Option<&Spirc>, on: bool) {
        *lock(&self.stop_after) = on.then_some(false);
        if let Some(spirc) = spirc {
            let _ = spirc.stop_after_track(on);
        }
        self.tell_stop(on);
    }

    /// Publishes what was learned about the song.
    fn tell(&self, news: Option<NowPlaying>) {
        if let Some(now) = news {
            self.events
                .publish(CoreEvent::NowPlaying(Some(Arc::new(now))));
        }
    }

    fn set_playing(&self, playing: bool) {
        self.playing.send_if_modified(|was| {
            let changed = *was != playing;
            *was = playing;
            changed
        });
    }
}

#[async_trait::async_trait]
impl LocalPlayer for ConnectDevice {
    fn online(&self) -> bool {
        lock(&self.spirc).is_some()
    }

    fn now(&self) -> Option<NowPlaying> {
        lock(&self.playback).now()
    }

    fn is_starting(&self) -> bool {
        lock(&self.adopting).is_some()
    }

    fn send(&self, command: LocalCommand) -> ServiceResult<()> {
        let gone = || ServiceError::unavailable("Spotify is not connected");
        let guard = lock(&self.spirc);
        if let LocalCommand::StopAfterSong(on) = command {
            self.stop_after(guard.as_ref(), on);
            return Ok(());
        }
        if command.chooses_music() {
            lock(&self.starts).asked += 1;
        }
        if let Some(done) = self.send_coasting(guard.as_ref(), &command) {
            return done;
        }
        let spirc = guard.as_ref().ok_or_else(gone)?;
        let load = lock(&self.playback).load(command.clone());
        if let Some(load) = load {
            if let LocalCommand::PickUp(music) = &command {
                lock(&self.playback).chose_before(music);
            }
            self.chose_other();
            return self.load(spirc, load).map_err(|_| gone());
        }
        let sent = match command {
            LocalCommand::Resume => spirc.play(),
            LocalCommand::Pause => {
                if !spirc.view().active {
                    // It ignores this then, and the player may still have a song.
                    self.pause_player();
                }
                spirc.pause()
            }
            LocalCommand::Next => spirc.next(),
            LocalCommand::Previous => spirc.prev(),
            LocalCommand::Seek(ms) => spirc.set_position_ms(ms),
            LocalCommand::Volume(_) => {
                return Err(ServiceError::unavailable(
                    "Spotify always plays at full volume: use the volume knob of the car",
                ));
            }
            LocalCommand::TakeOver => spirc.transfer(None),
            LocalCommand::Shuffle(on) => {
                let later = lock(&self.playback).choose_shuffle(on);
                if later.is_some() {
                    self.tell(later);
                    return Ok(());
                }
                spirc.shuffle(on)
            }
            LocalCommand::Repeat(mode) => {
                let later = lock(&self.playback).choose_repeat(mode);
                if later.is_some() {
                    self.tell(later);
                    return Ok(());
                }
                spirc
                    .repeat(mode != RepeatMode::Off)
                    .and_then(|()| spirc.repeat_track(mode == RepeatMode::One))
            }
            LocalCommand::SkipTo { uri, uid } => spirc.skip_to(uri, uid),
            LocalCommand::Queue(uri) => spirc.add_to_queue(uri),
            LocalCommand::RemoveQueued(uid) => spirc.remove_queued(uid),
            LocalCommand::MoveQueued { uid, before } => spirc.move_queued(uid, before),
            LocalCommand::ClearQueue => spirc.clear_queue(),
            _ => return Err(ServiceError::invalid("That cannot be played")),
        };
        sent.map_err(|_| gone())
    }

    fn playing(&self) -> watch::Receiver<bool> {
        self.playing.subscribe()
    }

    fn no_premium(&self) -> Option<&'static str> {
        self.standing.borrow().no_premium()
    }

    async fn look_again(&self) -> ServiceResult<()> {
        let no = || Err(ServiceError::denied(plan::NO_PREMIUM));
        let last = *lock(&self.refused_at);
        let just_now = last.is_some_and(|at| at.elapsed() < LOOK_PAUSE);
        if just_now || !self.standing.borrow().stored {
            return no();
        }
        let mut news = self.standing.subscribe();
        if self.asks_again() {
            tracing::info!("music is wanted: Spotify is asked again about the account");
            self.look.notify_one();
        }
        let answer = news.wait_for(|standing| standing.premium != Premium::Asked);
        match tokio::time::timeout(LOOK_WAIT, answer).await {
            Ok(Ok(standing)) if standing.premium == Premium::Fine => Ok(()),
            Ok(_) => no(),
            Err(_) => Err(ServiceError::unavailable(spotify::CONNECTING)),
        }
    }

    fn restart(&self) {
        tracing::info!("the owner starts Spotify anew");
        self.say_goodbye();
        *lock(&self.spirc) = None;
        self.stop_after(None, false);
        if lock(&self.coast).take().is_some()
            && let Some(player) = lock(&self.player).as_ref()
        {
            player.stop();
        }
        self.anew.notify_one();
    }

    fn catalog(&self) -> Option<Arc<dyn Catalog>> {
        let catalog = lock(&self.catalog).clone()?;
        Some(catalog)
    }

    fn playing_list(&self, list: Option<PlayedList>) {
        let news = lock(&self.playback).playing_list(list);
        self.tell(news);
    }

    fn starts(&self) -> Starts {
        *lock(&self.starts)
    }

    fn state(&self) -> watch::Receiver<LocalState> {
        self.state.subscribe()
    }

    fn step(&self, by_ms: i64) -> Option<u32> {
        lock(&self.playback).step(by_ms)
    }

    fn set_speed(&self, percent: u16) {
        let news = lock(&self.playback).set_speed(percent);
        if let Some(player) = lock(&self.player).as_ref() {
            player.set_episode_speed(percent);
        }
        if let Some(spirc) = lock(&self.spirc).as_ref() {
            let _ = spirc.set_episode_speed(percent);
        }
        self.tell(news);
    }

    fn set_sound(&self, sound: SoundSettings) {
        let sound = in_steps(sound);
        let before = self.sound().similar_songs;
        let news = self.state.send_if_modified(|state| {
            let news = state.sound != Some(sound);
            state.sound = Some(sound);
            news
        });
        if !news {
            return;
        }
        if let Some(player) = lock(&self.player).as_ref() {
            player.set_sound(bitrate(sound), sound.same_loudness);
        }
        // It changes what comes next, so only when it was changed.
        if sound.similar_songs != before
            && let Some(spirc) = lock(&self.spirc).as_ref()
        {
            let _ = spirc.set_autoplay(sound.similar_songs);
        }
    }

    /// ASSUMED: this was never tried with the real service.
    async fn hand_to(&self, device: &str) -> ServiceResult<()> {
        let running = lock(&self.session).clone();
        let (session, runtime) =
            running.ok_or_else(|| ServiceError::unavailable("Spotify is not connected"))?;
        let mut state = self.state.subscribe();
        let has_it = |state: &LocalState, id: &str| {
            let device = state.devices.iter().find(|d| d.id == id);
            device.is_some_and(|d| d.active)
        };
        let from = state
            .borrow()
            .devices
            .iter()
            .find(|d| d.active)
            .map(|d| d.id.clone());
        let from = from.unwrap_or_else(|| session.device_id().to_string());
        let to = device.to_string();
        let asked = runtime.spawn(async move {
            let asked = session.spclient().transfer(&from, &to, None);
            asked.await.map(drop)
        });
        // The request goes on when nobody waits any more: it may still arrive.
        let late = || ServiceError::timeout("The other device did not take the music");
        let moves = async {
            match asked.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    tracing::info!(kind = ?e.kind, "Spotify did not move the music");
                    return Err(match e.kind {
                        ErrorKind::PermissionDenied
                        | ErrorKind::NotFound
                        | ErrorKind::Unimplemented => {
                            ServiceError::not_supported("Spotify does not allow that")
                        }
                        _ => ServiceError::unavailable("Spotify did not move the music"),
                    });
                }
                Err(_) => return Err(ServiceError::unavailable("Spotify is not connected")),
            }
            // It is there once Spotify says so.
            let there = state.wait_for(|state| has_it(state, device)).await;
            there.map(drop).map_err(|_| late())
        };
        let moved = tokio::time::timeout(HAND_OVER, moves).await;
        moved.unwrap_or_else(|_| Err(late()))
    }

    fn elsewhere(&self) -> Option<Elsewhere> {
        let view = lock(&self.spirc).as_ref()?.view();
        let there = view.elsewhere.filter(|_| !view.active)?;
        Some(Elsewhere {
            uri: there.uri,
            context_uri: there.context_uri,
            playing: there.playing,
        })
    }

    fn prepare(&self, uri: &str) {
        if let (Some(player), Ok(first)) = (lock(&self.player).as_ref(), SpotifyUri::from_uri(uri))
        {
            // What is loaded stays: it may be all there is a moment later.
            // It is no part of the queue, so `wanted` stays as it is.
            let wanted = lock(&self.wanted);
            let others = wanted.iter().filter(|other| *other != uri);
            let others = others.filter_map(|uri| SpotifyUri::from_uri(uri).ok());
            player.preload_ahead(std::iter::once(first).chain(others).collect());
        }
    }

    fn stock(&self) -> Stock {
        let Some(songs) = lock(&self.player).as_ref().map(|p| p.loaded()) else {
            return Stock::default();
        };
        let loaded = |song: &LoadedSong| Loaded {
            uri: song.uri.to_uri().unwrap_or_default(),
            title: song.name.clone(),
            whole: song.is_whole(),
        };
        let coast = lock(&self.coast);
        // After a step back a song that was played comes again.
        let again = songs.behind.iter().map(loaded).filter(|song| {
            let next = coast.iter().flat_map(|coast| &coast.next);
            next.into_iter().any(|next| next.uri == song.uri)
        });
        let awaited = songs.awaited.filter(|song| song.play);
        Stock {
            playing: songs.playing.as_ref().map(loaded),
            ahead: songs.ahead.iter().map(loaded).chain(again).collect(),
            dry: coast.as_ref().is_some_and(Coast::is_missed),
            silent: awaited.map(|song| song.since.elapsed()),
            failing: songs.failing_since.map(|at| at.elapsed()),
        }
    }

    fn liked(&self, uri: &str, liked: Option<bool>) {
        let news = lock(&self.playback).liked(uri, liked);
        self.tell(news);
    }

    fn attach_likes(&self, likes: Arc<Likes>) {
        lock(&self.playback).attach_likes(likes);
    }

    fn learned(&self, track: &TrackRecord) {
        let news = lock(&self.playback).learned(track);
        self.tell(news);
    }
}

/// Does this work with a session for as long as Spotify takes the account for Premium.
async fn while_premium(session: &Session, work: impl Future<Output = SessionEnd>) -> SessionEnd {
    let end = tokio::select! {
        biased;
        () = session.no_premium() => SessionEnd::NoPremium,
        end = work => end,
    };
    match end {
        // The session ends with the refusal, and the work may have seen only that.
        SessionEnd::Lost | SessionEnd::AuthFailed if session.has_no_premium() => {
            SessionEnd::NoPremium
        }
        end => end,
    }
}

/// The data of these small locks is consistent even after a panic.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// One of the qualities that Spotify has.
fn in_steps(sound: SoundSettings) -> SoundSettings {
    SoundSettings {
        quality_kbps: plan::bitrate_kbps(sound.quality_kbps),
        ..sound
    }
}

fn bitrate(sound: SoundSettings) -> Bitrate {
    match sound.quality_kbps {
        320 => Bitrate::Bitrate320,
        160 => Bitrate::Bitrate160,
        _ => Bitrate::Bitrate96,
    }
}

fn origin(from: TrackOrigin) -> MusicOrigin {
    match from {
        TrackOrigin::List => MusicOrigin::List,
        TrackOrigin::Queue => MusicOrigin::Queue,
        TrackOrigin::Similar => MusicOrigin::Similar,
    }
}

fn next_song(track: &NextTrack) -> NextSong {
    NextSong {
        uri: track.uri.clone(),
        uid: Some(track.uid.clone()).filter(|uid| !uid.is_empty()),
        origin: origin(track.from),
    }
}

fn repeat(view: &SpircView) -> RepeatMode {
    match (view.repeat_track, view.repeat_context) {
        (true, _) => RepeatMode::One,
        (false, true) => RepeatMode::All,
        (false, false) => RepeatMode::Off,
    }
}

/// An item as the car screen shows it.
fn describe(item: &AudioItem) -> NowPlaying {
    let artist_uri = match &item.unique_fields {
        UniqueFields::Track { artists, .. } => artists.first().and_then(|a| a.id.to_uri().ok()),
        _ => None,
    };
    let covers = item.covers.iter().map(|c| {
        let width = match (c.width, c.size) {
            (known @ 1.., _) => known.unsigned_abs(),
            (_, ImageSize::SMALL) => 64,
            (_, ImageSize::DEFAULT) => 300,
            (_, ImageSize::LARGE) => 640,
            (_, ImageSize::XLARGE) => 1000,
        };
        (width, c.url.clone())
    });
    let cover = best_picture(covers.collect(), PLAYING_COVER);
    let (artist, album) = match &item.unique_fields {
        UniqueFields::Track { artists, album, .. } => {
            let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
            (
                (!names.is_empty()).then(|| names.join(", ")),
                Some(album.clone()),
            )
        }
        UniqueFields::Local { artists, album, .. } => (artists.clone(), album.clone()),
        UniqueFields::Episode { show_name, .. } => (Some(show_name.clone()), None),
    };
    NowPlaying {
        source: MediaSource::Spotify,
        title: item.name.clone(),
        artist,
        album,
        uri: Some(item.uri.clone()),
        artist_uri,
        image_url: cover.and_then(|c| picture_address(&c)).map(String::from),
        duration_ms: Some(u64::from(item.duration_ms)),
        updated_unix_ms: carlink_core::time::unix_ms(),
        ..NowPlaying::default()
    }
}

#[cfg(test)]
mod tests;
