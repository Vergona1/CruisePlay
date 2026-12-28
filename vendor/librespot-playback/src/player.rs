use std::{
    collections::HashMap,
    fmt, fs,
    fs::File,
    future::Future,
    io::{self, Read, Seek, SeekFrom},
    mem,
    pin::Pin,
    process::exit,
    sync::Mutex,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "passthrough-decoder")]
use crate::decoder::PassthroughDecoder;
use crate::{
    ahead::{Ahead, Load, Missing, Pieces, Taken},
    audio::{AudioDecrypt, AudioFetchParams, AudioFile, AudioFileError, StreamLoaderController},
    audio_backend::Sink,
    config::{Bitrate, NormalisationMethod, NormalisationType, PlayerConfig},
    convert::Converter,
    core::{
        Error, Session, SpotifyId, SpotifyUri, audio_key::AudioKeyError, error::ErrorKind,
        util::SeqGenerator,
    },
    decoder::{AudioDecoder, AudioPacket, AudioPacketPosition, SymphoniaDecoder},
    local_file::{LocalFileLookup, create_local_file_lookup},
    metadata::audio::{AudioFileFormat, AudioFiles, AudioItem},
    mixer::VolumeGetter,
    stretch::Stretch,
};
use futures_util::{StreamExt, stream::futures_unordered::FuturesUnordered};
use librespot_metadata::{MetadataError, audio::UniqueFields, track::Tracks};

use symphonia::core::io::MediaSource;
use symphonia::core::probe::Hint;
use tokio::sync::{mpsc, oneshot};

pub use crate::ahead::AheadLimits;

use crate::SAMPLES_PER_SECOND;

const PRELOAD_NEXT_TRACK_BEFORE_END_DURATION_MS: u32 = 30000;
pub const DB_VOLTAGE_RATIO: f64 = 20.0;
pub const PCM_AT_0DBFS: f64 = 1.0;

// Spotify inserts a custom Ogg packet at the start with custom metadata values, that you would
// otherwise expect in Vorbis comments. This packet isn't well-formed and players may balk at it.
const SPOTIFY_OGG_HEADER_END: u64 = 0xa7;

const LOAD_HANDLES_POISON_MSG: &str = "load handles mutex should not be poisoned";

pub type PlayerResult = Result<(), Error>;

pub struct Player {
    commands: Option<mpsc::UnboundedSender<PlayerCommand>>,
    thread_handle: Option<thread::JoinHandle<()>>,
    songs: Arc<Mutex<LoadedSongs>>,
}

/// A track the player holds ready.
#[derive(Clone)]
pub struct LoadedSong {
    pub uri: SpotifyUri,
    pub name: String,
    pub duration_ms: u32,
    loader: StreamLoaderController,
}

impl LoadedSong {
    /// Bytes.
    pub fn size(&self) -> usize {
        self.loader.len()
    }

    /// Nothing is missing from where it is read to its end, so it plays without a network.
    pub fn is_whole(&self) -> bool {
        self.loader.range_to_end_available()
    }
}

/// What plays without asking the network for another track.
#[derive(Clone, Default)]
pub struct LoadedSongs {
    /// The track that plays or is paused.
    pub playing: Option<LoadedSong>,
    /// Tracks that were loaded ahead, in the order they were asked for.
    pub ahead: Vec<LoadedSong>,
    /// Tracks that were played and are kept; the last one is the last one here.
    pub behind: Vec<LoadedSong>,
    /// The track that was asked for and is not there yet.
    pub awaited: Option<Awaited>,
    /// Since when nothing is loaded ahead although it is tried.
    pub failing_since: Option<Instant>,
}

/// A track that is asked for until it comes.
#[derive(Clone)]
pub struct Awaited {
    pub uri: SpotifyUri,
    pub position_ms: u32,
    /// It plays as soon as it is there.
    pub play: bool,
    /// Since when nothing sounds because of it.
    pub since: Instant,
}

/// One try to load the track that shall play may take this long.
const TRY_LIMIT: Duration = Duration::from_secs(20);
/// Then it waits before the next one, longer each time.
const TRY_PAUSES: [u64; 4] = [1, 2, 5, 10];

/// Positions this near are the same.
const SAME_PLACE_MS: u32 = 50;
/// A track that breaks off this often at the same place has a broken file.
const TORN_TIMES: u32 = 3;

/// So often it looks at what it waits for while it does not play.
const LOOK: Duration = Duration::from_millis(500);

/// How the track that shall play is asked for again and again.
struct Tries {
    count: usize,
    /// Since when nothing sounds because of it.
    since: Instant,
    /// When this try began, or the next one begins.
    at: Instant,
    /// Nobody has it.
    given_up: bool,
}

impl Tries {
    fn new(since: Instant) -> Self {
        Self {
            count: 0,
            since,
            at: Instant::now(),
            given_up: false,
        }
    }
}

/// Whether it helps to ask again.
fn missing(e: &Error) -> Missing {
    if e.error.downcast_ref::<MetadataError>().is_some() {
        return Missing::NotThere;
    }
    if let Some(AudioFileError::StatusCode(code)) = e.error.downcast_ref() {
        let later = code.is_server_error() || matches!(code.as_u16(), 403 | 408 | 429);
        return if later {
            Missing::NoAnswer
        } else {
            Missing::NotThere
        };
    }
    match e.kind {
        ErrorKind::NotFound
        | ErrorKind::InvalidArgument
        | ErrorKind::PermissionDenied
        | ErrorKind::AlreadyExists
        | ErrorKind::OutOfRange
        | ErrorKind::Unimplemented
        | ErrorKind::FailedPrecondition => Missing::NotThere,
        _ => Missing::NoAnswer,
    }
}

/// The speeds that still can be understood, per cent.
const MIN_SPEED: u16 = 50;
const MAX_SPEED: u16 = 300;

/// Only speech is played faster or slower.
fn speed_of(track_id: &SpotifyUri, episode_speed: u16) -> u16 {
    match track_id {
        SpotifyUri::Episode { .. } => episode_speed,
        _ => 100,
    }
}

/// How long it takes to hear this much of a track.
fn heard_in(of_track: Duration, speed: u16) -> Duration {
    of_track * 100 / u32::from(speed)
}

type Loader = Load<PlayerLoadedTrackData>;

impl Pieces for PlayerLoadedTrackData {
    fn size(&self) -> usize {
        self.stream_loader_controller.len()
    }

    fn duration(&self) -> Duration {
        Duration::from_millis(u64::from(self.duration_ms))
    }

    fn here(&self) -> usize {
        self.stream_loader_controller.available_from(0)
    }

    fn ask(&self, start: usize, length: usize) {
        self.stream_loader_controller.ask(start, length);
    }

