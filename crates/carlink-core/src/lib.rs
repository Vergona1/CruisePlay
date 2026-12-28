//! Shared contract of the carlink workspace.
//!
//! Every other crate depends on this one and on nothing else it does not need,
//! so that crates built in parallel fit together and `carlinkd` can wire them:
//!
//! * [`config`]: the single TOML configuration file, with defaults for every knob.
//! * [`secret`]: a wrapper for API keys and tokens that never prints its value.
//! * [`error`]: error types shared across crate boundaries.
//! * [`time`]: timestamps that work before the clock is set.
//! * [`vehicle`]: [`VehicleState`] with per-field source and timestamp, and its bus.
//! * [`media`]: video and PCM audio types exchanged between capture, encoder and session.
//! * [`input`]: touch, button, knob and voice-button events coming from the car.
//! * [`nav`], [`apps`]: destinations, places, music, video, calls and app identifiers.
//! * [`contact_photo`]: the address of a contact's photo.
//! * [`music`]: what the music player can do beyond playing.
//! * [`google`]: what of the owner's Google account is closed to everybody in the truck.
//! * [`starlink`]: the state of the Starlink dish as the shell shows it.
//! * [`pedal`]: the throttle controller as the shell shows it, and its commands.
//! * [`services`]: the object-safe traits that decouple the crates.
//! * [`intro`]: the start intro, and the name it greets.
//! * [`ipc`]: daemon <-> shell messages (JSON lines on 127.0.0.1).
//! * [`event`]: the daemon-internal event bus.
//! * [`shutdown`]: cooperative shutdown signal.
//! * [`task`]: long-running tasks that survive a panic.
//! * [`transport`]: hand-off types between USB, iAP2 and the CarPlay session.
//! * [`fsutil`]: power-cut-safe file writes.
//!
//! The crate is platform neutral and has no I/O beyond reading the config and
//! secret files and the atomic file writer.

/// The product name: what the car, the phone and the UI title show.
pub const PRODUCT_NAME: &str = "CruisePlay";

/// The name in the start intro, and only there. It is plain text and may be another
/// one than [`PRODUCT_NAME`]; one that is too long is drawn smaller.
pub const SHOWN_NAME: &str = PRODUCT_NAME;

pub mod android;
pub mod apps;
pub mod config;
pub mod contact_photo;
pub mod error;
pub mod event;
pub mod fsutil;
pub mod google;
pub mod input;
pub mod intro;
pub mod ipc;
pub mod media;
pub mod music;
pub mod nav;
pub mod pair;
pub mod patience;
pub mod pedal;
pub mod pedal_lock;
pub mod pictures;
pub mod routine;
pub mod secret;
pub mod services;
pub mod shutdown;
pub mod starlink;
pub mod task;
pub mod time;
pub mod transport;
pub mod vehicle;
pub mod wifi;

pub use android::{AndroidPhase, AndroidStatus};
pub use apps::{
    AppId, AppInfo, AssistantPhase, AssistantSpend, AssistantUiState, CallKind, CallRecord,
    CallState, CallStatus, Contact, ContactsRead, DictationPhase, DictationState, HomeLayout,
    MediaSource, MusicItem, MusicKind, MusicPage, MusicSection, MusicTarget, NowPlaying,
    PhoneLists, PhoneNumber, PickUp, RepeatMode, SeekTo, SignInState, SpotifyAccount,
    SpotifyStatus, TextField, VideoItem, VideoStatus, VideoTarget, WaitingCall,
};
pub use config::Config;
pub use error::{CoreError, ServiceError, ServiceResult};
pub use event::{CoreEvent, EventBus, LinkPhase, LinkStatus, ToastLevel};
pub use input::{
    Button, ButtonEvent, CarCallCommand, CarHidMessage, InputEvent, KnobEvent, SiriAction,
    TouchContact, TouchEvent, TouchPhase, VoiceTrigger,
};
pub use intro::{GreetName, IntroStep};
pub use ipc::{ShellCommand, ShellEvent};
pub use media::{
    AudioFormat, AudioStreamKind, DisplayInfo, EncodedVideo, PcmChunk, PixelFormat, VideoFrame,
    VideoRequest,
};
pub use music::{
    DeviceKind, LyricLine, Lyrics, MusicAbilities, MusicDevice, MusicOrigin, MusicSearches,
    MusicSort, MusicStatus, PageRequest, PlayOptions, SleepLeft, SleepTimer, SoundSettings,
};
pub use nav::{
    Destination, DestinationSource, FuelQuery, GeoPoint, NavAction, NavApp, NavDelivery,
    NavOutcome, NavRequest, NavStatus, Place, PlaceQuery, PlaceSuggestion,
};
pub use pedal::{
    PedalAbilities, PedalAsked, PedalCommand, PedalControl, PedalFavourite, PedalFound, PedalLevel,
    PedalLevelWish, PedalLink, PedalMode, PedalProof, PedalSerial, PedalStatus, PedalUnit,
};
pub use pedal_lock::{
    LockAbility, LockHold, LockNote, LockPlace, LockStep, LockUnit, LockUnitState, MayWrite,
    PedalCurve, PedalLockCommand, PedalLockStatus, PedalPin, Shut, UnitLock,
};
pub use secret::Secret;
pub use services::{
    AppLauncher, AudioNode, LocalAudio, MusicPlayer, Navigator, SpeechAudio, SpeechCloseReason,
    SpeechControl, SpeechDirection, SpeechKind, SpeechRequest, SpeechStream, Telephony,
    VehicleDataSource, VideoPlayer,
};
pub use shutdown::{Shutdown, ShutdownHandle};
pub use starlink::{
    DishAim, DishAlert, DishContact, DishGraph, DishPoint, DishSignal, DishState, DishUpdate,
    SkyFrame, StarlinkHistory, StarlinkMap, StarlinkStatus,
};
pub use time::Stamp;
pub use transport::{BytePipe, CarPlayStartHint, HostReattach, NetLink};
pub use vehicle::{
    CarInfo, DataSource, FixQuality, Gear, GeoFix, Iap2VehicleStatus, MotionState, Sourced,
    VehicleBus, VehicleReading, VehicleSample, VehicleState,
};