    fn only_what_is_asked(&self) {
        self.stream_loader_controller.set_random_access_mode();
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum SinkStatus {
    Running,
    Closed,
    TemporarilyClosed,
}

pub type SinkEventCallback = Box<dyn Fn(SinkStatus) + Send>;

struct PlayerInternal {
    session: Session,
    config: PlayerConfig,
    commands: mpsc::UnboundedReceiver<PlayerCommand>,
    load_handles: Arc<Mutex<HashMap<thread::ThreadId, thread::JoinHandle<()>>>>,

    state: PlayerState,
    ahead: Ahead<PlayerLoadedTrackData>,
    /// The track that comes next, as the one who sent the preload command said.
    next: Option<SpotifyUri>,
    /// Where the network broke off the track, and how often there.
    torn: (u32, u32),
    look: Option<Pin<Box<tokio::time::Sleep>>>,
    songs: Arc<Mutex<LoadedSongs>>,
    sink: Box<dyn Sink>,
    sink_status: SinkStatus,
    sink_event_callback: Option<SinkEventCallback>,
    volume_getter: Box<dyn VolumeGetter + Send>,
    event_senders: Vec<mpsc::UnboundedSender<PlayerEvent>>,
    converter: Converter,

    normalisation_integrators: [f64; 2],
    normalisation_peaks: [f64; 2],
    normalisation_channel: usize,
    normalisation_knee_factor: f64,

    auto_normalise_as_album: bool,
    /// The gain of the normalisation as it is now. It moves to the one of the track, so that
    /// nothing clicks when the normalisation is turned on or off.
    gain: f64,

    /// How fast episodes play, per cent.
    episode_speed: u16,
    stretch: Stretch,

    player_id: usize,
    play_request_id_generator: SeqGenerator<u64>,
    last_progress_update: Instant,

    local_file_lookup: Arc<LocalFileLookup>,
}

static PLAYER_COUNTER: AtomicUsize = AtomicUsize::new(0);

enum PlayerCommand {
    Load {
        track_id: SpotifyUri,
        play: bool,
        position_ms: u32,
    },
    Preload {
        track_id: SpotifyUri,
    },
    PreloadAhead(Vec<SpotifyUri>),
    SetAhead(AheadLimits),
    Play,
    Pause,
    Stop,
    Seek(u32),
    SetSession(Session),
    AddEventSender(mpsc::UnboundedSender<PlayerEvent>),
    SetSinkEventCallback(Option<SinkEventCallback>),
    EmitVolumeChangedEvent(u16),
    SetAutoNormaliseAsAlbum(bool),
    SetSound {
        bitrate: Bitrate,
        normalisation: bool,
    },
    SetEpisodeSpeed(u16),
    EmitSessionDisconnectedEvent {
        connection_id: String,
        user_name: String,
    },
    EmitSessionConnectedEvent {
        connection_id: String,
        user_name: String,
    },
    EmitSessionClientChangedEvent {
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    },
    EmitFilterExplicitContentChangedEvent(bool),
    EmitShuffleChangedEvent(bool),
    EmitRepeatChangedEvent {
        context: bool,
        track: bool,
    },
    EmitAutoPlayChangedEvent(bool),
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    // Play request id changed
    PlayRequestIdChanged {
        play_request_id: u64,
    },
    // Fired when the player is stopped (e.g. by issuing a "stop" command to the player).
    Stopped {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player is delayed by loading a track.
    Loading {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player is preloading a track.
    Preloading {
        track_id: SpotifyUri,
    },
    // The player is playing a track.
    // This event is issued at the start of playback of whenever the position must be communicated
    // because it is out of sync. This includes:
    // start of a track
    // un-pausing
    // after a seek
    // after a buffer-underrun
    Playing {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player entered a paused state.
    Paused {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    // The player thinks it's a good idea to issue a preload command for the next track now.
    // This event is intended for use within spirc.
    TimeToPreloadNextTrack {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player reached the end of a track.
    // This event is intended for use within spirc. Spirc will respond by issuing another command.
    EndOfTrack {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The player was unable to load the requested track.
    Unavailable {
        play_request_id: u64,
        track_id: SpotifyUri,
    },
    // The mixer volume was set to a new level.
    VolumeChanged {
        volume: u16,
    },
    PositionCorrection {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    /// Requires `PlayerConfig::position_update_interval` to be set to Some.
    /// Once set this event will be sent periodically while playing the track to inform about the
    /// current playback position
    PositionChanged {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    Seeked {
        play_request_id: u64,
        track_id: SpotifyUri,
        position_ms: u32,
    },
    TrackChanged {
        audio_item: Box<AudioItem>,
    },
    SessionConnected {
        connection_id: String,
        user_name: String,
    },
    SessionDisconnected {
        connection_id: String,
        user_name: String,
    },
    SessionClientChanged {
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    },
    ShuffleChanged {
        shuffle: bool,
    },
    RepeatChanged {
        context: bool,
        track: bool,
    },
    AutoPlayChanged {
        auto_play: bool,
    },
    FilterExplicitContentChanged {
        filter: bool,
    },
}

impl PlayerEvent {
    pub fn get_play_request_id(&self) -> Option<u64> {
        use PlayerEvent::*;
        match self {
            Loading {
                play_request_id, ..
            }
            | Unavailable {
                play_request_id, ..
            }
            | Playing {
                play_request_id, ..
            }
            | TimeToPreloadNextTrack {
                play_request_id, ..
            }
            | EndOfTrack {
                play_request_id, ..
            }
            | Paused {
                play_request_id, ..
            }
            | Stopped {
                play_request_id, ..
            }
            | PositionCorrection {
                play_request_id, ..
            }
            | Seeked {
                play_request_id, ..
            } => Some(*play_request_id),
            _ => None,
        }
    }
}

pub type PlayerEventChannel = mpsc::UnboundedReceiver<PlayerEvent>;

#[inline]
pub fn db_to_ratio(db: f64) -> f64 {
    f64::powf(10.0, db / DB_VOLTAGE_RATIO)
}

#[inline]
pub fn ratio_to_db(ratio: f64) -> f64 {
    ratio.log10() * DB_VOLTAGE_RATIO
}

pub fn duration_to_coefficient(duration: Duration) -> f64 {
    f64::exp(-1.0 / (duration.as_secs_f64() * SAMPLES_PER_SECOND as f64))
}

pub fn coefficient_to_duration(coefficient: f64) -> Duration {
    Duration::from_secs_f64(-1.0 / f64::ln(coefficient) / SAMPLES_PER_SECOND as f64)
}

#[derive(Clone, Copy, Debug)]
pub struct NormalisationData {
    // Spotify provides these as `f32`, but audio metadata can contain up to `f64`.
    // Also, this negates the need for casting during sample processing.
    pub track_gain_db: f64,
    pub track_peak: f64,
    pub album_gain_db: f64,
    pub album_peak: f64,
}

impl Default for NormalisationData {
    fn default() -> Self {
        Self {
            track_gain_db: 0.0,
            track_peak: 1.0,
            album_gain_db: 0.0,
            album_peak: 1.0,
        }
    }
}

impl NormalisationData {
    fn parse_from_ogg<T: Read + Seek>(mut file: T) -> io::Result<NormalisationData> {
        const SPOTIFY_NORMALIZATION_HEADER_START_OFFSET: u64 = 144;
        const NORMALISATION_DATA_SIZE: usize = 16;

        let newpos = file.seek(SeekFrom::Start(SPOTIFY_NORMALIZATION_HEADER_START_OFFSET))?;
        if newpos != SPOTIFY_NORMALIZATION_HEADER_START_OFFSET {
            error!(
                "NormalisationData::parse_from_file seeking to {SPOTIFY_NORMALIZATION_HEADER_START_OFFSET} but position is now {newpos}"
            );

            error!("Falling back to default (non-track and non-album) normalisation data.");

            return Ok(NormalisationData::default());
        }

        let mut buf = [0u8; NORMALISATION_DATA_SIZE];

        file.read_exact(&mut buf)?;

        let track_gain_db = f32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as f64;
        let track_peak = f32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as f64;
        let album_gain_db = f32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as f64;
        let album_peak = f32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as f64;

        Ok(Self {
            track_gain_db,
            track_peak,
            album_gain_db,
            album_peak,
        })
    }

    fn get_factor(config: &PlayerConfig, data: NormalisationData) -> f64 {
        if !config.normalisation {
            return 1.0;
        }

        let (gain_db, gain_peak) = if config.normalisation_type == NormalisationType::Album {
            (data.album_gain_db, data.album_peak)
        } else {
            (data.track_gain_db, data.track_peak)
        };

        // As per the ReplayGain 1.0 & 2.0 (proposed) spec:
        // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_1.0_specification#Clipping_prevention
        // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_2.0_specification#Clipping_prevention
        let normalisation_factor = if config.normalisation_method == NormalisationMethod::Basic {
            // For Basic Normalisation, factor = min(ratio of (ReplayGain + PreGain), 1.0 / peak level).
            // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_1.0_specification#Peak_amplitude
            // https://wiki.hydrogenaud.io/index.php?title=ReplayGain_2.0_specification#Peak_amplitude
            // We then limit that to 1.0 as not to exceed dBFS (0.0 dB).
            let factor = f64::min(
                db_to_ratio(gain_db + config.normalisation_pregain_db),
                PCM_AT_0DBFS / gain_peak,
            );

            if factor > PCM_AT_0DBFS {
                info!(
                    "Lowering gain by {:.2} dB for the duration of this track to avoid potentially exceeding dBFS.",
                    ratio_to_db(factor)
                );

                PCM_AT_0DBFS
            } else {
                factor
            }
        } else {
            // For Dynamic Normalisation it's up to the player to decide,
            // factor = ratio of (ReplayGain + PreGain).
            // We then let the dynamic limiter handle gain reduction.
            let factor = db_to_ratio(gain_db + config.normalisation_pregain_db);
            let threshold_ratio = db_to_ratio(config.normalisation_threshold_dbfs);

            if factor > PCM_AT_0DBFS {
                let factor_db = gain_db + config.normalisation_pregain_db;
                let limiting_db = factor_db + config.normalisation_threshold_dbfs.abs();

                warn!(
                    "This track may exceed dBFS by {factor_db:.2} dB and be subject to {limiting_db:.2} dB of dynamic limiting at its peak."
                );
            } else if factor > threshold_ratio {
                let limiting_db = gain_db
                    + config.normalisation_pregain_db
                    + config.normalisation_threshold_dbfs.abs();

                info!(
                    "This track may be subject to {limiting_db:.2} dB of dynamic limiting at its peak."
                );
            }

            factor
        };

        debug!("Normalisation Data: {data:?}");
        debug!(
            "Calculated Normalisation Factor for {:?}: {:.2}%",
            config.normalisation_type,
            normalisation_factor * 100.0
        );

        normalisation_factor
    }
}

impl Player {
    pub fn new<F>(
        config: PlayerConfig,
        session: Session,
        volume_getter: Box<dyn VolumeGetter + Send>,
        sink_builder: F,
    ) -> Arc<Self>
    where
        F: FnOnce() -> Box<dyn Sink> + Send + 'static,
    {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        if config.normalisation {
            debug!("Normalisation Type: {:?}", config.normalisation_type);
            debug!(
                "Normalisation Pregain: {:.1} dB",
                config.normalisation_pregain_db
            );
            debug!(
                "Normalisation Threshold: {:.1} dBFS",
                config.normalisation_threshold_dbfs
            );
            debug!("Normalisation Method: {:?}", config.normalisation_method);

            if config.normalisation_method == NormalisationMethod::Dynamic {
                // as_millis() has rounding errors (truncates)
                debug!(
                    "Normalisation Attack: {:.0} ms",
                    coefficient_to_duration(config.normalisation_attack_cf).as_secs_f64() * 1000.
                );
                debug!(
                    "Normalisation Release: {:.0} ms",
                    coefficient_to_duration(config.normalisation_release_cf).as_secs_f64() * 1000.
                );
                debug!("Normalisation Knee: {} dB", config.normalisation_knee_db);
            }
        }

        let songs = Arc::new(Mutex::new(LoadedSongs::default()));
        let shown = songs.clone();

        let handle = thread::spawn(move || {
            let player_id = PLAYER_COUNTER.fetch_add(1, Ordering::AcqRel);
            debug!("new Player [{player_id}]");

            let converter = Converter::new(config.ditherer);
            let normalisation_knee_factor = 1.0 / (8.0 * config.normalisation_knee_db);

            // TODO: it would be neat if we could watch for added or modified files in the
            // specified directories, and dynamically update the lookup. Currently, a new player
            // must be created for any new local files to be playable.
            let local_file_lookup =
                create_local_file_lookup(config.local_file_directories.as_slice());

            let internal = PlayerInternal {
                session,
                config,
                commands: cmd_rx,
                load_handles: Arc::new(Mutex::new(HashMap::new())),

                state: PlayerState::Stopped,
                ahead: Ahead::new(Instant::now()),
                next: None,
                torn: (0, 0),
                look: None,
                songs: shown,
                sink: sink_builder(),
                sink_status: SinkStatus::Closed,
                sink_event_callback: None,
                volume_getter,
                event_senders: vec![],
                converter,

                normalisation_peaks: [0.0; 2],
                normalisation_integrators: [0.0; 2],
                normalisation_channel: 0,
                normalisation_knee_factor,

                auto_normalise_as_album: false,
                gain: 1.0,

                episode_speed: 100,
                stretch: Stretch::default(),

                player_id,
                play_request_id_generator: SeqGenerator::new(0),
                last_progress_update: Instant::now(),

                local_file_lookup: Arc::new(local_file_lookup),
            };

            // While PlayerInternal is written as a future, it still contains blocking code.
            // It must be run by using block_on() in a dedicated thread.
            let runtime = tokio::runtime::Runtime::new().expect("Failed to create Tokio runtime");
            runtime.block_on(internal);

            debug!("PlayerInternal thread finished.");
        });

        Arc::new(Self {
            commands: Some(cmd_tx),
            thread_handle: Some(handle),
            songs,
        })
    }

    pub fn is_invalid(&self) -> bool {
        if let Some(handle) = self.thread_handle.as_ref() {
            return handle.is_finished();
        }
        true
    }

    fn command(&self, cmd: PlayerCommand) {
        if let Some(commands) = self.commands.as_ref() {
            if let Err(e) = commands.send(cmd) {
                error!("Player Commands Error: {e}");
            }
        }
    }

    pub fn load(&self, track_id: SpotifyUri, start_playing: bool, position_ms: u32) {
        self.command(PlayerCommand::Load {
            track_id,
            play: start_playing,
            position_ms,
        });
    }

    pub fn preload(&self, track_id: SpotifyUri) {
        self.command(PlayerCommand::Preload { track_id });
    }

    /// Loads these tracks one after the other, each once the one before is there to its
    /// end, as far as the limits allow it. It asks again by itself for what the network broke
    /// off. Tracks that are not named any more are dropped, but for a few whole ones, and an
    /// empty list drops them all.
    pub fn preload_ahead(&self, tracks: Vec<SpotifyUri>) {
        self.command(PlayerCommand::PreloadAhead(tracks));
    }

    /// How much is loaded ahead.
    pub fn set_ahead(&self, limits: AheadLimits) {
        self.command(PlayerCommand::SetAhead(limits));
    }

    /// What is loaded now.
    pub fn loaded(&self) -> LoadedSongs {
        self.songs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn play(&self) {
        self.command(PlayerCommand::Play)
    }

    pub fn pause(&self) {
        self.command(PlayerCommand::Pause)
    }

    pub fn stop(&self) {
        self.command(PlayerCommand::Stop)
    }

    pub fn seek(&self, position_ms: u32) {
        self.command(PlayerCommand::Seek(position_ms));
    }

    pub fn set_session(&self, session: Session) {
        self.command(PlayerCommand::SetSession(session));
    }

    pub fn get_player_event_channel(&self) -> PlayerEventChannel {
        let (event_sender, event_receiver) = mpsc::unbounded_channel();
        self.command(PlayerCommand::AddEventSender(event_sender));
        event_receiver
    }

    pub async fn await_end_of_track(&self) {
        let mut channel = self.get_player_event_channel();
        while let Some(event) = channel.recv().await {
            if matches!(
                event,
                PlayerEvent::EndOfTrack { .. } | PlayerEvent::Stopped { .. }
            ) {
                return;
            }
        }
    }

    pub fn set_sink_event_callback(&self, callback: Option<SinkEventCallback>) {
        self.command(PlayerCommand::SetSinkEventCallback(callback));
    }

    pub fn emit_volume_changed_event(&self, volume: u16) {
        self.command(PlayerCommand::EmitVolumeChangedEvent(volume));
    }

    pub fn set_auto_normalise_as_album(&self, setting: bool) {
        self.command(PlayerCommand::SetAutoNormaliseAsAlbum(setting));
    }

    /// Changes the sound while it plays. The normalisation counts at once, the bitrate for
    /// tracks that are loaded from now on.
    pub fn set_sound(&self, bitrate: Bitrate, normalisation: bool) {
        self.command(PlayerCommand::SetSound {
            bitrate,
            normalisation,
        });
    }

    /// How fast episodes play, per cent, with the pitch they have. Tracks are not changed.
    /// All positions stay those in the episode.
    pub fn set_episode_speed(&self, percent: u16) {
        self.command(PlayerCommand::SetEpisodeSpeed(percent));
    }

    pub fn emit_filter_explicit_content_changed_event(&self, filter: bool) {
        self.command(PlayerCommand::EmitFilterExplicitContentChangedEvent(filter));
    }

    pub fn emit_session_connected_event(&self, connection_id: String, user_name: String) {
        self.command(PlayerCommand::EmitSessionConnectedEvent {
            connection_id,
            user_name,
        });
    }

    pub fn emit_session_disconnected_event(&self, connection_id: String, user_name: String) {
        self.command(PlayerCommand::EmitSessionDisconnectedEvent {
            connection_id,
            user_name,
        });
    }

    pub fn emit_session_client_changed_event(
        &self,
        client_id: String,
        client_name: String,
        client_brand_name: String,
        client_model_name: String,
    ) {
        self.command(PlayerCommand::EmitSessionClientChangedEvent {
            client_id,
            client_name,
            client_brand_name,
            client_model_name,
        });
    }

    pub fn emit_shuffle_changed_event(&self, shuffle: bool) {
        self.command(PlayerCommand::EmitShuffleChangedEvent(shuffle));
    }

    pub fn emit_repeat_changed_event(&self, context: bool, track: bool) {
        self.command(PlayerCommand::EmitRepeatChangedEvent { context, track });
    }

    pub fn emit_auto_play_changed_event(&self, auto_play: bool) {
        self.command(PlayerCommand::EmitAutoPlayChangedEvent(auto_play));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        debug!("Shutting down player thread ...");
        self.commands = None;
        if let Some(handle) = self.thread_handle.take() {
            if let Err(e) = handle.join() {
                error!("Player thread Error: {e:?}");
            }
        }
    }
}

struct PlayerLoadedTrackData {
    decoder: Decoder,
    normalisation_data: NormalisationData,
    stream_loader_controller: StreamLoaderController,
    audio_item: AudioItem,
    bytes_per_second: usize,
    duration_ms: u32,
    stream_position_ms: u32,
    is_explicit: bool,
}

type Decoder = Box<dyn AudioDecoder + Send>;

enum PlayerState {
    Stopped,
    Loading {
        track_id: SpotifyUri,
        play_request_id: u64,
        start_playback: bool,
        position_ms: u32,
        /// `None` between two tries.
        loader: Option<Loader>,
        tries: Tries,
    },
    Paused {
        track_id: SpotifyUri,
        play_request_id: u64,
        decoder: Decoder,
        audio_item: AudioItem,
        normalisation_data: NormalisationData,
        normalisation_factor: f64,
        stream_loader_controller: StreamLoaderController,
        bytes_per_second: usize,
        duration_ms: u32,
        stream_position_ms: u32,
        suggested_to_preload_next_track: bool,
        is_explicit: bool,
    },
    Playing {
        track_id: SpotifyUri,
        play_request_id: u64,
        decoder: Decoder,
        normalisation_data: NormalisationData,
        audio_item: AudioItem,
        normalisation_factor: f64,
        stream_loader_controller: StreamLoaderController,
        bytes_per_second: usize,
        duration_ms: u32,
        stream_position_ms: u32,
        reported_nominal_start_time: Option<Instant>,
        suggested_to_preload_next_track: bool,
        is_explicit: bool,
    },
    EndOfTrack {
        track_id: SpotifyUri,
        play_request_id: u64,
        loaded_track: PlayerLoadedTrackData,
    },
    Invalid,
}

impl PlayerState {
    fn is_playing(&self) -> bool {
        use self::PlayerState::*;
        match *self {
            Stopped | EndOfTrack { .. } | Paused { .. } | Loading { .. } => false,
            Playing { .. } => true,
            Invalid => {
                error!("PlayerState::is_playing in invalid state");
                exit(1);
            }
        }
    }

    #[allow(dead_code)]
    fn is_stopped(&self) -> bool {
        use self::PlayerState::*;
        matches!(self, Stopped)
    }

    #[allow(dead_code)]
    fn is_loading(&self) -> bool {
        use self::PlayerState::*;
        matches!(self, Loading { .. })
    }

    fn decoder(&mut self) -> Option<&mut Decoder> {
        use self::PlayerState::*;
        match *self {
            Stopped | EndOfTrack { .. } | Loading { .. } => None,
            Paused {
                ref mut decoder, ..
            }
            | Playing {
                ref mut decoder, ..
            } => Some(decoder),
            Invalid => {
                error!("PlayerState::decoder in invalid state");
                exit(1);
            }
        }
    }

    fn playing_to_end_of_track(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Playing {
                track_id,
                play_request_id,
                decoder,
                duration_ms,
                bytes_per_second,
                normalisation_data,
                stream_loader_controller,
                stream_position_ms,
                is_explicit,
                audio_item,
                ..
            } => {
                *self = EndOfTrack {
                    track_id,
                    play_request_id,
                    loaded_track: PlayerLoadedTrackData {
                        decoder,
                        normalisation_data,
                        stream_loader_controller,
                        audio_item,
                        bytes_per_second,
                        duration_ms,
                        stream_position_ms,
                        is_explicit,
                    },
                };
            }
            _ => {
                error!("Called playing_to_end_of_track in non-playing state: {new_state:?}");
                exit(1);
            }
        }
    }

    fn paused_to_playing(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Paused {
                track_id,
                play_request_id,
                decoder,
                audio_item,
                normalisation_data,
                normalisation_factor,
                stream_loader_controller,
                duration_ms,
                bytes_per_second,
                stream_position_ms,
                suggested_to_preload_next_track,
                is_explicit,
            } => {
                *self = Playing {
                    track_id,
                    play_request_id,
                    decoder,
                    audio_item,
                    normalisation_data,
                    normalisation_factor,
                    stream_loader_controller,
                    duration_ms,
                    bytes_per_second,
                    stream_position_ms,
                    reported_nominal_start_time: Instant::now()
                        .checked_sub(Duration::from_millis(stream_position_ms as u64)),
                    suggested_to_preload_next_track,
                    is_explicit,
                };
            }
            _ => {
                error!("PlayerState::paused_to_playing in invalid state: {new_state:?}");
                exit(1);
            }
        }
    }

    fn playing_to_paused(&mut self) {
        use self::PlayerState::*;
        let new_state = mem::replace(self, Invalid);
        match new_state {
            Playing {
                track_id,
                play_request_id,
                decoder,
                audio_item,
                normalisation_data,
                normalisation_factor,
                stream_loader_controller,
                duration_ms,
                bytes_per_second,
                stream_position_ms,
                suggested_to_preload_next_track,
                is_explicit,
                ..
            } => {
                *self = Paused {
                    track_id,
                    play_request_id,
                    decoder,
                    audio_item,
                    normalisation_data,
                    normalisation_factor,
                    stream_loader_controller,
                    duration_ms,
                    bytes_per_second,
                    stream_position_ms,
                    suggested_to_preload_next_track,
                    is_explicit,
                };
            }
            _ => {
                error!("PlayerState::playing_to_paused in invalid state: {new_state:?}");
                exit(1);
            }
        }
    }
}

struct PlayerTrackLoader {
    session: Session,
    config: PlayerConfig,
    local_file_lookup: Arc<LocalFileLookup>,
}

/// The item under the name it was asked by. Another release may have been taken for it,
/// with its files; the queue, the library and the events only know the one asked for.
fn as_asked(played: AudioItem, asked: SpotifyUri) -> AudioItem {
    if played.track_id == asked {
        return played;
    }
    info!("The release asked for has no files; another release of the song plays");
    AudioItem {
        uri: asked.to_uri().unwrap_or(played.uri),
        track_id: asked,
        ..played
    }
}

impl PlayerTrackLoader {
    async fn find_available_alternative(
        &self,
        audio_item: AudioItem,
    ) -> Result<AudioItem, Missing> {
        if let Err(e) = audio_item.availability {
            error!("Track is unavailable: {e}");
            Err(Missing::NotThere)
        } else if !audio_item.files.is_empty() {
            Ok(audio_item)
        } else if let Some(alternatives) = audio_item.alternatives {
            let Tracks(alternatives_vec) = alternatives; // required to make `into_iter` able to move

            let mut alternatives: FuturesUnordered<_> = alternatives_vec
                .into_iter()
                .map(|alt_id| AudioItem::get_file(&self.session, alt_id))
                .collect();

            let mut why = Missing::NotThere;
            while let Some(alternative) = alternatives.next().await {
                match alternative {
                    Ok(item) if item.availability.is_ok() => return Ok(item),
                    Err(e) if missing(&e) == Missing::NoAnswer => why = Missing::NoAnswer,
                    _ => (),
                }
            }
            Err(why)
        } else {
            error!("Track should be available, but no alternatives found.");
            Err(Missing::NotThere)
        }
    }

    fn stream_data_rate(&self, format: AudioFileFormat) -> Option<usize> {
        let kbps = match format {
            AudioFileFormat::OGG_VORBIS_96 => 12.,
            AudioFileFormat::OGG_VORBIS_160 => 20.,
            AudioFileFormat::OGG_VORBIS_320 => 40.,
            AudioFileFormat::MP3_256 => 32.,
            AudioFileFormat::MP3_320 => 40.,
            AudioFileFormat::MP3_160 => 20.,
            AudioFileFormat::MP3_96 => 12.,
            AudioFileFormat::MP3_160_ENC => 20.,
            AudioFileFormat::AAC_24 => 3.,
            AudioFileFormat::AAC_48 => 6.,
            AudioFileFormat::AAC_160 => 20.,
            AudioFileFormat::AAC_320 => 40.,
            AudioFileFormat::MP4_128 => 16.,
            AudioFileFormat::OTHER5 => 40.,
            AudioFileFormat::FLAC_FLAC => 112., // assume 900 kbit/s on average
            AudioFileFormat::XHE_AAC_12 => 1.5,
            AudioFileFormat::XHE_AAC_16 => 2.,
            AudioFileFormat::XHE_AAC_24 => 3.,
            AudioFileFormat::FLAC_FLAC_24BIT => 3.,
        };
        let data_rate: f32 = kbps * 1024.;
        Some(data_rate.ceil() as usize)
    }

    async fn load_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, Missing> {
        match track_uri {
            SpotifyUri::Track { .. } | SpotifyUri::Episode { .. } => {
                self.load_remote_track(track_uri, position_ms).await
            }
            SpotifyUri::Local { .. } => self.load_local_track(track_uri, position_ms).await,
            _ => {
                error!("Cannot handle load of track with URI: <{track_uri}>",);
                Err(Missing::NotThere)
            }
        }
    }

    async fn load_remote_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, Missing> {
        let track_id: SpotifyId = match (&track_uri).try_into() {
            Ok(id) => id,
            Err(_) => {
                warn!("<{track_uri}> could not be converted to a base62 ID");
                return Err(Missing::NotThere);
            }
        };

        let audio_item = match AudioItem::get_file(&self.session, track_uri.clone()).await {
            Ok(audio) => match self.find_available_alternative(audio).await {
                Ok(audio) => as_asked(audio, track_uri),
                Err(why) => {
                    warn!(
                        "spotify:track:<{}> is not available",
                        track_id.to_base62().unwrap_or_default()
                    );
                    return Err(why);
                }
            },
            Err(e) => {
                error!("Unable to load audio item: {e:?}");
                return Err(missing(&e));
            }
        };

        info!(
            "Loading <{}> with Spotify URI <{}>",
            audio_item.name, audio_item.uri
        );

        // (Most) podcasts seem to support only 96 kbps Ogg Vorbis, so fall back to it
        let formats = match self.config.bitrate {
            Bitrate::Bitrate96 => [
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
            ],
            Bitrate::Bitrate160 => [
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
            ],
            Bitrate::Bitrate320 => [
                AudioFileFormat::OGG_VORBIS_320,
                AudioFileFormat::MP3_320,
                AudioFileFormat::MP3_256,
                AudioFileFormat::OGG_VORBIS_160,
                AudioFileFormat::MP3_160,
                AudioFileFormat::OGG_VORBIS_96,
                AudioFileFormat::MP3_96,
            ],
        };

        let (format, file_id) =
            match formats
                .iter()
                .find_map(|format| match audio_item.files.get(format) {
                    Some(&file_id) => Some((*format, file_id)),
                    _ => None,
                }) {
                Some(t) => t,
                None => {
                    warn!(
                        "<{}> is not available in any supported format",
                        audio_item.name
                    );
                    return Err(Missing::NotThere);
                }
            };

        let bytes_per_second = self.stream_data_rate(format).ok_or(Missing::NotThere)?;

        // This is only a loop to be able to reload the file if an error occurred
        // while opening a cached file.
        loop {
            let encrypted_file = AudioFile::open(&self.session, file_id, bytes_per_second);

            let encrypted_file = match encrypted_file.await {
                Ok(encrypted_file) => encrypted_file,
                Err(e) => {
                    error!("Unable to load encrypted file: {e:?}");
                    return Err(missing(&e));
                }
            };

            let is_cached = encrypted_file.is_cached();

            // The readers below wait this long for data, and then tell of a broken file.
            let opened = Instant::now();
            let unreadable = || {
                if !is_cached && opened.elapsed() >= AudioFetchParams::get().download_timeout {
                    Missing::NoAnswer
                } else {
                    Missing::NotThere
                }
            };

            let stream_loader_controller = encrypted_file
                .get_stream_loader_controller()
                .map_err(|e| missing(&e))?;

            // Not all audio files are encrypted. If we can't get a key, try loading the track
            // without decryption. If the file was encrypted after all, the decoder will fail
            // parsing and bail out, so we should be safe from outputting ear-piercing noise.
            let key = match self.session.audio_key().request(track_id, file_id).await {
                Ok(key) => Some(key),
                // Only a refusal says that there is no key.
                Err(e)
                    if !matches!(e.error.downcast_ref(), Some(AudioKeyError::AesKey))
                        && missing(&e) == Missing::NoAnswer =>
                {
                    warn!("No answer to the request for a key: {e}");
                    return Err(Missing::NoAnswer);
                }
                Err(e) => {
                    warn!("Unable to load key, continuing without decryption: {e}");
                    None
                }
            };

            let mut decrypted_file = AudioDecrypt::new(key, encrypted_file);

            let is_ogg_vorbis = AudioFiles::is_ogg_vorbis(format);
            let (offset, mut normalisation_data) = if is_ogg_vorbis {
                // Spotify stores normalisation data in a custom Ogg packet instead of Vorbis comments.
                let normalisation_data =
                    NormalisationData::parse_from_ogg(&mut decrypted_file).ok();
                (SPOTIFY_OGG_HEADER_END, normalisation_data)
            } else {
                (0, None)
            };

            let audio_file = match Subfile::new(
                decrypted_file,
                offset,
                stream_loader_controller.len() as u64,
            ) {
                Ok(audio_file) => audio_file,
                Err(e) => {
                    error!("PlayerTrackLoader::load_track error opening subfile: {e}");
                    return Err(unreadable());
                }
            };

            let mut symphonia_decoder = |audio_file, format| {
                SymphoniaDecoder::new(audio_file, format).map(|mut decoder| {
                    // For formats other that Vorbis, we'll try getting normalisation data from
                    // ReplayGain metadata fields, if present.
                    if normalisation_data.is_none() {
                        normalisation_data = decoder.normalisation_data();
                    }
                    Box::new(decoder) as Decoder
                })
            };

            let mut hint = Hint::new();
            if let Some(mime_type) = AudioFiles::mime_type(format) {
                hint.mime_type(mime_type);
            }

            #[cfg(feature = "passthrough-decoder")]
            let decoder_type = if self.config.passthrough {
                PassthroughDecoder::new(audio_file, format).map(|x| Box::new(x) as Decoder)
            } else {
                symphonia_decoder(audio_file, hint)
            };

            #[cfg(not(feature = "passthrough-decoder"))]
            let decoder_type = { symphonia_decoder(audio_file, hint) };

            let normalisation_data = normalisation_data.unwrap_or_else(|| {
                warn!("Unable to get normalisation data, continuing with defaults.");
                NormalisationData::default()
            });

            let mut decoder = match decoder_type {
                Ok(decoder) => decoder,
                Err(e) if is_cached => {
                    warn!("Unable to read cached audio file: {e}. Trying to download it.");

                    match self.session.cache() {
                        Some(cache) => {
                            if cache.remove_file(file_id).is_err() {
                                error!("Error removing file from cache");
                                return Err(Missing::NotThere);
                            }
                        }
                        None => {
                            error!("If the audio file is cached, a cache should exist");
                            return Err(Missing::NotThere);
                        }
                    }

                    // Just try it again
                    continue;
                }
                Err(e) => {
                    error!("Unable to read audio file: {e}");
                    return Err(unreadable());
                }
            };

            let duration_ms = audio_item.duration_ms;
            // Don't try to seek past the track's duration.
            // If the position is invalid just start from
            // the beginning of the track.
            let position_ms = if position_ms > duration_ms {
                warn!(
                    "Invalid start position of {position_ms} ms exceeds track's duration of {duration_ms} ms, starting track from the beginning"
                );
                0
            } else {
                position_ms
            };

            // Ensure the starting position. Even when we want to play from the beginning,
            // the cursor may have been moved by parsing normalisation data. This may not
            // matter for playback (but won't hurt either), but may be useful for the
            // passthrough decoder.
            let stream_position_ms = match decoder.seek(position_ms) {
                Ok(new_position_ms) => new_position_ms,
                Err(e) => {
                    error!(
                        "PlayerTrackLoader::load_track error seeking to starting position {position_ms}: {e}"
                    );
                    return Err(unreadable());
                }
            };

            // Ensure streaming mode now that we are ready to play from the requested position.
            stream_loader_controller.set_stream_mode();

            let is_explicit = audio_item.is_explicit;

            info!("<{}> ({} ms) loaded", audio_item.name, duration_ms);

            return Ok(PlayerLoadedTrackData {
                decoder,
                normalisation_data,
                stream_loader_controller,
                audio_item,
                bytes_per_second,
                duration_ms,
                stream_position_ms,
                is_explicit,
            });
        }
    }

    async fn load_local_track(
        &self,
        track_uri: SpotifyUri,
        position_ms: u32,
    ) -> Result<PlayerLoadedTrackData, Missing> {
        info!("Loading local file with Spotify URI <{}>", track_uri);

        let SpotifyUri::Local { duration, .. } = track_uri else {
            error!("Unable to determine track duration for local file: not a local file URI");
            return Err(Missing::NotThere);
        };

        let entry = self.local_file_lookup.get(&track_uri);

        let Some(path) = entry else {
            error!("Unable to find file path for local file <{track_uri}>");
            return Err(Missing::NotThere);
        };

        let src = match File::open(path) {
            Ok(src) => src,
            Err(e) => {
                error!("Failed to open local file: {e}");
                return Err(Missing::NotThere);
            }
        };

        let mut hint = Hint::new();
        if let Some(file_extension) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(file_extension);
        }

        let decoder = match SymphoniaDecoder::new(src, hint) {
            Ok(decoder) => decoder,
            Err(e) => {
                error!("Error decoding local file: {e}");
                return Err(Missing::NotThere);
            }
        };

        let mut decoder = Box::new(decoder);
        let normalisation_data = decoder.normalisation_data().unwrap_or_else(|| {
            warn!("Unable to get normalisation data, continuing with defaults.");
            NormalisationData::default()
        });

        let local_file_metadata = decoder.local_file_metadata().unwrap_or_default();

        let stream_position_ms = match decoder.seek(position_ms) {
            Ok(new_position_ms) => new_position_ms,
            Err(e) => {
                error!(
                    "PlayerTrackLoader::load_local_track error seeking to starting position {position_ms}: {e}"
                );
                return Err(Missing::NotThere);
            }
        };

        let file_size = fs::metadata(path).map_err(|_| Missing::NotThere)?.len();
        let bytes_per_second = (file_size / duration.as_secs().max(1)) as usize;

        let stream_loader_controller = StreamLoaderController::from_local_file(file_size);

        let name = local_file_metadata.name.unwrap_or_default();

        info!("Loaded <{name}> from path <{}>", path.display());

        Ok(PlayerLoadedTrackData {
            decoder,
            normalisation_data,
            stream_loader_controller,
            bytes_per_second,
            duration_ms: duration.as_millis() as u32,
            stream_position_ms,
            is_explicit: false,
            audio_item: AudioItem {
                duration_ms: duration.as_millis() as u32,
                uri: track_uri.to_uri().unwrap_or_default(),
                track_id: track_uri,
                files: Default::default(),
                name,
                // We can't get a CoverImage.URL for the track image, applications will have to parse the file metadata themselves using unique_fields.path
                covers: vec![],
                language: local_file_metadata
                    .language
                    .map(|val| vec![val])
                    .unwrap_or_default(),
                is_explicit: false,
                availability: Ok(()),
                alternatives: None,
                unique_fields: UniqueFields::Local {
                    artists: local_file_metadata.artists,
                    album: local_file_metadata.album,
                    album_artists: local_file_metadata.album_artists,
                    number: local_file_metadata.number,
                    disc_number: local_file_metadata.disc_number,
                    path: path.to_path_buf(),
                },
            },
        })
    }
}

impl Future for PlayerInternal {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // While this is written as a future, it still contains blocking code.
        // It must be run on its own thread.
        let passthrough = self.config.passthrough;

        loop {
            let mut all_futures_completed_or_not_ready = true;

            // process commands that were sent to us
            let cmd = match self.commands.poll_recv(cx) {
                Poll::Ready(None) => return Poll::Ready(()), // client has disconnected - shut down.
                Poll::Ready(Some(cmd)) => {
                    all_futures_completed_or_not_ready = false;
                    Some(cmd)
                }
                _ => None,
            };

            if let Some(cmd) = cmd {
                if let Err(e) = self.handle_command(cmd) {
                    error!("Error handling command: {e}");
                }
            }

            self.poll_loading(cx);
            self.poll_ahead(cx);

            if self.state.is_playing() {
                self.ensure_sink_running();
                let speed = self.speed();

                if let PlayerState::Playing {
                    ref track_id,
                    play_request_id,
                    ref mut decoder,
                    normalisation_factor,
                    ref mut stream_position_ms,
                    ref mut reported_nominal_start_time,
                    ..
                } = self.state
                {
                    let track_id = track_id.clone();
                    match decoder.next_packet() {
                        Ok(result) => {
                            if let Some((ref packet_position, ref packet)) = result {
                                let new_stream_position_ms = packet_position.position_ms;
                                let expected_position_ms = std::mem::replace(
                                    &mut *stream_position_ms,
                                    new_stream_position_ms,
                                );

                                if !passthrough {
                                    match packet.samples() {
                                        Ok(_) => {
                                            let new_stream_position = Duration::from_millis(
                                                new_stream_position_ms as u64,
                                            );

                                            let now = Instant::now();

                                            // Only notify if we're skipped some packets *or* we are behind.
                                            // If we're ahead it's probably due to a buffer of the backend
                                            // and we're actually in time.
                                            let notify_about_position =
                                                match *reported_nominal_start_time {
                                                    None => true,
                                                    Some(reported_nominal_start_time) => {
                                                        let mut notify = false;

                                                        if packet_position.skipped {
                                                            if let Some(ahead) = new_stream_position
                                                                .checked_sub(Duration::from_millis(
                                                                    expected_position_ms as u64,
                                                                ))
                                                            {
                                                                notify |=
                                                                    ahead >= Duration::from_secs(1)
                                                            }
                                                        }

                                                        if let Some(lag) = now
                                                            .checked_duration_since(
                                                                reported_nominal_start_time,
                                                            )
                                                        {
                                                            if let Some(lag) =
                                                                lag.checked_sub(heard_in(
                                                                    new_stream_position,
                                                                    speed,
                                                                ))
                                                            {
                                                                notify |=
                                                                    lag >= Duration::from_secs(1)
                                                            }
                                                        }

                                                        notify
                                                    }
                                                };

                                            if notify_about_position {
                                                *reported_nominal_start_time = now.checked_sub(
                                                    heard_in(new_stream_position, speed),
                                                );
                                                self.send_event(PlayerEvent::PositionCorrection {
                                                    play_request_id,
                                                    track_id: track_id.clone(),
                                                    position_ms: new_stream_position_ms,
                                                });
                                            }

                                            if let Some(interval) =
                                                self.config.position_update_interval
                                            {
                                                let last_progress_update_since_ms =
                                                    now.duration_since(self.last_progress_update);

                                                if last_progress_update_since_ms > interval {
                                                    self.last_progress_update = now;
                                                    self.send_event(PlayerEvent::PositionChanged {
                                                        play_request_id,
                                                        track_id,
                                                        position_ms: new_stream_position_ms,
                                                    });
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            error!(
                                                "Skipping to next track, unable to decode samples for track <{track_id:?}>: {e:?}"
                                            );
                                            self.send_event(PlayerEvent::EndOfTrack {
                                                track_id,
                                                play_request_id,
                                            })
                                        }
                                    }
                                }
                            }

                            self.handle_packet(result, normalisation_factor);
                        }
                        Err(e) if self.is_torn() => {
                            warn!("The network did not keep up with the track: {e}");
                            self.wait_for_the_rest();
                        }
                        Err(e) => {
                            error!(
                                "Skipping to next track, unable to get next packet for track <{track_id:?}>: {e:?}"
                            );
                            self.send_event(PlayerEvent::EndOfTrack {
                                track_id,
                                play_request_id,
                            })
                        }
                    }
                } else {
                    error!("PlayerInternal poll: Invalid PlayerState");
                    exit(1);
                };
            }

            if let PlayerState::Playing {
                ref track_id,
                play_request_id,
                duration_ms,
                stream_position_ms,
                ref mut stream_loader_controller,
                ref mut suggested_to_preload_next_track,
                ..
            }
            | PlayerState::Paused {
                ref track_id,
                play_request_id,
                duration_ms,
                stream_position_ms,
                ref mut stream_loader_controller,
                ref mut suggested_to_preload_next_track,
                ..
            } = self.state
            {
                let track_id = track_id.clone();

                if (!*suggested_to_preload_next_track)
                    && ((duration_ms as i64 - stream_position_ms as i64)
                        < PRELOAD_NEXT_TRACK_BEFORE_END_DURATION_MS as i64)
                    && stream_loader_controller.range_to_end_available()
                {
                    *suggested_to_preload_next_track = true;
                    self.send_event(PlayerEvent::TimeToPreloadNextTrack {
                        track_id,
                        play_request_id,
                    });
                }
            }

            if (!self.state.is_playing()) && all_futures_completed_or_not_ready {
                // What is waited for does not always wake us up: a file, or the next try.
                let waits = matches!(self.state, PlayerState::Loading { .. });
                if waits || self.ahead.has_work() {
                    let mut look = Box::pin(tokio::time::sleep(LOOK));
                    if look.as_mut().poll(cx).is_ready() {
                        continue;
                    }
                    self.look = Some(look);
                } else {
                    self.look = None;
                }
                return Poll::Pending;
            }
        }
    }
}

/// Opens tracks with the session and the settings of one moment.
struct Opener {
    loader: PlayerTrackLoader,
    load_handles: Arc<Mutex<HashMap<thread::ThreadId, thread::JoinHandle<()>>>>,
}

impl Opener {
    fn load(&self, spotify_uri: SpotifyUri, position_ms: u32) -> Loader {
        // This method creates a future that returns the loaded stream and associated info.
        // Ideally all work should be done using asynchronous code. However, seek() on the
        // audio stream is implemented in a blocking fashion. Thus, we can't turn it into future
        // easily. Instead we spawn a thread to do the work and return a one-shot channel as the
        // future to work with.

        let loader = PlayerTrackLoader {
            session: self.loader.session.clone(),
            config: self.loader.config.clone(),
            local_file_lookup: self.loader.local_file_lookup.clone(),
        };

        let (mut result_tx, result_rx) = oneshot::channel();

        let load_handles_clone = self.load_handles.clone();
        let handle = tokio::runtime::Handle::current();

        let load_handle = thread::spawn(move || {
            let data = handle.block_on(async {
                let load = loader.load_track(spotify_uri, position_ms);
                // A network that went away may never answer, and nobody waits any more.
                tokio::select! {
                    data = load => Some(data),
                    () = result_tx.closed() => None,
                }
            });
            if let Some(data) = data {
                let _ = result_tx.send(data);
            }

            let mut load_handles = load_handles_clone.lock().expect(LOAD_HANDLES_POISON_MSG);
            load_handles.remove(&thread::current().id());
        });

        let mut load_handles = self.load_handles.lock().expect(LOAD_HANDLES_POISON_MSG);
        load_handles.insert(load_handle.thread().id(), load_handle);

        Box::pin(async { result_rx.await.unwrap_or(Err(Missing::NotThere)) })
    }
}

impl PlayerInternal {
    /// Goes on with the track that shall play. While the network gives no answer it is asked
    /// for again and again: a track that is only late is never told to be unavailable.
    fn poll_loading(&mut self, cx: &mut Context<'_>) {
        let PlayerState::Loading {
            ref track_id,
            play_request_id,
            start_playback,
            position_ms,
            ref mut loader,
            ref mut tries,
        } = self.state
        else {
            return;
        };
        let track_id = track_id.clone();
        let now = Instant::now();
        let loaded = match loader {
            None if tries.given_up || now < tries.at => return,
            None => {
                tries.at = now;
                let mut next = self.load_track(track_id.clone(), position_ms);
                let loaded = next.as_mut().poll(cx);
                if let PlayerState::Loading { ref mut loader, .. } = self.state {
                    *loader = Some(next);
                }
                loaded
            }
            Some(loader) => loader.as_mut().poll(cx),
        };
        let PlayerState::Loading {
            ref mut loader,
            ref mut tries,
            ..
        } = self.state
        else {
            return;
        };
        match loaded {
            Poll::Ready(Ok(loaded_track)) => {
                self.begin(
                    track_id,
                    play_request_id,
                    loaded_track,
                    start_playback,
                    position_ms,
                );
            }
            Poll::Ready(Err(Missing::NotThere)) => {
                error!("Skipping to next track, unable to load track <{track_id:?}>");
                *loader = None;
                tries.given_up = true;
                self.send_event(PlayerEvent::Unavailable {
                    track_id,
                    play_request_id,
                });
            }
            Poll::Pending if now.duration_since(tries.at) < TRY_LIMIT => (),
            Poll::Pending | Poll::Ready(Err(Missing::NoAnswer)) => {
                *loader = None;
                let pause = TRY_PAUSES[tries.count.min(TRY_PAUSES.len() - 1)];
                tries.at = now + Duration::from_secs(pause);
                tries.count += 1;
            }
        }
    }

    /// Plays a track that is open from this position on. What does not get there is loaded
    /// anew.
    fn begin(
        &mut self,
        track_id: SpotifyUri,
        play_request_id: u64,
        mut loaded_track: PlayerLoadedTrackData,
        play: bool,
        position_ms: u32,
    ) {
        if position_ms.abs_diff(loaded_track.stream_position_ms) > SAME_PLACE_MS {
            // This may be blocking.
            match loaded_track.decoder.seek(position_ms) {
                Ok(position_ms) => loaded_track.stream_position_ms = position_ms,
                Err(e) => {
                    warn!("The track is loaded anew, as the position was not reached: {e}");
                    let tries = Tries::new(Instant::now());
                    self.wait_for(track_id, play_request_id, play, position_ms, None, tries);
                    return;
                }
            }
        }
        self.start_playback(track_id, play_request_id, loaded_track, play);
    }

    fn wait_for(
        &mut self,
        track_id: SpotifyUri,
        play_request_id: u64,
        start_playback: bool,
        position_ms: u32,
        loader: Option<Loader>,
        tries: Tries,
    ) {
        self.state = PlayerState::Loading {
            track_id,
            play_request_id,
            start_playback,
            position_ms,
            loader,
            tries,
        };
        self.show_songs();
    }

    /// Loads the current track anew from this position on, if its file is not whole.
    fn load_from(&mut self, position_ms: u32) {
        let play = self.state.is_playing();
        if let PlayerState::Playing {
            ref track_id,
            play_request_id,
            ref stream_loader_controller,
            ..
        }
        | PlayerState::Paused {
            ref track_id,
            play_request_id,
            ref stream_loader_controller,
            ..
        } = self.state
        {
            if !stream_loader_controller.range_to_end_available() {
                let track_id = track_id.clone();
                let tries = Tries::new(Instant::now());
                self.wait_for(track_id, play_request_id, play, position_ms, None, tries);
            }
        }
    }

    /// The track ended because the network did not bring the rest. More than a few times at
    /// the same place it is the file.
    fn is_torn(&self) -> bool {
        let PlayerState::Playing {
            ref stream_loader_controller,
            stream_position_ms,
            ..
        } = self.state
        else {
            return false;
        };
        let (position, times) = self.torn;
        !stream_loader_controller.range_to_end_available()
            && (times < TORN_TIMES || position.abs_diff(stream_position_ms) > 1000)
    }

    /// Goes on where the track broke off, as soon as the rest comes.
    fn wait_for_the_rest(&mut self) {
        let PlayerState::Playing {
            ref track_id,
            play_request_id,
            stream_position_ms: at,
            ..
        } = self.state
        else {
            return;
        };
        let track_id = track_id.clone();
        self.torn = match self.torn {
            (position, times) if position.abs_diff(at) <= 1000 => (at, times + 1),
            _ => (at, 1),
        };
        // The reader waited so long before it gave up.
        let waited = AudioFetchParams::get().download_timeout;
        let now = Instant::now();
        let tries = Tries::new(now.checked_sub(waited).unwrap_or(now));
        self.wait_for(track_id, play_request_id, true, at, None, tries);
    }

    /// Goes on with the tracks for later. The one that plays comes first.
    fn poll_ahead(&mut self, cx: &mut Context<'_>) {
        if !self.ahead.has_work() {
            return;
        }
        let mut news = false;
        let (free, playing) = match &self.state {
            PlayerState::Playing {
                stream_loader_controller,
                ..
            }
            | PlayerState::Paused {
                stream_loader_controller,
                ..
            } => {
                let size = stream_loader_controller.len();
                news = (self.ahead).plays(size, stream_loader_controller.available());
                (stream_loader_controller.range_to_end_available(), size)
            }
            PlayerState::EndOfTrack { loaded_track, .. } => (true, loaded_track.size()),
            PlayerState::Loading { .. } => (false, 0),
            _ => (true, 0),
        };
        let opener = self.opener();
        news |= (self.ahead).poll(cx, Instant::now(), free, playing, |uri| {
            // A session that is over gives no answer.
            let remote = !matches!(uri, SpotifyUri::Local { .. });
            (!remote || !opener.loader.session.is_invalid()).then(|| opener.load(uri.clone(), 0))
        });
        if !news {
            return;
        }
        self.show_songs();
        let Some(next) = &self.next else {
            return;
        };
        if self.ahead.is_not_there(next) {
            // Let Spirc know that the track was unavailable.
            let track_id = next.clone();
            self.next = None;
            if let PlayerState::Playing {
                play_request_id, ..
            }
            | PlayerState::Paused {
                play_request_id, ..
            } = self.state
            {
                self.send_event(PlayerEvent::Unavailable {
                    track_id,
                    play_request_id,
                });
            }
        }
    }

    fn handle_command_preload_ahead(&mut self, mut tracks: Vec<SpotifyUri>) {
        if tracks.is_empty() {
            self.next = None;
        } else {
            // The current one is there already, also when the list comes round to it.
            if let PlayerState::Playing { track_id, .. }
            | PlayerState::Paused { track_id, .. }
            | PlayerState::Loading { track_id, .. } = &self.state
            {
                tracks.retain(|track| track != track_id);
            }
            if let Some(next) = &self.next {
                tracks.retain(|track| track != next);
                tracks.insert(0, next.clone());
            }
            if tracks.is_empty() {
                return;
            }
        }
        self.ahead.want(tracks, Instant::now());
        self.show_songs();
    }

    /// Keeps the track that played, before another one takes its place.
    fn put_away(&mut self) {
        let old = mem::replace(&mut self.state, PlayerState::Stopped);
        let (track_id, track) = match old {
            PlayerState::Playing {
                track_id,
                stream_position_ms,
                decoder,
                audio_item,
                stream_loader_controller,
                bytes_per_second,
                duration_ms,
                normalisation_data,
                is_explicit,
                ..
            }
            | PlayerState::Paused {
                track_id,
                stream_position_ms,
                decoder,
                audio_item,
                stream_loader_controller,
                bytes_per_second,
                duration_ms,
                normalisation_data,
                is_explicit,
                ..
            } => (
                track_id,
                PlayerLoadedTrackData {
                    decoder,
                    normalisation_data,
                    stream_loader_controller,
                    audio_item,
                    bytes_per_second,
                    duration_ms,
                    stream_position_ms,
                    is_explicit,
                },
            ),
            PlayerState::EndOfTrack {
                track_id,
                loaded_track,
                ..
            } => (track_id, loaded_track),
            _ => return,
        };
        self.ahead.keep(track_id, track);
    }

    /// Tells what is loaded.
    fn show_songs(&self) {
        let song = |uri: &SpotifyUri,
                    item: &AudioItem,
                    duration_ms: u32,
                    loader: &StreamLoaderController| LoadedSong {
            uri: uri.clone(),
            name: item.name.clone(),
            duration_ms,
            loader: loader.clone(),
        };
        let playing = match &self.state {
            PlayerState::Playing {
                track_id,
                audio_item,
                duration_ms,
                stream_loader_controller,
                ..
            }
            | PlayerState::Paused {
                track_id,
                audio_item,
                duration_ms,
                stream_loader_controller,
                ..
            } => Some(song(
                track_id,
                audio_item,
                *duration_ms,
                stream_loader_controller,
            )),
            _ => None,
        };
        let awaited = match &self.state {
            PlayerState::Loading {
                track_id,
                start_playback,
                position_ms,
                tries,
                ..
            } => Some(Awaited {
                uri: track_id.clone(),
                position_ms: *position_ms,
                play: *start_playback,
                since: tries.since,
            }),
            _ => None,
        };
        let all = |(uri, track): (&SpotifyUri, &PlayerLoadedTrackData)| {
            song(
                uri,
                &track.audio_item,
                track.duration_ms,
                &track.stream_loader_controller,
            )
        };
        *self.songs.lock().unwrap_or_else(|e| e.into_inner()) = LoadedSongs {
            playing,
            ahead: self.ahead.ahead().map(all).collect(),
            behind: self.ahead.behind().map(all).collect(),
            awaited,
            failing_since: self.ahead.failing_since(),
        };
    }

    fn ensure_sink_running(&mut self) {
        if self.sink_status != SinkStatus::Running {
            trace!("== Starting sink ==");
            if let Some(callback) = &mut self.sink_event_callback {
                callback(SinkStatus::Running);
            }
            match self.sink.start() {
                Ok(()) => self.sink_status = SinkStatus::Running,
                Err(e) => {
                    error!("{e}");
                    self.handle_pause();
                }
            }
        }
    }

    fn ensure_sink_stopped(&mut self, temporarily: bool) {
        match self.sink_status {
            SinkStatus::Running => {
                trace!("== Stopping sink ==");
                match self.sink.stop() {
                    Ok(()) => {
                        self.sink_status = if temporarily {
                            SinkStatus::TemporarilyClosed
                        } else {
                            SinkStatus::Closed
                        };
                        if let Some(callback) = &mut self.sink_event_callback {
                            callback(self.sink_status);
                        }
                    }
                    Err(e) => {
                        error!("{e}");
                        exit(1);
                    }
                }
            }
            SinkStatus::TemporarilyClosed => {
                if !temporarily {
                    self.sink_status = SinkStatus::Closed;
                    if let Some(callback) = &mut self.sink_event_callback {
                        callback(SinkStatus::Closed);
                    }
                }
            }
            SinkStatus::Closed => (),
        }
    }

    fn handle_player_stop(&mut self) {
        match self.state {
            PlayerState::Playing {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::Paused {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::EndOfTrack {
                ref track_id,
                play_request_id,
                ..
            }
            | PlayerState::Loading {
                ref track_id,
                play_request_id,
                ..
            } => {
                let track_id = track_id.clone();

                self.ensure_sink_stopped(false);
                self.send_event(PlayerEvent::Stopped {
                    track_id,
                    play_request_id,
                });
                self.state = PlayerState::Stopped;
                self.show_songs();
            }
            PlayerState::Stopped => (),
            PlayerState::Invalid => {
                error!("PlayerInternal::handle_player_stop in invalid state");
                exit(1);
            }
        }
    }

    fn handle_play(&mut self) {
        match self.state {
            PlayerState::Paused {
                ref track_id,
                play_request_id,
                stream_position_ms,
                ..
            } => {
                let track_id = track_id.clone();

                self.state.paused_to_playing();
                self.renew_nominal_start_time();
                self.send_event(PlayerEvent::Playing {
                    track_id,
                    play_request_id,
                    position_ms: stream_position_ms,
                });
                self.ensure_sink_running();
            }
            PlayerState::Loading {
                ref mut start_playback,
                ..
            } => {
                *start_playback = true;
                self.show_songs();
            }
            _ => error!("Player::play called from invalid state: {:?}", self.state),
        }
    }

    fn handle_pause(&mut self) {
        match self.state {
            PlayerState::Paused { .. } => self.ensure_sink_stopped(false),
            PlayerState::Playing {
                ref track_id,
                play_request_id,
                stream_position_ms,
                ..
            } => {
                let track_id = track_id.clone();

                self.state.playing_to_paused();

                self.ensure_sink_stopped(false);
                self.send_event(PlayerEvent::Paused {
                    track_id,
                    play_request_id,
                    position_ms: stream_position_ms,
                });
            }
            PlayerState::Loading {
                ref mut start_playback,
                ..
            } => {
                *start_playback = false;
                self.show_songs();
            }
            _ => error!("Player::pause called from invalid state: {:?}", self.state),
        }
    }

    fn handle_packet(
        &mut self,
        packet: Option<(AudioPacketPosition, AudioPacket)>,
        normalisation_factor: f64,
    ) {
        match packet {
            Some((_, mut packet)) => {
                if let AudioPacket::Samples(ref mut data) = packet {
                    let speed = self.speed();
                    if speed != 100 || !self.stretch.is_empty() {
                        *data = self.stretch.push(data, speed);
                    }
                }

                self.write_packet(packet, normalisation_factor);
            }

            None => {
                // the last moment that waited for more
                let rest = self.stretch.finish();
                if !rest.is_empty() {
                    self.write_packet(AudioPacket::Samples(rest), normalisation_factor);
                    if !self.state.is_playing() {
                        // the sink failed: it is paused at the end
                        return;
                    }
                }

                self.state.playing_to_end_of_track();
                if let PlayerState::EndOfTrack {
                    ref track_id,
                    play_request_id,
                    ..
                } = self.state
                {
                    self.send_event(PlayerEvent::EndOfTrack {
                        track_id: track_id.clone(),
                        play_request_id,
                    })
                } else {
                    error!("PlayerInternal handle_packet: Invalid PlayerState");
                    exit(1);
                }
            }
        }
    }

    fn write_packet(&mut self, mut packet: AudioPacket, normalisation_factor: f64) {
        if !packet.is_empty() {
            if let AudioPacket::Samples(ref mut data) = packet {
                // Get the volume for the packet. In the case of hardware volume control
                // this will always be 1.0 (no change).
                let volume = self.volume_getter.attenuation_factor();

                // For the basic normalisation method, a normalisation factor of 1.0
                // indicates that there is nothing to normalise (all samples should pass
                // unaltered). For the dynamic method, there may still be peaks that we
                // want to shave off.
                //
                // No matter the case we apply volume attenuation last if there is any.
                let normalisation = self.config.normalisation || self.gain != 1.0;
                match (normalisation, self.config.normalisation_method) {
                    (false, _) => {
                        if volume < 1.0 {
                            for sample in data.iter_mut() {
                                *sample *= volume;
                            }
                        }
                    }
                    (true, NormalisationMethod::Dynamic) => {
                        // zero-cost shorthands
                        let threshold_db = self.config.normalisation_threshold_dbfs;
                        let knee_db = self.config.normalisation_knee_db;
                        let attack_cf = self.config.normalisation_attack_cf;
                        let release_cf = self.config.normalisation_release_cf;

                        // from one end to the other in a tenth of a second
                        let gain_step = 10.0 / f64::from(SAMPLES_PER_SECOND);

                        for sample in data.iter_mut() {
                            // Feedforward limiter in the log domain
                            // After: Giannoulis, D., Massberg, M., & Reiss, J.D. (2012).
                            // Digital Dynamic Range Compressor Design—A Tutorial and
                            // Analysis. Journal of The Audio Engineering Society, 60,
                            // 399-408.

                            // This implementation assumes audio is stereo.

                            // step 0: apply gain stage
                            let missing = normalisation_factor - self.gain;
                            self.gain += missing.clamp(-gain_step, gain_step);
                            *sample *= self.gain;

                            // step 1-4: half-wave rectification and conversion into dB, and
                            // gain computer with soft knee and subtractor
                            let limiter_db = {
                                // Add slight DC offset. Some samples are silence, which is
                                // -inf dB and gets the limiter stuck. Adding a small
                                // positive offset prevents this.
                                *sample += f64::MIN_POSITIVE;

                                let bias_db = ratio_to_db(sample.abs()) - threshold_db;
                                let knee_boundary_db = bias_db * 2.0;
                                if knee_boundary_db < -knee_db {
                                    0.0
                                } else if knee_boundary_db.abs() <= knee_db {
                                    let term = knee_boundary_db + knee_db;
                                    term * term * self.normalisation_knee_factor
                                } else {
                                    bias_db
                                }
                            };

                            // track left/right channel
                            let channel = self.normalisation_channel;
                            self.normalisation_channel ^= 1;

                            // step 5: smooth, decoupled peak detector for each channel
                            // Use direct references to reduce repeated array indexing
                            let integrator = &mut self.normalisation_integrators[channel];
                            let peak = &mut self.normalisation_peaks[channel];

                            *integrator = f64::max(
                                limiter_db,
                                release_cf * *integrator + (1.0 - release_cf) * limiter_db,
                            );
                            *peak = attack_cf * *peak + (1.0 - attack_cf) * *integrator;

                            // steps 6-8: conversion into level and multiplication into gain
                            // stage. Find maximum peak across both channels to couple the
                            // gain and maintain stereo imaging.
                            let max_peak =
                                f64::max(self.normalisation_peaks[0], self.normalisation_peaks[1]);
                            *sample *= db_to_ratio(-max_peak) * volume;
                        }
                    }
                    (true, NormalisationMethod::Basic) => {
                        if normalisation_factor < 1.0 || volume < 1.0 {
                            for sample in data.iter_mut() {
                                *sample *= normalisation_factor * volume;
                            }
                        }
                    }
                }
            }

            if let Err(e) = self.sink.write(packet, &mut self.converter) {
                error!("{e}");
                self.handle_pause();
            }
        }
    }

    fn normalisation_factor(&self, data: NormalisationData) -> f64 {
        let mut config = self.config.clone();
        if config.normalisation_type == NormalisationType::Auto {
            if self.auto_normalise_as_album {
                config.normalisation_type = NormalisationType::Album;
            } else {
                config.normalisation_type = NormalisationType::Track;
            }
        };
        NormalisationData::get_factor(&config, data)
    }

    fn handle_command_set_sound(&mut self, bitrate: Bitrate, normalisation: bool) {
        self.config.bitrate = bitrate;
        self.config.normalisation = normalisation;

        if let PlayerState::Playing {
            normalisation_data, ..
        }
        | PlayerState::Paused {
            normalisation_data, ..
        } = self.state
        {
            let factor = self.normalisation_factor(normalisation_data);
            if let PlayerState::Playing {
                ref mut normalisation_factor,
                ..
            }
            | PlayerState::Paused {
                ref mut normalisation_factor,
                ..
            } = self.state
            {
                *normalisation_factor = factor;
            }
        }
    }

    /// How fast the current track plays, per cent.
    fn speed(&self) -> u16 {
        match self.state {
            PlayerState::Playing { ref track_id, .. } => speed_of(track_id, self.episode_speed),
            _ => 100,
        }
    }

    /// Counts the time anew from where the track is now.
    fn renew_nominal_start_time(&mut self) {
        let speed = self.speed();
        if let PlayerState::Playing {
            stream_position_ms,
            ref mut reported_nominal_start_time,
            ..
        } = self.state
        {
            let position = Duration::from_millis(stream_position_ms as u64);
            *reported_nominal_start_time = Instant::now().checked_sub(heard_in(position, speed));
        }
    }

    fn start_playback(
        &mut self,
        track_id: SpotifyUri,
        play_request_id: u64,
        loaded_track: PlayerLoadedTrackData,
        start_playback: bool,
    ) {
        let audio_item = Box::new(loaded_track.audio_item.clone());

        self.send_event(PlayerEvent::TrackChanged { audio_item });

        // One that was loaded ahead only fetched what was asked for. Asking wakes it up.
        loaded_track.stream_loader_controller.set_stream_mode();
        loaded_track.stream_loader_controller.ask(0, 1);

        let position_ms = loaded_track.stream_position_ms;

        let normalisation_factor = self.normalisation_factor(loaded_track.normalisation_data);
        self.gain = normalisation_factor;
        self.stretch.clear();

        if start_playback {
            self.ensure_sink_running();
            self.send_event(PlayerEvent::Playing {
                track_id: track_id.clone(),
                play_request_id,
                position_ms,
            });

            self.state = PlayerState::Playing {
                track_id,
                play_request_id,
                decoder: loaded_track.decoder,
                audio_item: loaded_track.audio_item,
                normalisation_data: loaded_track.normalisation_data,
                normalisation_factor,
                stream_loader_controller: loaded_track.stream_loader_controller,
                duration_ms: loaded_track.duration_ms,
                bytes_per_second: loaded_track.bytes_per_second,
                stream_position_ms: loaded_track.stream_position_ms,
                reported_nominal_start_time: Instant::now()
                    .checked_sub(Duration::from_millis(position_ms as u64)),
                suggested_to_preload_next_track: false,
                is_explicit: loaded_track.is_explicit,
            };
            self.renew_nominal_start_time();
        } else {
            self.ensure_sink_stopped(false);

            self.state = PlayerState::Paused {
                track_id: track_id.clone(),
                play_request_id,
                decoder: loaded_track.decoder,
                audio_item: loaded_track.audio_item,
                normalisation_data: loaded_track.normalisation_data,
                normalisation_factor,
                stream_loader_controller: loaded_track.stream_loader_controller,
                duration_ms: loaded_track.duration_ms,
                bytes_per_second: loaded_track.bytes_per_second,
                stream_position_ms: loaded_track.stream_position_ms,
                suggested_to_preload_next_track: false,
                is_explicit: loaded_track.is_explicit,
            };

            self.send_event(PlayerEvent::Paused {
                track_id,
                play_request_id,
                position_ms,
            });
        }

        self.show_songs();
    }

    fn handle_command_load(
        &mut self,
        track_id: SpotifyUri,
        play_request_id_option: Option<u64>,
        play: bool,
        position_ms: u32,
    ) -> PlayerResult {
        let play_request_id =
            play_request_id_option.unwrap_or(self.play_request_id_generator.get());

        self.send_event(PlayerEvent::PlayRequestIdChanged { play_request_id });

        if !self.config.gapless {
            self.ensure_sink_stopped(play);
        }

        if matches!(self.state, PlayerState::Invalid) {
            return Err(Error::internal(format!(
                "Player::handle_command_load called from invalid state: {:?}",
                self.state
            )));
        }

        // Now we check at different positions whether we already have a pre-loaded version
        // of this track somewhere. If so, use it and return.

        // Check if there's a matching loaded track in the EndOfTrack player state.
        // This is the case if we're repeating the same track again.
        if let PlayerState::EndOfTrack {
            track_id: previous_track_id,
            ..
        } = &self.state
        {
            if *previous_track_id == track_id {
                let loaded_track = match mem::replace(&mut self.state, PlayerState::Invalid) {
                    PlayerState::EndOfTrack { loaded_track, .. } => loaded_track,
                    _ => {
                        return Err(Error::internal(format!(
                            "PlayerInternal::handle_command_load repeating the same track: invalid state: {:?}",
                            self.state
                        )));
                    }
                };

                self.begin(track_id, play_request_id, loaded_track, play, position_ms);
                if let PlayerState::Invalid = self.state {
                    return Err(Error::internal(format!(
                        "PlayerInternal::handle_command_load repeating the same track: start_playback() did not transition to valid player state: {:?}",
                        self.state
                    )));
                }
                return Ok(());
            }
        }

        // Check if we are already playing the track. If so, just do a seek and update our info.
        if let PlayerState::Playing {
            track_id: ref current_track_id,
            ..
        }
        | PlayerState::Paused {
            track_id: ref current_track_id,
            ..
        } = self.state
        {
            if *current_track_id == track_id {
                // we can use the current decoder.
                // Move the info from the current state into a PlayerLoadedTrackData so we can use
                // the usual code path to start playback.
                let old_state = mem::replace(&mut self.state, PlayerState::Invalid);

                if let PlayerState::Playing {
                    stream_position_ms,
                    decoder,
                    audio_item,
                    stream_loader_controller,
                    bytes_per_second,
                    duration_ms,
                    normalisation_data,
                    is_explicit,
                    ..
                }
                | PlayerState::Paused {
                    stream_position_ms,
                    decoder,
                    audio_item,
                    stream_loader_controller,
                    bytes_per_second,
                    duration_ms,
                    normalisation_data,
                    is_explicit,
                    ..
                } = old_state
                {
                    let loaded_track = PlayerLoadedTrackData {
                        decoder,
                        normalisation_data,
                        stream_loader_controller,
                        audio_item,
                        bytes_per_second,
                        duration_ms,
                        stream_position_ms,
                        is_explicit,
                    };

                    self.begin(track_id, play_request_id, loaded_track, play, position_ms);

                    if let PlayerState::Invalid = self.state {
                        return Err(Error::internal(format!(
                            "PlayerInternal::handle_command_load already playing this track: start_playback() did not transition to valid player state: {:?}",
                            self.state
                        )));
                    }

                    return Ok(());
                } else {
                    return Err(Error::internal(format!(
                        "PlayerInternal::handle_command_load already playing this track: invalid state: {:?}",
                        self.state
                    )));
                }
            }
        }

        // Check if the requested track is in the store already. If so use it.
        self.torn = (0, 0);
        if self.next.as_ref() == Some(&track_id) {
            self.next = None;
        }
        let taken = self.ahead.take(&track_id);
        self.put_away();
        let loader = match taken {
            Taken::Track(loaded_track) => {
                self.begin(track_id, play_request_id, loaded_track, play, position_ms);
                return Ok(());
            }
            Taken::Loading(loader) => Some(loader),
            Taken::Nothing => None,
        };

        self.send_event(PlayerEvent::Loading {
            track_id: track_id.clone(),
            play_request_id,
            position_ms,
        });
        let tries = Tries::new(Instant::now());
        self.wait_for(track_id, play_request_id, play, position_ms, loader, tries);

        Ok(())
    }

    fn handle_command_preload(&mut self, track_id: SpotifyUri) {
        debug!("Preloading track");
        if let PlayerState::Playing {
            track_id: current_track_id,
            ..
        }
        | PlayerState::Paused {
            track_id: current_track_id,
            ..
        }
        | PlayerState::EndOfTrack {
            track_id: current_track_id,
            ..
        } = &self.state
        {
            if *current_track_id == track_id {
                // we already have the requested track loaded.
                return;
            }
        }
        self.next = Some(track_id.clone());
        self.ahead.want_first(track_id, Instant::now());
        self.show_songs();
    }

    fn handle_command_seek(&mut self, position_ms: u32) -> PlayerResult {
        // When we are still loading, the user may immediately ask to
        // seek to another position yet the decoder won't be ready for
        // that. In this case just restart the loading process but
        // with the requested position.
        if let PlayerState::Loading {
            ref track_id,
            play_request_id,
            start_playback,
            ..
        } = self.state
        {
            return self.handle_command_load(
                track_id.clone(),
                Some(play_request_id),
                start_playback,
                position_ms,
            );
        }

        if let Some(decoder) = self.state.decoder() {
            match decoder.seek(position_ms) {
                Ok(new_position_ms) => {
                    if let PlayerState::Playing {
                        ref mut stream_position_ms,
                        ref track_id,
                        play_request_id,
                        ..
                    }
                    | PlayerState::Paused {
                        ref mut stream_position_ms,
                        ref track_id,
                        play_request_id,
                        ..
                    } = self.state
                    {
                        *stream_position_ms = new_position_ms;
                        self.stretch.clear();

                        self.send_event(PlayerEvent::Seeked {
                            play_request_id,
                            track_id: track_id.clone(),
                            position_ms: new_position_ms,
                        });
                    }
                }
                Err(e) => {
                    error!("PlayerInternal::handle_command_seek error: {e}");
                    self.load_from(position_ms);
                    return Ok(());
                }
            }
        } else {
            error!("Player::seek called from invalid state: {:?}", self.state);
        }

        // ensure we have a bit of a buffer of downloaded data
        self.preload_data_before_playback()?;

        self.renew_nominal_start_time();

        Ok(())
    }

    fn handle_command(&mut self, cmd: PlayerCommand) -> PlayerResult {
        debug!("command={cmd:?}");
        match cmd {
            PlayerCommand::Load {
                track_id,
                play,
                position_ms,
            } => self.handle_command_load(track_id, None, play, position_ms)?,

            PlayerCommand::Preload { track_id } => self.handle_command_preload(track_id),

            PlayerCommand::PreloadAhead(tracks) => self.handle_command_preload_ahead(tracks),

            PlayerCommand::Seek(position_ms) => self.handle_command_seek(position_ms)?,

            PlayerCommand::Play => self.handle_play(),

            PlayerCommand::Pause => self.handle_pause(),

            PlayerCommand::Stop => self.handle_player_stop(),

            PlayerCommand::SetAhead(limits) => self.ahead.limit(limits),

            PlayerCommand::SetSession(session) => {
                self.session = session;
                let now = Instant::now();
                self.ahead.try_anew(now);
                self.show_songs();
                if let PlayerState::Loading {
                    ref mut loader,
                    ref mut tries,
                    ..
                } = self.state
                {
                    if loader.is_none() || now.duration_since(tries.at) > Duration::from_secs(2) {
                        *loader = None;
                        tries.at = now;
                    }
                }
            }

            PlayerCommand::AddEventSender(sender) => self.event_senders.push(sender),

            PlayerCommand::SetSinkEventCallback(callback) => self.sink_event_callback = callback,

            PlayerCommand::EmitVolumeChangedEvent(volume) => {
                self.send_event(PlayerEvent::VolumeChanged { volume })
            }

            PlayerCommand::EmitRepeatChangedEvent { context, track } => {
                self.send_event(PlayerEvent::RepeatChanged { context, track })
            }

            PlayerCommand::EmitShuffleChangedEvent(shuffle) => {
                self.send_event(PlayerEvent::ShuffleChanged { shuffle })
            }

            PlayerCommand::EmitAutoPlayChangedEvent(auto_play) => {
                self.send_event(PlayerEvent::AutoPlayChanged { auto_play })
            }

            PlayerCommand::EmitSessionClientChangedEvent {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            } => self.send_event(PlayerEvent::SessionClientChanged {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            }),

            PlayerCommand::EmitSessionConnectedEvent {
                connection_id,
                user_name,
            } => self.send_event(PlayerEvent::SessionConnected {
                connection_id,
                user_name,
            }),

            PlayerCommand::EmitSessionDisconnectedEvent {
                connection_id,
                user_name,
            } => self.send_event(PlayerEvent::SessionDisconnected {
                connection_id,
                user_name,
            }),

            PlayerCommand::SetAutoNormaliseAsAlbum(setting) => {
                self.auto_normalise_as_album = setting
            }

            PlayerCommand::SetSound {
                bitrate,
                normalisation,
            } => self.handle_command_set_sound(bitrate, normalisation),

            PlayerCommand::SetEpisodeSpeed(percent) => {
                self.episode_speed = percent.clamp(MIN_SPEED, MAX_SPEED);
                self.renew_nominal_start_time();
            }

            PlayerCommand::EmitFilterExplicitContentChangedEvent(filter) => {
                self.send_event(PlayerEvent::FilterExplicitContentChanged { filter });

                if filter {
                    if let PlayerState::Playing {
                        ref track_id,
                        play_request_id,
                        is_explicit,
                        ..
                    }
                    | PlayerState::Paused {
                        ref track_id,
                        play_request_id,
                        is_explicit,
                        ..
                    } = self.state
                    {
                        let track_id = track_id.clone();

                        if is_explicit {
                            warn!(
                                "Currently loaded track is explicit, which client setting forbids -- skipping to next track."
                            );
                            self.send_event(PlayerEvent::EndOfTrack {
                                track_id,
                                play_request_id,
                            })
                        }
                    }
                }
            }
        };

        Ok(())
    }

    fn send_event(&mut self, event: PlayerEvent) {
        self.event_senders
            .retain(|sender| sender.send(event.clone()).is_ok());
    }

    fn opener(&self) -> Opener {
        Opener {
            loader: PlayerTrackLoader {
                session: self.session.clone(),
                config: self.config.clone(),
                local_file_lookup: self.local_file_lookup.clone(),
            },
            load_handles: self.load_handles.clone(),
        }
    }

    fn load_track(&self, spotify_uri: SpotifyUri, position_ms: u32) -> Loader {
        self.opener().load(spotify_uri, position_ms)
    }

    fn preload_data_before_playback(&mut self) -> PlayerResult {
        if let PlayerState::Playing {
            bytes_per_second,
            ref mut stream_loader_controller,
            ..
        } = self.state
        {
            let read_ahead_during_playback = AudioFetchParams::get().read_ahead_during_playback;
            // Request our read ahead range
            let request_data_length =
                (read_ahead_during_playback.as_secs_f32() * bytes_per_second as f32) as usize;

            // Request the part we want to wait for blocking. This effectively means we wait for the previous request to partially complete.
            let wait_for_data_length =
                (read_ahead_during_playback.as_secs_f32() * bytes_per_second as f32) as usize;

            stream_loader_controller.fetch_next_and_wait(request_data_length, wait_for_data_length)
        } else {
            Ok(())
        }
    }
}

impl Drop for PlayerInternal {
    fn drop(&mut self) {
        debug!("drop PlayerInternal[{}]", self.player_id);

        // Nobody waits any more for what is on its way, so the threads end.
        self.state = PlayerState::Stopped;
        self.ahead = Ahead::new(Instant::now());

        let handles: Vec<thread::JoinHandle<()>> = {
            // waiting for the thread while holding the mutex would result in a deadlock
            let mut load_handles = self.load_handles.lock().expect(LOAD_HANDLES_POISON_MSG);

            load_handles
                .drain()
                .map(|(_thread_id, handle)| handle)
                .collect()
        };

        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl fmt::Debug for PlayerCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerCommand::Load {
                track_id,
                play,
                position_ms,
                ..
            } => f
                .debug_tuple("Load")
                .field(&track_id)
                .field(&play)
                .field(&position_ms)
                .finish(),
            PlayerCommand::Preload { track_id } => {
                f.debug_tuple("Preload").field(&track_id).finish()
            }
            PlayerCommand::PreloadAhead(tracks) => {
                f.debug_tuple("PreloadAhead").field(&tracks.len()).finish()
            }
            PlayerCommand::SetAhead(limits) => {
                f.debug_tuple("SetAhead").field(&limits.minutes).finish()
            }
            PlayerCommand::Play => f.debug_tuple("Play").finish(),
            PlayerCommand::Pause => f.debug_tuple("Pause").finish(),
            PlayerCommand::Stop => f.debug_tuple("Stop").finish(),
            PlayerCommand::Seek(position) => f.debug_tuple("Seek").field(&position).finish(),
            PlayerCommand::SetSession(_) => f.debug_tuple("SetSession").finish(),
            PlayerCommand::AddEventSender(_) => f.debug_tuple("AddEventSender").finish(),
            PlayerCommand::SetSinkEventCallback(_) => {
                f.debug_tuple("SetSinkEventCallback").finish()
            }
            PlayerCommand::EmitVolumeChangedEvent(volume) => f
                .debug_tuple("EmitVolumeChangedEvent")
                .field(&volume)
                .finish(),
            PlayerCommand::SetAutoNormaliseAsAlbum(setting) => f
                .debug_tuple("SetAutoNormaliseAsAlbum")
                .field(&setting)
                .finish(),
            PlayerCommand::SetSound {
                bitrate,
                normalisation,
            } => f
                .debug_tuple("SetSound")
                .field(&bitrate)
                .field(&normalisation)
                .finish(),
            PlayerCommand::SetEpisodeSpeed(percent) => {
                f.debug_tuple("SetEpisodeSpeed").field(&percent).finish()
            }
            PlayerCommand::EmitFilterExplicitContentChangedEvent(filter) => f
                .debug_tuple("EmitFilterExplicitContentChangedEvent")
                .field(&filter)
                .finish(),
            PlayerCommand::EmitSessionConnectedEvent {
                connection_id,
                user_name,
            } => f
                .debug_tuple("EmitSessionConnectedEvent")
                .field(&connection_id)
                .field(&user_name)
                .finish(),
            PlayerCommand::EmitSessionDisconnectedEvent {
                connection_id,
                user_name,
            } => f
                .debug_tuple("EmitSessionDisconnectedEvent")
                .field(&connection_id)
                .field(&user_name)
                .finish(),
            PlayerCommand::EmitSessionClientChangedEvent {
                client_id,
                client_name,
                client_brand_name,
                client_model_name,
            } => f
                .debug_tuple("EmitSessionClientChangedEvent")
                .field(&client_id)
                .field(&client_name)
                .field(&client_brand_name)
                .field(&client_model_name)
                .finish(),
            PlayerCommand::EmitShuffleChangedEvent(shuffle) => f
                .debug_tuple("EmitShuffleChangedEvent")
                .field(&shuffle)
                .finish(),
            PlayerCommand::EmitRepeatChangedEvent { context, track } => f
                .debug_tuple("EmitRepeatChangedEvent")
                .field(&context)
                .field(&track)
                .finish(),
            PlayerCommand::EmitAutoPlayChangedEvent(auto_play) => f
                .debug_tuple("EmitAutoPlayChangedEvent")
                .field(&auto_play)
                .finish(),
        }
    }
}

impl fmt::Debug for PlayerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use PlayerState::*;
        match self {
            Stopped => f.debug_struct("Stopped").finish(),
            Loading {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Loading")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Paused {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Paused")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Playing {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("Playing")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            EndOfTrack {
                track_id,
                play_request_id,
                ..
            } => f
                .debug_struct("EndOfTrack")
                .field("track_id", &track_id)
                .field("play_request_id", &play_request_id)
                .finish(),
            Invalid => f.debug_struct("Invalid").finish(),
        }
    }
}

struct Subfile<T: Read + Seek> {
    stream: T,
    offset: u64,
    length: u64,
}

impl<T: Read + Seek> Subfile<T> {
    pub fn new(mut stream: T, offset: u64, length: u64) -> Result<Subfile<T>, io::Error> {
        let target = SeekFrom::Start(offset);
        stream.seek(target)?;

        Ok(Subfile {
            stream,
            offset,
            length,
        })
    }
}

impl<T: Read + Seek> Read for Subfile<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buf)
    }
}

impl<T: Read + Seek> Seek for Subfile<T> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let pos = match pos {
            SeekFrom::Start(offset) => SeekFrom::Start(offset + self.offset),
            SeekFrom::End(offset) => {
                if (self.length as i64 - offset) < self.offset as i64 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "newpos would be < self.offset",
                    ));
                }
                pos
            }
            _ => pos,
        };

        let newpos = self.stream.seek(pos)?;
        Ok(newpos - self.offset)
    }
}

impl<R> MediaSource for Subfile<R>
where
    R: Read + Seek + Send + Sync,
{
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NUM_CHANNELS, SAMPLE_RATE, audio_backend::SinkResult, decoder::DecoderResult,
        mixer::NoOpVolume,
    };
    use librespot_core::SessionConfig;

    const PACKET: usize = 1024;
    const FRAMES_A_MS: f64 = SAMPLE_RATE as f64 / 1000.0;

    /// A tone of 220 Hz.
    struct Tone {
        frame: usize,
        frames: usize,
        loud: f64,
    }

    impl AudioDecoder for Tone {
        fn seek(&mut self, position_ms: u32) -> DecoderResult<u32> {
            self.frame = (f64::from(position_ms) * FRAMES_A_MS) as usize;
            Ok(position_ms)
        }

        fn next_packet(&mut self) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket)>> {
            if self.frame >= self.frames {
                return Ok(None);
            }
            let position = AudioPacketPosition {
                position_ms: (self.frame as f64 / FRAMES_A_MS) as u32,
                skipped: false,
            };
            let mut samples = Vec::new();
            for frame in self.frame..self.frame + PACKET {
                let turn = frame as f64 * 220.0 / f64::from(SAMPLE_RATE);
                let sample = (turn * std::f64::consts::TAU).sin() * self.loud;
                samples.extend([sample; NUM_CHANNELS as usize]);
            }
            self.frame += PACKET;
            Ok(Some((position, AudioPacket::Samples(samples))))
        }
    }

    struct Tape(Arc<Mutex<Vec<f64>>>);

    impl Sink for Tape {
        fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
            let mut tape = self.0.lock().unwrap();
            tape.extend_from_slice(packet.samples().unwrap());
            Ok(())
        }
    }

    fn song(track_id: &SpotifyUri, seconds: usize, gain_db: f64) -> PlayerLoadedTrackData {
        PlayerLoadedTrackData {
            decoder: Box::new(Tone {
                frame: 0,
                frames: seconds * SAMPLE_RATE as usize,
                loud: 0.2,
            }),
            normalisation_data: NormalisationData {
                track_gain_db: gain_db,
                ..Default::default()
            },
            stream_loader_controller: StreamLoaderController::from_local_file(1),
            audio_item: made_up(track_id.clone()),
            bytes_per_second: 0,
            duration_ms: seconds as u32 * 1000,
            stream_position_ms: 0,
            is_explicit: false,
        }
    }

    /// A player with the real loop, a made-up sound and a session that `proxy` cuts off.
    fn bench(
        tape: &Arc<Mutex<Vec<f64>>>,
        proxy: Option<&str>,
    ) -> (
        PlayerInternal,
        mpsc::UnboundedSender<PlayerCommand>,
        mpsc::UnboundedReceiver<PlayerEvent>,
    ) {
        let (commands, rx) = mpsc::unbounded_channel();
        let (events, told) = mpsc::unbounded_channel();
        let config = PlayerConfig::default();
        let session = SessionConfig {
            proxy: proxy.map(|url| url.parse().unwrap()),
            ..Default::default()
        };
        let player = PlayerInternal {
            session: Session::new(session, None),
            commands: rx,
            load_handles: Default::default(),
            state: PlayerState::Stopped,
            ahead: Ahead::new(Instant::now()),
            next: None,
            torn: (0, 0),
            look: None,
            songs: Default::default(),
            sink: Box::new(Tape(tape.clone())),
            sink_status: SinkStatus::Closed,
            sink_event_callback: None,
            volume_getter: Box::new(NoOpVolume),
            event_senders: vec![events],
            converter: Converter::new(config.ditherer),
            normalisation_peaks: [0.0; 2],
            normalisation_integrators: [0.0; 2],
            normalisation_channel: 0,
            normalisation_knee_factor: 1.0 / (8.0 * config.normalisation_knee_db),
            config,
            auto_normalise_as_album: false,
            gain: 1.0,
            episode_speed: 100,
            stretch: Stretch::default(),
            player_id: 0,
            play_request_id_generator: SeqGenerator::new(0),
            last_progress_update: Instant::now(),
            local_file_lookup: Arc::new(create_local_file_lookup(&[])),
        };
        (player, commands, told)
    }

    /// Plays to the end with the real loop. `at` commands come once so many seconds were heard.
    fn play(
        uri: &str,
        seconds: usize,
        gain_db: f64,
        mut at: Vec<(f64, PlayerCommand)>,
    ) -> (Vec<f64>, Vec<PlayerEvent>) {
        let track_id = SpotifyUri::from_uri(uri).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _here = runtime.enter();
        let tape = Arc::new(Mutex::new(Vec::new()));
        let (mut player, commands, mut told) = bench(&tape, None);
        while at.first().is_some_and(|(when, _)| *when == 0.0) {
            player.handle_command(at.remove(0).1).unwrap();
        }
        let song = song(&track_id, seconds, gain_db);
        player.start_playback(track_id, 1, song, true);

        // the loop only comes back when it is over, so the sink sends the commands
        struct Script {
            tape: Tape,
            at: Vec<(f64, PlayerCommand)>,
            commands: mpsc::UnboundedSender<PlayerCommand>,
        }
        impl Sink for Script {
            fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
                self.tape.write(packet, converter)?;
                let heard = seconds_of(&self.tape.0.lock().unwrap());
                while self.at.first().is_some_and(|(when, _)| *when <= heard) {
                    let _ = self.commands.send(self.at.remove(0).1);
                }
                Ok(())
            }
        }
        player.sink = Box::new(Script {
            tape: Tape(tape.clone()),
            at,
            commands,
        });
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut player).await;
        });
        let heard = tape.lock().unwrap().clone();
        let mut events = Vec::new();
        while let Ok(event) = told.try_recv() {
            events.push(event);
        }
        (heard, events)
    }

    fn seconds_of(samples: &[f64]) -> f64 {
        samples.len() as f64 / f64::from(SAMPLES_PER_SECOND)
    }

    fn hertz(samples: &[f64]) -> f64 {
        let left: Vec<f64> = samples.iter().step_by(2).copied().collect();
        let ups = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
        ups.count() as f64 / seconds_of(samples)
    }

    fn loudest(samples: &[f64]) -> f64 {
        samples.iter().fold(0.0, |most, s| s.abs().max(most))
    }

    const SONG: &str = "spotify:track:0000000000000000000001";
    const EPISODE: &str = "spotify:episode:0000000000000000000001";

    #[test]
    fn an_episode_plays_faster_and_ends_as_always() {
        let speed = |percent| vec![(0.0, PlayerCommand::SetEpisodeSpeed(percent))];
        for (uri, percent, wanted) in [
            (EPISODE, 150, 20.0),
            (EPISODE, 80, 37.5),
            (EPISODE, 100, 30.0),
            (SONG, 200, 30.0),
        ] {
            let (heard, events) = play(uri, 30, 0.0, speed(percent));
            let seconds = seconds_of(&heard);
            assert!((seconds - wanted).abs() < 0.1, "{percent}: {seconds}");
            assert!((hertz(&heard) - 220.0).abs() < 4.0, "{}", hertz(&heard));
            let ends = events
                .iter()
                .filter(|e| matches!(e, PlayerEvent::EndOfTrack { .. }));
            assert_eq!(ends.count(), 1);
            let corrected = |e: &PlayerEvent| matches!(e, PlayerEvent::PositionCorrection { .. });
            assert!(!events.iter().any(corrected), "the time was right");
        }
    }

    #[test]
    fn the_speed_changes_while_it_plays_and_a_jump_lands_in_the_episode() {
        let at = vec![
            (5.0, PlayerCommand::SetEpisodeSpeed(200)),
            (10.0, PlayerCommand::Seek(50_000)),
            (13.0, PlayerCommand::SetEpisodeSpeed(100)),
        ];
        let (heard, events) = play(EPISODE, 60, 0.0, at);
        // 5 s, then 5 s twice as fast, from 50 s on 3 s twice as fast, and 4 s
        assert!(
            (seconds_of(&heard) - 17.0).abs() < 0.3,
            "{}",
            seconds_of(&heard)
        );
        let seeked = |e: &PlayerEvent| {
            matches!(
                e,
                PlayerEvent::Seeked {
                    position_ms: 50_000,
                    ..
                }
            )
        };
        assert!(events.iter().any(seeked));
    }

    #[test]
    fn a_loud_song_gets_quieter_at_once_and_without_a_click() {
        let sound = |normalisation| PlayerCommand::SetSound {
            bitrate: Bitrate::Bitrate160,
            normalisation,
        };
        let at = vec![(3.0, sound(true)), (6.0, sound(false))];
        let (heard, _) = play(SONG, 9, -6.0, at);
        let part = |from: f64, to: f64| {
            let at = |s: f64| (s * f64::from(SAMPLES_PER_SECOND)) as usize / 2 * 2;
            &heard[at(from)..at(to)]
        };
        assert!((loudest(part(1.0, 2.9)) - 0.2).abs() < 0.001);
        assert!((loudest(part(3.3, 5.9)) - 0.2 * db_to_ratio(-6.0)).abs() < 0.002);
        assert!((loudest(part(6.3, 8.9)) - 0.2).abs() < 0.001);
        let left: Vec<f64> = heard.iter().step_by(2).copied().collect();
        let steepest = left
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f64::max);
        assert!(steepest < 0.2 * std::f64::consts::TAU * 220.0 / f64::from(SAMPLE_RATE) * 1.05);
    }

    fn made_up(of: SpotifyUri) -> AudioItem {
        AudioItem {
            uri: of.to_uri().unwrap(),
            track_id: of,
            files: Default::default(),
            name: "Song".into(),
            covers: Vec::new(),
            language: Vec::new(),
            duration_ms: 1000,
            is_explicit: false,
            availability: Ok(()),
            alternatives: None,
            unique_fields: UniqueFields::Local {
                artists: None,
                album: None,
                album_artists: None,
                number: None,
                disc_number: None,
                path: Default::default(),
            },
        }
    }

    #[test]
    fn a_song_keeps_the_uri_it_was_asked_by() {
        let uri = |end: char| SpotifyUri::from_uri(&format!("spotify:track:{end:0>22}")).unwrap();
        for played in ['1', '2'] {
            let told = as_asked(made_up(uri(played)), uri('1'));
            assert_eq!(told.uri, uri('1').to_uri().unwrap());
            assert_eq!(told.track_id, uri('1'));
            assert_eq!((told.name.as_str(), told.duration_ms), ("Song", 1000));
        }
    }

    fn uri(end: usize) -> SpotifyUri {
        SpotifyUri::from_uri(&format!("spotify:track:{end:0>22}")).unwrap()
    }

    fn run(runtime: &tokio::runtime::Runtime, player: &mut PlayerInternal, ms: u64) {
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_millis(ms), player).await;
        });
    }

    fn all(told: &mut mpsc::UnboundedReceiver<PlayerEvent>) -> Vec<PlayerEvent> {
        std::iter::from_fn(|| told.try_recv().ok()).collect()
    }

    fn unavailable(e: &PlayerEvent) -> bool {
        matches!(
            e,
            PlayerEvent::Unavailable { .. } | PlayerEvent::EndOfTrack { .. }
        )
    }

    /// Accepts and never says a word, as a network that went away.
    fn silence() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || listener.incoming().collect::<Vec<_>>());
        url
    }

    /// Before, the player told that the song was unavailable: the queue ran through to its
    /// end, and every song in it was marked.
    #[test]
    fn a_song_that_is_only_late_is_asked_for_again_and_a_loaded_one_plays_at_once() {
        for proxy in ["http://127.0.0.1:9".to_string(), silence()] {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let here = runtime.enter();
            let tape = Arc::new(Mutex::new(Vec::new()));
            let (mut player, commands, mut told) = bench(&tape, Some(&proxy));
            player.ahead.want(vec![uri(2), uri(3)], Instant::now());
            player.ahead.keep(uri(4), song(&uri(4), 2, 0.0));
            player.handle_command_preload(uri(5));
            player.handle_command_load(uri(1), None, true, 0).unwrap();
            run(&runtime, &mut player, 3500);
            let events = all(&mut told);
            assert!(!events.iter().any(unavailable), "{events:?}");
            let awaited = player.songs.lock().unwrap().awaited.clone().unwrap();
            assert!(awaited.uri == uri(1) && awaited.play);
            assert!(awaited.since.elapsed() >= Duration::from_secs(3));

            let _ = commands.send(PlayerCommand::Load {
                track_id: uri(4),
                play: true,
                position_ms: 1000,
            });
            run(&runtime, &mut player, 300);
            assert!((seconds_of(&tape.lock().unwrap()) - 1.0).abs() < 0.1);
            let ended = |e: &PlayerEvent| matches!(e, PlayerEvent::EndOfTrack { .. });
            assert!(all(&mut told).iter().any(ended));
            // Requests that hang do not hold up the end of the player.
            let begin = Instant::now();
            drop(player);
            assert!(begin.elapsed() < Duration::from_secs(2));
            drop(here);
        }
    }

    /// Plays for a second; then the rest does not come.
    struct Torn(Tone);

    impl AudioDecoder for Torn {
        fn seek(&mut self, position_ms: u32) -> DecoderResult<u32> {
            self.0.seek(position_ms)
        }

        fn next_packet(&mut self) -> DecoderResult<Option<(AudioPacketPosition, AudioPacket)>> {
            if self.0.frame > SAMPLE_RATE as usize {
                let late = "the bytes did not come".to_string();
                return Err(crate::decoder::DecoderError::SymphoniaDecoder(late));
            }
            self.0.next_packet()
        }
    }

    /// Before, this was the end of the song, and the player was stuck in it.
    #[test]
    fn a_song_that_breaks_off_goes_on_there_later() {
        let (done, is_done) = std::sync::mpsc::channel();
        thread::spawn(move || {
            break_off();
            let _ = done.send(());
        });
        let done = is_done.recv_timeout(Duration::from_secs(60));
        done.expect("it goes on");
    }

    fn break_off() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _here = runtime.enter();
        let tape = Arc::new(Mutex::new(Vec::new()));
        let (mut player, _commands, mut told) = bench(&tape, Some("http://127.0.0.1:9"));
        let mut torn = song(&uri(1), 60, 0.0);
        torn.decoder = Box::new(Torn(Tone {
            frame: 0,
            frames: usize::MAX,
            loud: 0.2,
        }));
        torn.stream_loader_controller = StreamLoaderController::without_data(1000);
        player.start_playback(uri(1), 1, torn, true);
        run(&runtime, &mut player, 1500);
        assert!(!all(&mut told).iter().any(unavailable));
        let awaited = player.songs.lock().unwrap().awaited.clone().unwrap();
        assert!(awaited.uri == uri(1) && awaited.play);
        assert!(awaited.position_ms.abs_diff(1000) < 50);
        // The reader waited for the bytes before it gave up, and nothing sounded.
        assert!(awaited.since.elapsed() >= AudioFetchParams::get().download_timeout);
    }

    #[test]
    fn what_was_played_is_kept_for_the_way_back() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _here = runtime.enter();
        let tape = Arc::new(Mutex::new(Vec::new()));
        let (mut player, _commands, _told) = bench(&tape, Some("http://127.0.0.1:9"));
        player.start_playback(uri(1), 1, song(&uri(1), 5, 0.0), false);
        player.ahead.keep(uri(2), song(&uri(2), 5, 0.0));
        player.handle_command_load(uri(2), None, false, 0).unwrap();
        let songs = player.songs.lock().unwrap().clone();
        assert!(songs.playing.is_some_and(|s| s.uri == uri(2)));
        assert_eq!(songs.behind.len(), 1);
        player.handle_command_load(uri(1), None, false, 0).unwrap();
        assert!(
            matches!(player.state, PlayerState::Paused { ref track_id, .. } if *track_id == uri(1))
        );
    }

    #[test]
    fn only_a_real_no_is_a_no() {
        let status = |code: u16| AudioFileError::StatusCode(code.try_into().unwrap()).into();
        for (e, wanted) in [
            (Error::unavailable("no network"), Missing::NoAnswer),
            (Error::deadline_exceeded("late"), Missing::NoAnswer),
            (Error::unknown("?"), Missing::NoAnswer),
            (Error::resource_exhausted("too many"), Missing::NoAnswer),
            (AudioKeyError::Timeout.into(), Missing::NoAnswer),
            (status(503), Missing::NoAnswer),
            (status(404), Missing::NotThere),
            (Error::not_found("no such song"), Missing::NotThere),
            (
                Error::unavailable(MetadataError::ExplicitContentFiltered),
                Missing::NotThere,
            ),
        ] {
            assert_eq!(missing(&e), wanted, "{e:?}");
        }
    }
}
