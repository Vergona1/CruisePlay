//! The car screen's connection: commands in, events out.
//!
//! A command must never hold up the next one of another kind, and a slow
//! player must not delay hanging up a call. So each kind of command has its
//! own queue, worked through in order, while searches and everything about
//! ending a call run on their own. Of the taps on apps and Home only the newest
//! counts, because Android can take a minute to start. Pings are answered at once.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use carlink_airplay::CarPlayHandle;
use carlink_apps::waydroid::AndroidHost;
use carlink_apps::{DestinationRouter, PairingManager, SpotifyAccounts};
use carlink_core::ipc::{
    CallCommand, DestinationInput, DictationCommand, IPC_VERSION, LineBuffer, MusicCommand,
    PairingCommand, SpotifyCommand, VideoCommand, decode_line, encode_line,
};
use carlink_core::nav::MapTurn;
use carlink_core::pedal::PedalCommand;
use carlink_core::routine::RoutineCommand;
use carlink_core::wifi::WifiCommand;
use carlink_core::{
    AppId, AppLauncher, CoreError, Destination, DestinationSource, EventBus, FuelQuery, IntroStep,
    MusicPlayer, MusicTarget, NavDelivery, NavOutcome, NavRequest, Navigator, ServiceError,
    ServiceResult, ShellCommand, ShellEvent, Shut, Shutdown, Telephony, ToastLevel, VideoPlayer,
    VoiceTrigger, contact_photo,
};
use carlink_pedal::Pedal;
use carlink_phone::{BluetoothPairing, Phones};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, Semaphore, broadcast, mpsc};

use crate::directions::Directions;
use crate::hub::{Hub, Snapshot};
use crate::lock::{PedalLock, people};
use crate::places::{Places, without_place};
use crate::settings::Settings;
use crate::watch::gate;
use crate::wifi::Wifi;

/// A shell that says nothing at first, or stops reading, is dropped.
const HELLO_WAIT: Duration = Duration::from_secs(5);
const WRITE_WAIT: Duration = Duration::from_secs(5);

/// Commands waiting in one queue, and searches running at once.
const QUEUE: usize = 16;

const RECENTS: usize = 50;
const RESULTS: usize = 20;

/// The name of the commands of the pedal lock.
pub const PEDAL_LOCK: &str = "pedal_lock";

/// Everything a command can reach.
pub struct Services {
    pub hub: Arc<Hub>,
    pub events: EventBus,
    pub settings: Arc<Settings>,
    /// Asks for a new settings summary.
    pub refresh: Arc<Notify>,
    pub triggers: mpsc::Sender<VoiceTrigger>,
    pub navigator: Arc<dyn Navigator>,
    pub music: Arc<dyn MusicPlayer>,
    pub video: Arc<dyn VideoPlayer>,
    pub launcher: Arc<dyn AppLauncher>,
    pub telephony: Arc<dyn Telephony>,
    /// What is stored of each phone, with the photos of the contacts.
    pub phones: Arc<Phones>,
    pub carplay: CarPlayHandle,
    pub router: DestinationRouter,
    pub pairing: PairingManager,
    pub bluetooth: BluetoothPairing,
    pub spotify: SpotifyAccounts,
    /// Hears of the colours the owner chose.
    pub android: Arc<dyn AndroidHost>,
    pub wifi: Wifi,
    pub pedal: Pedal,
    pub places: Arc<Places>,
    pub directions: Arc<Directions>,
    /// Told when the owner has removed something that has good copies.
    pub removed: Arc<Notify>,
    pub lock: Arc<PedalLock>,
}

/// The page with the keypad goes with the connection: nobody waits for the pedal then.
struct Page(Arc<PedalLock>);

impl Drop for Page {
    fn drop(&mut self) {
        self.0.stop_trying();
    }
}

/// Opens the listener. Only a loopback address is accepted: the protocol has
/// no password.
pub async fn bind(addr: &str) -> anyhow::Result<TcpListener> {
    let addr: SocketAddr = addr.parse()?;
    anyhow::ensure!(
        addr.ip().is_loopback(),
        "shell.ipc_addr must be a loopback address"
    );
    Ok(TcpListener::bind(addr).await?)
}

/// Serves shells until shutdown.
pub async fn serve(to: Arc<Services>, listener: TcpListener, mut shutdown: Shutdown) {
    loop {
        tokio::select! {
            () = shutdown.wait() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let (to, mut stop) = (to.clone(), shutdown.clone());
                    tokio::spawn(async move {
                        tokio::select! {
                            () = stop.wait() => {}
                            ended = connection(to, stream) => match ended {
                                Ok(()) => tracing::info!("the shell disconnected"),
                                Err(e) => tracing::warn!(error = %e, "shell connection closed"),
                            }
                        }
                    });
                }
                Err(e) => {
                    tracing::warn!(error = %e, "accepting a shell failed");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
}

async fn connection(to: Arc<Services>, stream: TcpStream) -> Result<(), CoreError> {
    let failed = |e: std::io::Error| CoreError::Ipc(e.to_string());
    stream.set_nodelay(true).map_err(failed)?;
    let (mut reader, mut writer) = stream.into_split();
    let mut lines = LineBuffer::new();
    let mut buf = vec![0_u8; 16 * 1024];

    // Hello first. Anything else, such as a web page trying its luck with an
    // HTTP request, is closed without an answer.
    let hello = tokio::time::timeout(HELLO_WAIT, async {
        loop {
            if let Some(line) = lines.next_line()? {
                return Ok::<_, CoreError>(line);
            }
            match reader.read(&mut buf).await.map_err(failed)? {
                0 => return Err(CoreError::Ipc("closed before Hello".into())),
                n => lines.push(&buf[..n]),
            }
        }
    })
    .await
    .map_err(|_| CoreError::Ipc("no Hello in time".into()))??;
    let Some(ShellCommand::Hello { version }) = decode_line(&hello)? else {
        return Err(CoreError::Ipc("the first message was not Hello".into()));
    };
    write(
        &mut writer,
        &ShellEvent::Hello {
            version: IPC_VERSION,
        },
    )
    .await?;
    if version != IPC_VERSION {
        return Err(CoreError::Ipc(format!(
            "the shell speaks protocol {version}, this daemon {IPC_VERSION}"
        )));
    }
    tracing::info!("the shell is connected");

    let (reply, replies) = mpsc::channel(64);
    let lanes = Lanes::start(&to, &reply);
    let _page = Page(to.lock.clone());
    let shut = to.lock.shut();
    let mut open = !shut.is_shut();
    if open {
        lanes.dispatch(ShellCommand::GetRecents).await;
    }
    let hub = to.hub.clone();
    let mut sender = tokio::spawn(send(hub, writer, replies, shut.clone()));
    loop {
        tokio::select! {
            () = shut.until(open) => {
                open = !open;
                if open {
                    lanes.dispatch(ShellCommand::GetRecents).await;
                }
            }
            ended = &mut sender => {
                return ended.unwrap_or_else(|e| Err(CoreError::Ipc(e.to_string())));
            }
            read = reader.read(&mut buf) => {
                let n = read.map_err(failed)?;
                if n == 0 {
                    sender.abort();
                    return Ok(());
                }
                lines.push(&buf[..n]);
                loop {
                    match lines.next_line() {
                        Ok(Some(line)) => match decode_line::<ShellCommand>(&line) {
                            Ok(Some(command)) => lanes.dispatch(command).await,
                            Ok(None) => {}
                            // The parser's text can quote what was typed.
                            Err(_) => tracing::warn!(bytes = line.len(), "ignored a malformed command"),
                        },
                        Ok(None) => break,
                        Err(e) => tracing::warn!(error = %e, "ignored a malformed line"),
                    }
                }
            }
        }
    }
}

/// Writes the state, then every change and every answer. While CruisePlay is shut only
/// what [`people::shown`] lets through, and the whole state again when it opens.
async fn send(
    hub: Arc<Hub>,
    mut writer: OwnedWriteHalf,
    mut replies: mpsc::Receiver<ShellEvent>,
    shut: Shut,
) -> Result<(), CoreError> {
    let mut closed = shut.is_shut();
    let mut changes = replay(&hub, &mut writer, None, closed).await?;
    loop {
        tokio::select! {
            biased;
            () = shut.until(!closed) => {
                closed = !closed;
                let over = ShellEvent::Intro(IntroStep::Off);
                changes = replay(&hub, &mut writer, Some(over), closed).await?;
            }
            reply = replies.recv() => match reply {
                Some(event) if closed => {
                    if let Some(event) = people::shown(&event) {
                        write(&mut writer, &event).await?;
                    }
                }
                Some(event) => write(&mut writer, &event).await?,
                None => return Ok(()),
            },
            change = changes.recv() => match change {
                Ok(event) if closed => {
                    if let Some(event) = people::shown(&event) {
                        write(&mut writer, &event).await?;
                    }
                }
                Ok(event) => write(&mut writer, &event).await?,
                Err(RecvError::Lagged(lost)) => {
                    tracing::warn!(lost, "the shell is behind; sending the whole state");
                    // The intro may have ended there long ago, or missed its start: as in
                    // `intro.rs`, one that lost something is over.
                    let over = ShellEvent::Intro(IntroStep::Off);
                    changes = replay(&hub, &mut writer, Some(over), closed).await?;
                }
                Err(RecvError::Closed) => return Ok(()),
            },
        }
    }
}

/// Writes the whole state, with `intro` in place of what it says about the intro.
async fn replay(
    hub: &Hub,
    writer: &mut OwnedWriteHalf,
    intro: Option<ShellEvent>,
    closed: bool,
) -> Result<broadcast::Receiver<Arc<ShellEvent>>, CoreError> {
    let (mut state, changes) = hub.attach();
    if let Some(intro) = intro {
        state.retain(|event| !matches!(event, ShellEvent::Intro(_)));
        state.insert(0, intro);
    }
    if closed {
        state = people::state(&state);
    }
    for event in &state {
        write(writer, event).await?;
    }
    Ok(changes)
}

async fn write(writer: &mut OwnedWriteHalf, event: &ShellEvent) -> Result<(), CoreError> {
    let blank = without_place(event);
    let event = blank.as_ref().unwrap_or(event);
    let line = match encode_line(event) {
        Ok(line) => line,
        Err(e) => {
            // One answer that is too long must not cost the connection.
            tracing::warn!(error = %e, "event not sent");
            return Ok(());
        }
    };
    match tokio::time::timeout(WRITE_WAIT, writer.write_all(line.as_bytes())).await {
        Ok(done) => done.map_err(|e| CoreError::Ipc(e.to_string())),
        Err(_) => Err(CoreError::Ipc("the shell stopped reading".into())),
    }
}

/// Which queue a command waits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    /// Done on the spot.
    Now,
    /// Runs beside everything else.
    Free,
    Music,
    Video,
    Phone,
    /// The pedal unit: the last of several quick taps has to win.
    Pedal,
    /// Apps and Home: a newer tap replaces the one before.
    Front,
    /// Navigation and typing.
    Screen,
    Setup,
}

fn lane(command: &ShellCommand) -> Lane {
    use ShellCommand as C;
    match command {
        C::Hello { .. }
        | C::Ping
        | C::ScreenChanged { .. }
        | C::Assistant { .. }
        | C::Dictate { .. }
        | C::GetSettings
        | C::PedalLock(_)
        | C::Spotify(SpotifyCommand::GetStatus) => Lane::Now,
        C::Suggest { .. }
        | C::FindFuel { .. }
        | C::GetRecents
        // The CarPlay session takes one request at a time by itself.
        | C::SwitchScreenSize
        // Only passed on: the Wi-Fi has a queue of its own.
        | C::Wifi(_)
        | C::Music(
            MusicCommand::Search { .. }
            | MusicCommand::Browse { .. }
            | MusicCommand::Picture { .. }
            // It is for the song that plays now, and Spotify may take seconds: it must not
            // wait, nor hold up the next song. The player puts several taps in order.
            | MusicCommand::SetLiked { .. }
            // The same: they ask the service and change nothing of what plays.
            | MusicCommand::SetSaved { .. }
            | MusicCommand::AddToPlaylist { .. }
            | MusicCommand::RemoveFromPlaylist { .. }
            | MusicCommand::Lyrics { .. }
            | MusicCommand::Devices
            | MusicCommand::SetSleep { .. }
            | MusicCommand::SetSpeed { .. }
            | MusicCommand::ForgetSearch { .. },
        )
        | C::Video(VideoCommand::Search { .. })
        | C::Spotify(SpotifyCommand::SignIn { .. })
        | C::Call(
            CallCommand::FindContacts { .. }
            | CallCommand::ReadLists
            | CallCommand::Answer
            | CallCommand::HangUp
            | CallCommand::HangUpAll
            | CallCommand::RejectWaiting,
        ) => Lane::Free,
        // It must not wait behind a command that hangs, nor hold up the ones after it.
        C::RestartApp { app } if is_music(app) => Lane::Free,
        C::RestartAll => Lane::Free,
        // A page that hangs must not hold up anything else.
        C::AccountBack => Lane::Free,
        C::Music(_) => Lane::Music,
        C::Video(_) => Lane::Video,
        C::Call(_) => Lane::Phone,
        C::Pedal(_) => Lane::Pedal,
        C::Launch { .. } | C::RestartApp { .. } | C::GoHome => Lane::Front,
        C::Navigate { .. }
        | C::CancelNavigation
        | C::ResolveArrival { .. }
        | C::TurnMapWithCar
        | C::Routine(RoutineCommand::Go { .. })
        | C::TypeText { .. } => Lane::Screen,
        C::Routine(_)
        | C::Pairing(_) | C::SetSetting { .. } | C::Zoom { .. } => Lane::Setup,
    }
}

/// Spotify is no app of Android: the player is a part of this daemon.
fn is_music(app: &AppId) -> bool {
    matches!(app, AppId::Spotify | AppId::NowPlaying)
}

/// Whether nothing of this shall stay, in the good copies too.
fn removes(command: &ShellCommand) -> bool {
    type C = ShellCommand;
    matches!(
        command,
        C::Wifi(WifiCommand::Forget { .. })
            | C::Pairing(PairingCommand::ForgetBluetoothDevice { .. })
            | C::Routine(RoutineCommand::Delete { .. } | RoutineCommand::DeleteAll)
            | C::Pedal(PedalCommand::Remove { .. })
    )
}

/// Whether a command of another queue brings up an app itself, so that a launch
/// still under way is no longer wanted.
fn replaces_launch(command: &ShellCommand) -> bool {
    match command {
        ShellCommand::Navigate { action, .. } => *action != carlink_core::NavAction::Save,
        ShellCommand::ResolveArrival { accept, .. } => *accept,
        ShellCommand::Routine(RoutineCommand::Go { .. }) => true,
        ShellCommand::Video(VideoCommand::Play { .. }) => true,
        _ => false,
    }
}

/// What the driver reads before the reason when the command `name` failed.
fn trouble(name: &str) -> &'static str {
    match name {
        "launch" => "Could not open the app",
        "restart_app" | "restart_all" => "Could not restart",
        "turn_map_with_car" => "Could not turn the map",
        "zoom" => "Could not change the size of the apps",
        "switch_screen_size" => "Could not change the size",
        "account_back" => "Could not go back",
        "go_home" => "Could not go to the home screen",
        "suggest" => "Could not look up places",
        "cancel_navigation" => "Could not stop the navigation",
        "find_fuel" => "Could not find fuel stations",
        // The answer of `navigate` carries its own failure; what is left is the list.
        "navigate" | "get_recents" => "Could not load the last destinations",
        "resolve_arrival" | "routine.go" => "Could not start the navigation",
        "routine" => "Could not change the places",
        "type_text" => "Could not type the text",
        "music.search" => "Could not search for music",
        "music.play" | "music.resume" | "music.radio" => "Could not play the music",
        "music.queue" => "Could not add to the queue",
        "music.set_liked" | "music.set_saved" => "Could not change your library",
        "music.skip_to" | "music.remove_queued" | "music.move_queued" | "music.clear_queue" => {
            "Could not change what plays next"
        }
        "music.add_to_playlist" => "Could not add to the playlist",
        "music.remove_from_playlist" => "Could not change the playlist",
        "music.devices" => "Could not look for your devices",
        "music.play_on" => "Could not play there",
        "music.take_over" => "Could not take the music over",
        "music.set_sleep" => "Could not set the sleep timer",
        "music.set_speed" => "Could not change the speed",
        "music.forget_search" => "Could not forget the search",
        "video.search" => "Could not search for videos",
        "video.play" | "video.resume" => "Could not play the video",
        "call.dial" => "Could not place the call",
        "call.answer" => "Could not answer the call",
        "call.hang_up" | "call.hang_up_all" => "Could not end the call",
        "call.reject_waiting" => "Could not reject the call",
        "call.swap" => "Could not switch between the calls",
        "call.dtmf" => "Could not send the digits",
        "call.set_muted" => "Could not mute or unmute the call",
        "call.find_contacts" => "Could not search the contacts",
        "call.read_lists" => "Could not ask the phone",
        "pairing" => "Pairing did not work",
        "wifi" => "Could not change the Wi-Fi",
        "pedal" => "Could not change the pedal unit",
        "set_setting" => "Setting not saved",
        PEDAL_LOCK => "The pedal lock",
        music if music.starts_with("music.") => "Could not control the music",
        video if video.starts_with("video.") => "Could not control the video",
        _ => "That did not work",
    }
}

pub(crate) fn failure(command: &str, error: ServiceError) -> ShellEvent {
    ShellEvent::CommandFailed {
        command: command.to_owned(),
        error: error.context(trouble(command)),
    }
}

/// The name in `CommandFailed` and in the log; never what was typed.
fn name(command: &ShellCommand) -> &'static str {
    use ShellCommand as C;
    match command {
        C::Hello { .. } => "hello",
        C::Launch { .. } => "launch",
        C::RestartApp { .. } => "restart_app",
        C::RestartAll => "restart_all",
        C::TurnMapWithCar => "turn_map_with_car",
        C::GoHome => "go_home",
        C::Zoom { .. } => "zoom",
        C::SwitchScreenSize => "switch_screen_size",
        C::AccountBack => "account_back",
        C::ScreenChanged { .. } => "screen_changed",
        C::Suggest { .. } => "suggest",
        C::Navigate { .. } => "navigate",
        C::CancelNavigation => "cancel_navigation",
        C::FindFuel { .. } => "find_fuel",
        C::GetRecents => "get_recents",
        C::ResolveArrival { .. } => "resolve_arrival",
        C::TypeText { .. } => "type_text",
        C::Music(m) => match m {
            MusicCommand::Search { .. } => "music.search",
            MusicCommand::Play { .. } => "music.play",
            MusicCommand::Queue { .. } => "music.queue",
            MusicCommand::SkipTo { .. } => "music.skip_to",
            MusicCommand::RemoveQueued { .. } => "music.remove_queued",
            MusicCommand::MoveQueued { .. } => "music.move_queued",
            MusicCommand::ClearQueue => "music.clear_queue",
            MusicCommand::QueueAgain { .. } => "music.queue_again",
            MusicCommand::Pause => "music.pause",
            MusicCommand::Resume => "music.resume",
            MusicCommand::Next => "music.next",
            MusicCommand::Previous => "music.previous",
            MusicCommand::Seek { .. } => "music.seek",
            MusicCommand::SetVolume { .. } => "music.set_volume",
            MusicCommand::SetLiked { .. } => "music.set_liked",
            MusicCommand::SetSaved { .. } => "music.set_saved",
            MusicCommand::AddToPlaylist { .. } => "music.add_to_playlist",
            MusicCommand::RemoveFromPlaylist { .. } => "music.remove_from_playlist",
            MusicCommand::SetShuffle { .. } => "music.set_shuffle",
            MusicCommand::SetRepeat { .. } => "music.set_repeat",
            MusicCommand::Browse { .. } => "music.browse",
            MusicCommand::Lyrics { .. } => "music.lyrics",
            MusicCommand::Devices => "music.devices",
            MusicCommand::PlayOn { .. } => "music.play_on",
            MusicCommand::TakeOver => "music.take_over",
            MusicCommand::SetSleep { .. } => "music.set_sleep",
            MusicCommand::SetSpeed { .. } => "music.set_speed",
            MusicCommand::ForgetSearch { .. } => "music.forget_search",
            MusicCommand::Radio { .. } => "music.radio",
            MusicCommand::Picture { .. } => "music.picture",
        },
        C::Video(v) => match v {
            VideoCommand::Search { .. } => "video.search",
            VideoCommand::Play { .. } => "video.play",
            VideoCommand::Pause => "video.pause",
            VideoCommand::Resume => "video.resume",
            VideoCommand::SetMuted { .. } => "video.set_muted",
            VideoCommand::SetVolume { .. } => "video.set_volume",
            VideoCommand::Seek { .. } => "video.seek",
            VideoCommand::Next => "video.next",
            VideoCommand::Previous => "video.previous",
            VideoCommand::Back => "video.back",
            VideoCommand::LeaveField => "video.leave_field",
            VideoCommand::SetFullscreen { .. } => "video.set_fullscreen",
            VideoCommand::Close => "video.close",
        },
        C::Call(c) => match c {
            CallCommand::Dial { .. } => "call.dial",
            CallCommand::Answer => "call.answer",
            CallCommand::HangUp => "call.hang_up",
            CallCommand::RejectWaiting => "call.reject_waiting",
            CallCommand::Swap => "call.swap",
            CallCommand::HangUpAll => "call.hang_up_all",
            CallCommand::Dtmf { .. } => "call.dtmf",
            CallCommand::SetMuted { .. } => "call.set_muted",
            CallCommand::SetAudio { .. } => "call.set_audio",
            CallCommand::FindContacts { .. } => "call.find_contacts",
            CallCommand::ReadLists => "call.read_lists",
        },
        C::Spotify(SpotifyCommand::SignIn { .. }) => "spotify.sign_in",
        C::Spotify(SpotifyCommand::GetStatus) => "spotify.get_status",
        C::Pairing(_) => "pairing",
        C::Wifi(_) => "wifi",
        C::Pedal(_) => "pedal",
        C::Routine(RoutineCommand::Go { .. }) => "routine.go",
        C::Routine(_) => "routine",
        C::Assistant { .. } => "assistant",
        C::Dictate { .. } => "dictate",
        C::SetSetting { .. } => "set_setting",
        C::GetSettings => "get_settings",
        C::Ping => "ping",
        C::PedalLock(_) => PEDAL_LOCK,
    }
}

/// A command and the app that was in front when it came: typed text is meant for
/// that one, whatever a slow launch brings to the front meanwhile.
type Queued = (ShellCommand, AppId);

/// Works through the taps on apps and Home. A newer one ends the one before,
/// but the same tap again changes nothing: an impatient driver must not start
/// the wait for Android anew each time. `None` ends it without a successor.
async fn newest_tap(
    to: Arc<Services>,
    reply: mpsc::Sender<ShellEvent>,
    mut taps: mpsc::Receiver<Option<Queued>>,
) {
    let mut next = taps.recv().await;
    while let Some(tap) = next {
        let Some((command, front)) = tap else {
            next = taps.recv().await;
            continue;
        };
        let current = command.clone();
        let work = run(&to, command, &front, &reply);
        tokio::pin!(work);
        next = loop {
            tokio::select! {
                biased;
                Some(newer) = taps.recv() => {
                    if !matches!(&newer, Some((command, _)) if *command == current) {
                        break Some(newer);
                    }
                }
                () = &mut work => break taps.recv().await,
            }
        };
    }
}

/// Works through the music commands in their order. To start something can take seconds: a
/// newer choice does not wait for that. The player has got the first one by then, or it was
/// still being looked up and is forgotten.
async fn music_in_order(
    to: Arc<Services>,
    reply: mpsc::Sender<ShellEvent>,
    mut commands: mpsc::Receiver<Queued>,
) {
    let mut waiting = VecDeque::new();
    loop {
        let next = match waiting.pop_front() {
            Some(next) => Some(next),
            None => commands.recv().await,
        };
        let Some((command, front)) = next else {
            return;
        };
        let current = command.clone();
        let work = run(&to, command, &front, &reply);
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                () = &mut work => break,
                Some(newer) = commands.recv(), if waiting.len() < QUEUE => {
                    let ends = gives_way(&current, &newer.0);
                    waiting.push_back(newer);
                    if ends {
                        break;
                    }
                }
            }
        }
    }
}

/// Whether nobody waits any more for the start that runs once `newer` was wanted.
fn gives_way(runs: &ShellCommand, newer: &ShellCommand) -> bool {
    type M = MusicCommand;
    let (ShellCommand::Music(runs), ShellCommand::Music(newer)) = (runs, newer) else {
        return false;
    };
    let other_music = matches!(newer, M::Play { .. } | M::TakeOver | M::Radio { .. });
    match runs {
        M::Play { .. } | M::TakeOver | M::Radio { .. } => {
            other_music || matches!(newer, M::Pause | M::Next | M::Previous)
        }
        // The request is out, and the other device may still take the music.
        M::PlayOn { .. } => {
            other_music || matches!(newer, M::Pause | M::Next | M::Previous | M::PlayOn { .. })
        }
        // It only takes long when nothing is here yet: a skip has to wait for that.
        M::Resume => other_music || matches!(newer, M::Pause),
        _ => false,
    }
}

/// The newest navigation that waits or runs.
type LastRoute = Arc<Mutex<Option<ShellCommand>>>;

fn lock(last: &LastRoute) -> MutexGuard<'_, Option<ShellCommand>> {
    last.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `command` asks for the route that is on its way already: a second tap
/// must not send the link into the route again. The first request has the answer.
fn same_route(last: &LastRoute, command: &ShellCommand) -> bool {
    type C = ShellCommand;
    let mut last = lock(last);
    let same = matches!(
        (&*last, command),
        (
            Some(C::Navigate { input: i, app: a, action: t, .. }),
            C::Navigate { input, app, action, .. },
        ) if (i, a, t) == (input, app, action)
    );
    if !same {
        *last = matches!(command, C::Navigate { .. }).then(|| command.clone());
    }
    same
}

/// The queues of one connection. They end with it, after their last command.
struct Lanes {
    to: Arc<Services>,
    reply: mpsc::Sender<ShellEvent>,
    free: Arc<Semaphore>,
    music: mpsc::Sender<Queued>,
    video: mpsc::Sender<Queued>,
    phone: mpsc::Sender<Queued>,
    pedal: mpsc::Sender<Queued>,
    front: mpsc::Sender<Option<Queued>>,
    screen: mpsc::Sender<Queued>,
    route: LastRoute,
    setup: mpsc::Sender<Queued>,
}

impl Lanes {
    fn start(to: &Arc<Services>, reply: &mpsc::Sender<ShellEvent>) -> Self {
        let route = LastRoute::default();
        let queue = || {
            let (tx, mut rx) = mpsc::channel::<Queued>(QUEUE);
            let (to, reply, route) = (to.clone(), reply.clone(), route.clone());
            tokio::spawn(async move {
                while let Some((command, front)) = rx.recv().await {
                    let done = Some(command.clone());
                    run(&to, command, &front, &reply).await;
                    // A navigation is told apart by the number of its request.
                    lock(&route).take_if(|last| Some(&*last) == done.as_ref());
                }
            });
            tx
        };
        let (front, taps) = mpsc::channel(QUEUE);
        tokio::spawn(newest_tap(to.clone(), reply.clone(), taps));
        let (music, commands) = mpsc::channel(QUEUE);
        tokio::spawn(music_in_order(to.clone(), reply.clone(), commands));
        Self {
            to: to.clone(),
            reply: reply.clone(),
            free: Arc::new(Semaphore::new(QUEUE)),
            music,
            video: queue(),
            phone: queue(),
            pedal: queue(),
            front,
            screen: queue(),
            setup: queue(),
            route,
        }
    }

    async fn dispatch(&self, command: ShellCommand) {
        if self.to.lock.shut().is_shut() && !people::hears(&command) {
            tracing::debug!(command = name(&command), "not taken: the pedal is locked");
            return;
        }
        if let ShellCommand::PedalLock(command) = command {
            // Beside everything: no search that hangs may keep the pedal off.
            let (lock, reply) = (self.to.lock.clone(), self.reply.clone());
            tokio::spawn(async move {
                if let Err(error) = lock.perform(command).await {
                    let _ = reply.send(failure(PEDAL_LOCK, error)).await;
                }
            });
            return;
        }
        let front = self.to.hub.read(Snapshot::front);
        if replaces_launch(&command) {
            let _ = self.front.try_send(None);
        }
        let queue = match lane(&command) {
            Lane::Now => return at_once(&self.to, command, &self.reply).await,
            Lane::Free => {
                let what = name(&command);
                let Ok(permit) = self.free.clone().try_acquire_owned() else {
                    return self.busy(what).await;
                };
                let (to, reply) = (self.to.clone(), self.reply.clone());
                tokio::spawn(async move {
                    run(&to, command, &front, &reply).await;
                    drop(permit);
                });
                return;
            }
            Lane::Music => &self.music,
            Lane::Video => &self.video,
            Lane::Phone => &self.phone,
            Lane::Pedal => &self.pedal,
            Lane::Front => {
                let what = name(&command);
                if self.front.try_send(Some((command, front))).is_err() {
                    self.busy(what).await;
                }
                return;
            }
            Lane::Screen => {
                if same_route(&self.route, &command) {
                    tracing::info!("the same destination is on its way already");
                    return;
                }
                &self.screen
            }
            Lane::Setup => &self.setup,
        };
        if let Err(e) = queue.try_send((command, front)) {
            self.busy(name(&e.into_inner().0)).await;
        }
    }

    async fn busy(&self, command: &str) {
        tracing::warn!(command, "command dropped: too many are waiting");
        let failed = ShellEvent::CommandFailed {
            command: command.to_owned(),
            error: ServiceError::unavailable("still busy with the last tap"),
        };
        let _ = self.reply.send(failed).await;
    }
}

/// Commands that only pass something on.
async fn at_once(to: &Services, command: ShellCommand, reply: &mpsc::Sender<ShellEvent>) {
    let trigger = match command {
        ShellCommand::Ping => {
            let _ = reply.send(ShellEvent::Pong).await;
            return;
        }
        ShellCommand::ScreenChanged { app } => return to.hub.own_screen(app, &to.events),
        ShellCommand::GetSettings => {
            if let Some(settings) = to.hub.read(|s| s.settings.clone()) {
                let _ = reply.send(ShellEvent::Settings(settings)).await;
            }
            return to.refresh.notify_one();
        }
        ShellCommand::Spotify(SpotifyCommand::GetStatus) => {
            let _ = reply.send(ShellEvent::Spotify(to.spotify.status())).await;
            return;
        }
        ShellCommand::Assistant { start: true } => VoiceTrigger::Activate,
        ShellCommand::Dictate {
            op: DictationCommand::Start,
        } => VoiceTrigger::Dictate,
        ShellCommand::Dictate {
            op: DictationCommand::Stop,
        } => VoiceTrigger::DictateStop,
        ShellCommand::Assistant { start: false }
        | ShellCommand::Dictate {
            op: DictationCommand::Cancel,
        } => VoiceTrigger::Cancel,
        // A second Hello, and the commands of the other lanes.
        _ => return,
    };
    if to.triggers.try_send(trigger).is_err() {
        to.events
            .toast(ToastLevel::Warning, "The assistant is not ready");
    }
}

/// Runs one command and reports a failure that has no answer of its own.
async fn run(
    to: &Services,
    command: ShellCommand,
    front: &AppId,
    reply: &mpsc::Sender<ShellEvent>,
) {
    let what = name(&command);
    // It waited in a queue while the pedal was locked.
    if to.lock.shut().is_shut() {
        return;
    }
    let removes = removes(&command);
    let result = match command {
        // The answers of these carry the failure themselves.
        ShellCommand::Navigate {
            request_id,
            input,
            app,
            action,
        } => {
            let result = navigate(to, input, app, action).await;
            if let Err(e) = &result {
                tracing::warn!(error = %e, "navigation failed");
            }
            let _ = reply
                .send(ShellEvent::NavResult { request_id, result })
                .await;
            recents(to, reply).await
        }
        ShellCommand::Spotify(SpotifyCommand::SignIn { account }) => {
            if let Err(e) = to.spotify.sign_in(account).await {
                tracing::warn!(error = %e, "Spotify sign-in failed");
                to.events.toast(ToastLevel::Error, e.message());
            }
            Ok(())
        }
        command => perform(to, command, front, reply).await,
    };
    if removes && result.is_ok() {
        to.removed.notify_one();
    }
    if let Err(error) = result {
        tracing::warn!(command = what, error = %error, "command failed");
        let _ = reply.send(failure(what, error)).await;
    }
}

async fn perform(
    to: &Services,
    command: ShellCommand,
    front: &AppId,
    reply: &mpsc::Sender<ShellEvent>,
) -> ServiceResult<()> {
    let answer = match command {
        ShellCommand::Launch { app } => {
            if app.is_video() {
                gate(&to.hub, |g| g.1, "Video")?;
            }
            return to.launcher.launch(app).await;
        }
        ShellCommand::RestartApp { app } if is_music(&app) => return restart_music(to).await,
        ShellCommand::RestartApp { app } => {
            if app.is_video() {
                gate(&to.hub, |g| g.1, "Video")?;
            }
            return to.launcher.restart(app).await;
        }
        ShellCommand::RestartAll => {
            let music = restart_music(to).await;
            to.launcher.restart_all().await?;
            return match music {
                // Spotify is turned off, or plays on another device.
                Err(ServiceError::NotSupported(_)) => Ok(()),
                music => music,
            };
        }
        ShellCommand::TurnMapWithCar => {
            let text = match to.navigator.turn_map_with_car().await? {
                MapTurn::BackToCar => "The map follows the car. Still north up? Tap Fix",
                MapTurn::NorthUpOff => "Waze turns the map with the car",
            };
            // The map is in front, and over an app only a warning is shown.
            to.events.toast(ToastLevel::Warning, text);
            return Ok(());
        }
        ShellCommand::GoHome => return to.launcher.go_home().await,
        ShellCommand::AccountBack => {
            let account = |s: &Snapshot| s.front() == AppId::StarlinkAccount;
            let went = to.launcher.account_back().await?;
            // Home may have been tapped while the page took its time.
            if went || !to.hub.read(account) {
                return Ok(());
            }
            return to.launcher.launch(AppId::Starlink).await;
        }
        ShellCommand::Zoom { percent } => return zoom(to, percent, front).await,
        ShellCommand::SwitchScreenSize => return to.carplay.request_view_area().await,
        ShellCommand::Suggest {
            request_id,
            text,
            session,
        } => ShellEvent::Suggestions {
            request_id,
            items: to.navigator.suggest(&text, &session, None).await?,
        },
        ShellCommand::FindFuel { request_id } => ShellEvent::Places {
            request_id,
            items: to.navigator.find_fuel(FuelQuery::default()).await?,
        },
        ShellCommand::GetRecents => return recents(to, reply).await,
        ShellCommand::CancelNavigation => return to.navigator.cancel().await,
        ShellCommand::ResolveArrival { id, accept } => {
            to.hub.arrival_done(accept);
            let outcome = to.router.resolve_arrival(id, accept).await?;
            return match outcome.status {
                NavDelivery::Failed => Err(ServiceError::Backend(
                    outcome
                        .reason
                        .unwrap_or_else(|| "navigation did not start".into()),
                )),
                _ => recents(to, reply).await,
            };
        }
        ShellCommand::TypeText { text } => return type_text(to, &text, front).await,
        ShellCommand::Music(command) => return music(to, command, reply).await,
        ShellCommand::Video(command) => return video(to, command, reply).await,
        ShellCommand::Call(command) => return call(to, command, reply).await,
        ShellCommand::Pairing(command) => return pairing(to, command).await,
        ShellCommand::Wifi(command) => {
            // Only with the keyboard there is something new to type.
            let typed = matches!(&command, WifiCommand::Join { password, hidden, .. }
                if *hidden || password.is_some());
            let gate = if typed {
                gate(&to.hub, |g| g.0, "The keyboard")
            } else {
                Ok(())
            };
            let done = gate.and_then(|()| to.wifi.send(command));
            if done.is_err() {
                // The screen already shows what it asked for.
                let wifi = to.hub.read(|s| s.wifi.clone());
                to.hub.tell(ShellEvent::Wifi(wifi));
            }
            return done;
        }
        ShellCommand::Pedal(command) => {
            let typed = matches!(
                command,
                PedalCommand::Add { .. }
                    | PedalCommand::Rename { .. }
                    | PedalCommand::NameMode { name: Some(_), .. }
            );
            if typed {
                gate(&to.hub, |g| g.0, "The keyboard")?;
            }
            let done = crate::pedal::perform(&to.pedal, &to.settings, &to.lock, command).await;
            // The first unit switches `pedal.enabled` on.
            to.refresh.notify_one();
            return done;
        }
        ShellCommand::Routine(command) => {
            // The card asks for no list, and the settings for one after each change.
            let listed = !matches!(
                command,
                RoutineCommand::Go { .. } | RoutineCommand::Close { .. }
            );
            let done = to.places.perform(command).await;
            if listed {
                let _ = reply.send(to.places.list().await).await;
            }
            return done;
        }
        ShellCommand::SetSetting { key, value } => {
            let result = to.settings.set(&key, value).await;
            // Also when it could not be saved: the screen has it already.
            if key == "shell.theme" {
                to.android.set_theme(to.settings.current().shell.theme);
            }
            if key == "shell.map_quality" {
                let quality = to.settings.current().shell.map_quality;
                to.android.set_map_quality(quality).await;
            }
            if key == crate::settings::SHORTS_AUTOPLAY {
                let on = to.settings.current().apps.youtube.shorts_autoplay;
                to.video.set_shorts_autoplay(on);
            }
            if crate::settings::SPOTIFY_SOUND.contains(&key.as_str()) {
                to.music
                    .set_sound(to.settings.current().apps.spotify.sound());
            }
            if key == crate::settings::CAR_DIRECTIONS && to.settings.current().iap2.guidance {
                to.directions.try_again();
            }
            to.refresh.notify_one();
            return result;
        }
        // Done in `at_once` and `run`.
        ShellCommand::Hello { .. }
        | ShellCommand::Ping
        | ShellCommand::PedalLock(_)
        | ShellCommand::ScreenChanged { .. }
        | ShellCommand::Assistant { .. }
        | ShellCommand::Dictate { .. }
        | ShellCommand::GetSettings
        | ShellCommand::Spotify(_)
        | ShellCommand::Navigate { .. } => return Ok(()),
    };
    let _ = reply.send(answer).await;
    Ok(())
}

/// The player needs some seconds to be there again, and shows no sign of it. It tells
/// when it is.
async fn restart_music(to: &Services) -> ServiceResult<()> {
    to.music.restart().await?;
    to.events.toast(ToastLevel::Info, "Spotify restarts");
    Ok(())
}

async fn recents(to: &Services, reply: &mpsc::Sender<ShellEvent>) -> ServiceResult<()> {
    let items = to.navigator.recents(RECENTS).await?;
    let _ = reply.send(ShellEvent::Recents { items }).await;
    Ok(())
}

async fn navigate(
    to: &Services,
    input: DestinationInput,
    app: Option<carlink_core::NavApp>,
    action: carlink_core::NavAction,
) -> ServiceResult<NavOutcome> {
    let source = DestinationSource::Screen;
    let destination = match input {
        DestinationInput::Text { text } => {
            let text = text.trim();
            if text.is_empty() {
                return Err(ServiceError::invalid("no destination given"));
            }
            Destination::from_query(text, source)
        }
        DestinationInput::Suggestion {
            suggestion,
            session,
        } => match suggestion.location {
            Some(point) => Destination::from_coords(suggestion.title, point, source),
            None => to
                .navigator
                .resolve_suggestion(&suggestion, &session)
                .await?
                .to_destination(source),
        },
        DestinationInput::Place { place } => place.to_destination(source),
        DestinationInput::Known { destination } => destination,
    };
    to.navigator
        .navigate(NavRequest {
            destination,
            app: app.or(Some(to.settings.current().nav.default_app)),
            action,
            // Tapped on the screen: that is the confirmation.
            replace_active: true,
        })
        .await
}

/// How large the app in front draws. For the Android apps it is kept.
async fn zoom(to: &Services, percent: u16, front: &AppId) -> ServiceResult<()> {
    let kept = match front {
        AppId::YouTube | AppId::Browser | AppId::StarlinkAccount => Ok(()),
        _ => {
            let kept = to.settings.set("shell.app_size_pct", percent.into()).await;
            to.refresh.notify_one();
            kept
        }
    };
    to.launcher.set_zoom(percent).await?;
    kept
}

/// Types into the app in front, which must still be `meant`.
async fn type_text(to: &Services, text: &str, meant: &AppId) -> ServiceResult<()> {
    gate(&to.hub, |g| g.0, "The keyboard")?;
    let front = to.hub.read(Snapshot::front);
    if front != *meant {
        return Err(ServiceError::denied("another app is in front now"));
    }
    match front {
        AppId::YouTube => to.video.type_text(text).await,
        AppId::Waze | AppId::GoogleMaps | AppId::Android(_) => to.router.type_text(text).await,
        AppId::Browser | AppId::StarlinkAccount => {
            to.launcher.type_into_sign_in(text).await?;
            to.hub.sign_in_field_left();
            Ok(())
        }
        _ => Err(ServiceError::invalid("no app with a text field is open")),
    }
}

async fn music(
    to: &Services,
    command: MusicCommand,
    reply: &mpsc::Sender<ShellEvent>,
) -> ServiceResult<()> {
    let music = &to.music;
    match command {
        MusicCommand::Search { request_id, query } => {
            let result = music.search(&query, &[], RESULTS).await;
            if let Err(error) = &result {
                tracing::warn!(%error, "a search for music failed");
            }
            let found = result.as_ref().is_ok_and(|items| !items.is_empty());
            let result = result.map_err(|e| e.context(trouble("music.search")));
            let _ = reply
                .send(ShellEvent::MusicResults { request_id, result })
                .await;
            if found {
                music.note_search(&query).await;
            }
            Ok(())
        }
        MusicCommand::Play { target, options } => music.play_with(target, options).await.map(drop),
        MusicCommand::Queue { target } => {
            let item = music.queue(target).await?;
            // The name is not always known, and an address is none.
            let said = match item.title.as_str() {
                "" => "Added to queue".to_string(),
                title => format!("Added to queue: {title}"),
            };
            to.events.toast(ToastLevel::Info, said);
            Ok(())
        }
        MusicCommand::SkipTo { uri, uid } => music.skip_to(&uri, uid.as_deref()).await,
        MusicCommand::RemoveQueued { uid } => music.remove_queued(&uid).await,
        MusicCommand::MoveQueued { uid, before } => {
            music.move_queued(&uid, before.as_deref()).await
        }
        MusicCommand::ClearQueue => music.clear_queue().await,
        MusicCommand::QueueAgain { uris } => {
            // One that does not work keeps none of the others away.
            let mut done = Ok(());
            for uri in uris {
                let queued = music.queue(MusicTarget::Uri { uri }).await;
                done = done.and(queued.map(drop));
            }
            done
        }
        MusicCommand::Pause => music.pause().await,
        MusicCommand::Resume => music.resume().await,
        MusicCommand::Next => music.next().await,
        MusicCommand::Previous => music.previous().await,
        MusicCommand::Seek { to } => music.seek(to).await,
        MusicCommand::SetVolume { percent } => music.set_volume(percent).await,
        MusicCommand::SetLiked { liked } => music.set_liked(liked).await,
        MusicCommand::SetSaved { uri, on } => music.set_saved(&uri, on).await,
        MusicCommand::AddToPlaylist { playlist, uri } => {
            let name = music.add_to_playlist(&playlist, &uri).await?;
            to.events
                .toast(ToastLevel::Info, format!("Added to {name}"));
            Ok(())
        }
        MusicCommand::RemoveFromPlaylist { playlist, uri, uid } => {
            let uid = uid.as_deref();
            let name = music.remove_from_playlist(&playlist, &uri, uid).await?;
            to.events
                .toast(ToastLevel::Info, format!("Removed from {name}"));
            Ok(())
        }
        MusicCommand::SetShuffle { on } => music.set_shuffle(on).await,
        MusicCommand::SetRepeat { mode } => music.set_repeat(mode).await,
        MusicCommand::Browse { request_id, page } => {
            let result = music.page(&page).await.map(Box::new);
            let _ = reply
                .send(ShellEvent::MusicPage { request_id, result })
                .await;
            Ok(())
        }
        MusicCommand::Lyrics { request_id, uri } => {
            let result = music.lyrics(&uri).await;
            let _ = reply.send(ShellEvent::Lyrics { request_id, result }).await;
            Ok(())
        }
        MusicCommand::Devices => {
            let items = music.devices().await?;
            let _ = reply.send(ShellEvent::MusicDevices { items }).await;
            Ok(())
        }
        MusicCommand::PlayOn { device } => music.play_on(&device).await,
        MusicCommand::TakeOver => music.take_over().await,
        MusicCommand::SetSleep { timer } => music.set_sleep(timer).await,
        MusicCommand::SetSpeed { percent } => music.set_speed(percent).await,
        MusicCommand::ForgetSearch { query } => music.forget_search(query.as_deref()).await,
        MusicCommand::Radio { uri } => music.radio(&uri).await,
        MusicCommand::Picture { url } => {
            use base64::Engine as _;
            let bytes = if url.starts_with(contact_photo::PREFIX) {
                // Never to the player: it is no address in a network.
                to.phones.picture(&url).await
            } else {
                // A missing cover is no error for the owner: the shell draws a note.
                let picture = music.picture(&url).await;
                picture
                    .inspect_err(|e| tracing::debug!(error = %e, "no cover"))
                    .ok()
            };
            let data = bytes.map(|b| base64::engine::general_purpose::STANDARD.encode(b));
            let _ = reply.send(ShellEvent::Picture { url, data }).await;
            Ok(())
        }
    }
}

async fn video(
    to: &Services,
    command: VideoCommand,
    reply: &mpsc::Sender<ShellEvent>,
) -> ServiceResult<()> {
    let video = &to.video;
    match command {
        VideoCommand::Search { request_id, query } => {
            let items = video.search(&query, RESULTS).await?;
            let _ = reply
                .send(ShellEvent::VideoResults { request_id, items })
                .await;
            Ok(())
        }
        VideoCommand::Play { target } => {
            gate(&to.hub, |g| g.1, "Video")?;
            video.play(target).await?;
            to.launcher.launch(AppId::YouTube).await
        }
        VideoCommand::Resume => {
            gate(&to.hub, |g| g.1, "Video")?;
            video.resume().await
        }
        VideoCommand::Pause => video.pause().await,
        VideoCommand::SetMuted { muted } => video.set_muted(muted).await,
        VideoCommand::SetVolume { percent } => video.set_volume(percent).await,
        VideoCommand::Seek { to } => video.seek(to).await,
        VideoCommand::Next => video.next().await,
        VideoCommand::Previous => video.previous().await,
        VideoCommand::Back => {
            if video.back().await? {
                Ok(())
            } else {
                to.launcher.go_home().await
            }
        }
        VideoCommand::LeaveField if to.hub.read(Snapshot::front).is_web_page() => {
            to.launcher.leave_sign_in_field().await?;
            to.hub.sign_in_field_left();
            Ok(())
        }
        VideoCommand::LeaveField => video.leave_field().await,
        VideoCommand::SetFullscreen { fullscreen } => {
            // A window that nobody sees cannot fill the screen.
            let elsewhere = to.hub.read(Snapshot::front) != AppId::YouTube;
            if fullscreen && elsewhere {
                gate(&to.hub, |g| g.1, "Video")?;
                to.launcher.launch(AppId::YouTube).await?;
            }
            video.set_fullscreen(fullscreen).await
        }
        // Through the launcher, so that home shows when it was in front.
        VideoCommand::Close => to.launcher.close(AppId::YouTube).await,
    }
}

async fn call(
    to: &Services,
    command: CallCommand,
    reply: &mpsc::Sender<ShellEvent>,
) -> ServiceResult<()> {
    let phone = &to.telephony;
    match command {
        CallCommand::Dial { number } => phone.dial(&number).await,
        CallCommand::Answer => phone.answer().await,
        CallCommand::HangUp => phone.hang_up().await,
        CallCommand::RejectWaiting => phone.reject_waiting().await,
        CallCommand::Swap => phone.swap_calls().await,
        CallCommand::HangUpAll => phone.hang_up_all().await,
        CallCommand::Dtmf { digits } => phone.send_dtmf(&digits).await,
        CallCommand::SetMuted { muted } => phone.set_muted(muted).await,
        CallCommand::SetAudio { in_car } => phone.set_audio_in_car(in_car).await,
        CallCommand::ReadLists => phone.read_lists().await,
        CallCommand::FindContacts { request_id, query } => {
            // Without a name it is the list to scroll through.
            let items = if query.trim().is_empty() {
                phone.all_contacts().await?
            } else {
                phone.find_contacts(&query, RECENTS).await?
            };
            let _ = reply.send(ShellEvent::Contacts { request_id, items }).await;
            Ok(())
        }
    }
}

async fn pairing(to: &Services, command: PairingCommand) -> ServiceResult<()> {
    match command {
        // The code reaches the screen through the pairing state.
        PairingCommand::StartHttpPairing => to.pairing.start_pairing().await.map(drop),
        PairingCommand::CancelHttpPairing => {
            to.pairing.cancel_pairing().await;
            Ok(())
        }
        PairingCommand::RevokeHttpDevice { device_id } => to.pairing.revoke(&device_id).await,
        PairingCommand::StartBluetoothPairing => to.bluetooth.start_pairing().await,
        PairingCommand::CancelBluetoothPairing => to.bluetooth.cancel_pairing().await,
        PairingCommand::ConfirmBluetoothPasskey { accept } => {
            to.bluetooth.confirm_passkey(accept).await
        }
        PairingCommand::ConnectBluetooth => to.bluetooth.connect().await,
        PairingCommand::ForgetBluetoothDevice { address } => to.bluetooth.forget(&address).await,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use carlink_core::apps::{MusicItem, MusicKind, NowPlaying, SeekTo};
    use carlink_core::music::PlayOptions;

    use super::*;

    #[test]
    fn hanging_up_never_waits_behind_another_command() {
        assert_eq!(lane(&ShellCommand::Call(CallCommand::HangUp)), Lane::Free);
        assert_eq!(
            lane(&ShellCommand::Call(CallCommand::Dial {
                number: "1".into()
            })),
            Lane::Phone
        );
        assert_eq!(lane(&ShellCommand::Ping), Lane::Now);
        // An app that is still starting goes on.
        assert_eq!(lane(&ShellCommand::SwitchScreenSize), Lane::Free);
        assert_eq!(lane(&ShellCommand::Zoom { percent: 125 }), Lane::Setup);
        assert_eq!(lane(&ShellCommand::Music(MusicCommand::Next)), Lane::Music);
        let like = MusicCommand::SetLiked { liked: true };
        assert_eq!(lane(&ShellCommand::Music(like)), Lane::Free);
    }

    #[test]
    fn a_route_that_is_on_its_way_is_not_sent_again() {
        let to = |request_id, text: &str| ShellCommand::Navigate {
            request_id,
            input: DestinationInput::Text { text: text.into() },
            app: None,
            action: carlink_core::NavAction::Navigate,
        };
        let last = LastRoute::default();
        assert!(!same_route(&last, &to(1, "a park")));
        assert!(same_route(&last, &to(2, "a park")));
        // There and back again is not the same.
        assert!(!same_route(&last, &to(3, "a lake")));
        assert!(!same_route(&last, &to(4, "a park")));
        // Nor is one after a stop.
        assert!(!same_route(&last, &ShellCommand::CancelNavigation));
        assert!(!same_route(&last, &to(5, "a park")));
    }

    #[tokio::test]
    async fn a_shell_that_fell_behind_does_not_get_the_intro_again() {
        use tokio::io::{AsyncBufReadExt, BufReader};
        use tokio::net::{TcpListener, TcpStream};
        let hub = Hub::new(20);
        hub.show(ShellEvent::Intro(IntroStep::Wait { greet: true }));
        hub.show(ShellEvent::Intro(IntroStep::Run { since_ms: 0 }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shell = TcpStream::connect(listener.local_addr().unwrap());
        let (shell, daemon) = tokio::join!(shell, listener.accept());
        let (_keep, replies) = mpsc::channel(1);
        let sending = tokio::spawn(send(
            hub.clone(),
            daemon.unwrap().0.into_split().1,
            replies,
            Shut::default(),
        ));
        let mut lines = BufReader::new(shell.unwrap()).lines();
        let mut steps = async |count: usize| {
            let mut steps = Vec::new();
            while steps.len() < count {
                let line = lines.next_line().await.unwrap().unwrap();
                if let Ok(Some(ShellEvent::Intro(step))) = decode_line(&line) {
                    steps.push(step);
                }
            }
            steps
        };
        // One that has just come sees it.
        assert!(matches!(
            steps(2).await[..],
            [IntroStep::Wait { greet: true }, IntroStep::Run { .. }]
        ));
        // Nothing of this lets the task run: it falls behind.
        for n in 0..600 {
            hub.show(ShellEvent::NightMode { night: n % 2 == 0 });
        }
        assert_eq!(steps(1).await, [IntroStep::Off]);
        // Only what is new comes after that.
        hub.show(ShellEvent::Intro(IntroStep::Off));
        hub.show(ShellEvent::Intro(IntroStep::Wait { greet: false }));
        assert_eq!(
            steps(2).await,
            [IntroStep::Off, IntroStep::Wait { greet: false }]
        );
        sending.abort();
    }

    /// Reads until `wanted` comes and gives back all before it too.
    async fn read_until(
        lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>>,
        wanted: impl Fn(&ShellEvent) -> bool,
    ) -> Vec<ShellEvent> {
        let mut seen = Vec::new();
        let read = async {
            while !seen.last().is_some_and(&wanted) {
                let line = lines.next_line().await.unwrap().unwrap();
                seen.extend(decode_line::<ShellEvent>(&line).unwrap());
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(20), read).await;
        assert!(in_time.is_ok(), "{seen:?}");
        seen
    }

    #[tokio::test]
    async fn a_locked_pedal_shuts_the_connection_for_everything_else() {
        use crate::lock::made_up::MadeUpUnit;
        use carlink_core::{LockAbility, PedalLockCommand, PedalPin, UnitLock};
        use tokio::io::{AsyncBufReadExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let (to, stop) = services(dir.path()).await;
        let mut to = Arc::into_inner(to).unwrap();
        // The one of the services has the unit of the pedal service already.
        let bus = carlink_core::VehicleBus::new(5_000);
        to.lock = PedalLock::load(to.hub.clone(), bus, dir.path(), false);
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        to.music = people::Closed::new(
            Arc::new(SlowMusic(asked.clone())) as Arc<dyn MusicPlayer>,
            to.lock.shut(),
        );
        let to = Arc::new(to);
        let unit = Arc::new(MadeUpUnit::new(LockAbility::AntiTheft, Duration::ZERO));
        unit.say(|u| u.lock = UnitLock::Locked);
        to.lock.attach(unit.clone());
        // Only with a PIN does the lock of a unit shut anything.
        let pin = || PedalPin::new("0000");
        let (pin, again) = (pin(), pin());
        let set = PedalLockCommand::SetPin {
            pin,
            again,
            old: None,
        };
        to.lock.perform(set).await.unwrap();
        tokio::spawn(to.lock.clone().run(stop.listener()));
        to.lock.shut().until(true).await;
        // The name is made up.
        to.hub.show(ShellEvent::Call(carlink_core::CallState {
            name: Some("Example Person".into()),
            ..Default::default()
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shell = TcpStream::connect(listener.local_addr().unwrap());
        let (shell, daemon) = tokio::join!(shell, listener.accept());
        let served = tokio::spawn(connection(to.clone(), daemon.unwrap().0));
        let (reader, mut writer) = shell.unwrap().into_split();
        let mut lines = BufReader::new(reader).lines();
        let next = || ShellCommand::Music(MusicCommand::Next);
        let hello = ShellCommand::Hello {
            version: IPC_VERSION,
        };
        let line = encode_line(&hello).unwrap();
        writer.write_all(line.as_bytes()).await.unwrap();
        let mut seen = read_until(&mut lines, |e| matches!(e, ShellEvent::Hello { .. })).await;
        for command in [
            next(),
            ShellCommand::Launch { app: AppId::Waze },
            ShellCommand::GetRecents,
            ShellCommand::GetSettings,
            ShellCommand::Assistant { start: true },
            ShellCommand::Ping,
        ] {
            let line = encode_line(&command).unwrap();
            writer.write_all(line.as_bytes()).await.unwrap();
        }
        seen.extend(read_until(&mut lines, |e| matches!(e, ShellEvent::Pong)).await);
        assert!(matches!(&seen[1], ShellEvent::PedalLock(s) if s.shut));
        assert!(!format!("{seen:?}").contains("Example"));
        assert!(asked.lock().unwrap().is_empty());
        // A command that waited in a queue, and one that comes past the connection.
        let (reply, _replies) = mpsc::channel(8);
        run(&to, next(), &AppId::Home, &reply).await;
        assert!(to.music.next().await.is_err());
        assert!(asked.lock().unwrap().is_empty());
        assert!(to.music.pause().await.is_ok(), "quiet is always allowed");
        asked.lock().unwrap().clear();

        // Its own button: the screen opens and gets everything.
        unit.say(|u| u.lock = UnitLock::Enabled);
        let call = |e: &ShellEvent| matches!(e, ShellEvent::Call(c) if c.name.is_some());
        read_until(&mut lines, call).await;
        let line = encode_line(&next()).unwrap();
        writer.write_all(line.as_bytes()).await.unwrap();
        for _ in 0..500 {
            if !asked.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*asked.lock().unwrap(), ["next"]);
        served.abort();
    }

    #[tokio::test]
    async fn a_second_tap_on_a_route_runs_only_after_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let (reply, mut replies) = mpsc::channel(8);
        let lanes = Lanes::start(&to, &reply);
        let tap = |request_id| ShellCommand::Navigate {
            request_id,
            input: DestinationInput::Text {
                text: "a park".into(),
            },
            app: None,
            action: carlink_core::NavAction::Navigate,
        };
        let mut answer = async || loop {
            let next = tokio::time::timeout(Duration::from_secs(5), replies.recv()).await;
            if let Some(ShellEvent::NavResult { request_id, .. }) = next.unwrap() {
                break request_id;
            }
        };
        lanes.dispatch(tap(1)).await;
        lanes.dispatch(tap(2)).await;
        assert_eq!(answer().await, 1);
        // The first is over: the same destination is a new wish now.
        while lock(&lanes.route).is_some() {
            tokio::task::yield_now().await;
        }
        lanes.dispatch(tap(3)).await;
        assert_eq!(answer().await, 3);
    }

    #[tokio::test]
    async fn the_size_of_the_apps_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        zoom(&to, 150, &AppId::YouTube).await.unwrap();
        assert_eq!(to.settings.current().shell.app_size_pct, 100);
        zoom(&to, 125, &AppId::Settings).await.unwrap();
        assert_eq!(to.settings.current().shell.app_size_pct, 125);
        // Also after a restart.
        let mut cfg = carlink_core::Config::default();
        cfg.general.data_dir = dir.path().to_path_buf();
        crate::settings::overlay(&mut cfg);
        assert_eq!(cfg.shell.app_size_pct, 125);
    }

    /// The screen shows "Joining" at once, so it has to hear of a refusal, and of the
    /// same one again.
    #[tokio::test]
    async fn a_refused_wifi_command_is_answered_with_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let (reply, _replies) = mpsc::channel(8);
        let (_, mut screen) = to.hub.attach();
        for _ in 0..2 {
            while screen.try_recv().is_ok() {}
            let join = WifiCommand::Join {
                name: "Truck".into(),
                password: None,
                hidden: false,
            };
            // There is no Wi-Fi here.
            let done = perform(&to, ShellCommand::Wifi(join), &AppId::Settings, &reply).await;
            assert!(done.is_err());
            let told = std::iter::from_fn(|| screen.try_recv().ok());
            let wifi = told.filter(|e| matches!(**e, ShellEvent::Wifi(_)));
            assert_eq!(wifi.count(), 1);
        }
    }

    /// A launcher with an open sign-in page.
    struct SignInPage;

    #[async_trait::async_trait]
    impl AppLauncher for SignInPage {
        async fn launch(&self, _: AppId) -> ServiceResult<()> {
            Ok(())
        }
        async fn close(&self, _: AppId) -> ServiceResult<()> {
            Ok(())
        }
        async fn go_home(&self) -> ServiceResult<()> {
            Ok(())
        }
        async fn foreground(&self) -> ServiceResult<AppId> {
            Ok(AppId::Browser)
        }
        async fn list(&self) -> ServiceResult<Vec<carlink_core::AppInfo>> {
            Ok(Vec::new())
        }
        async fn type_into_sign_in(&self, _: &str) -> ServiceResult<()> {
            Ok(())
        }
        async fn account_back(&self) -> ServiceResult<bool> {
            Ok(false)
        }
        async fn leave_sign_in_field(&self) -> ServiceResult<()> {
            Ok(())
        }
    }

    /// Everything as in the daemon, with the sign-in page in front.
    pub(crate) async fn services(
        dir: &std::path::Path,
    ) -> (Arc<Services>, carlink_core::ShutdownHandle) {
        crate::tls::install();
        let mut cfg = carlink_core::Config::default();
        cfg.general.log_dir = dir.join("log");
        cfg.general.data_dir = dir.to_path_buf();
        cfg.nav.recents_path = dir.join("recents.json");
        cfg.phone.contacts_cache_path = dir.join("contacts.json");
        cfg.pedal.units_path = dir.join("pedal.json");
        cfg.phone.enabled = false;
        cfg.http.enabled = false;
        cfg.apps.waydroid.enabled = false;
        cfg.apps.spotify.enabled = false;
        let cfg = Arc::new(cfg);
        let (stop, shutdown) = carlink_core::ShutdownHandle::new();
        let events = EventBus::default();
        let vehicle = carlink_core::VehicleBus::new(5_000);
        let apps = carlink_apps::start(
            cfg.clone(),
            carlink_apps::AppsDeps {
                vehicle: vehicle.clone(),
                events: events.clone(),
                pictures: Arc::default(),
                shut: Default::default(),
            },
            shutdown.clone(),
        )
        .await
        .unwrap();
        let io = carlink_airplay::SessionIo {
            video: mpsc::channel(1).1,
            video_requests: mpsc::channel(1).0,
            media_audio: mpsc::channel(1).1,
            nav_audio: mpsc::channel(1).1,
            alert_audio: mpsc::channel(1).1,
            input: mpsc::channel(1).0,
            events: events.clone(),
            vehicle,
        };
        let (_, carplay) = carlink_airplay::CarPlayService::new(cfg.clone(), io);
        let phone = carlink_phone::start(
            cfg.clone(),
            carlink_phone::PhoneDeps {
                events: events.clone(),
                speech: Arc::new(carplay.clone()),
                audio: Arc::new(crate::audio::NoAudio),
                settings: cfg.clone().into(),
            },
            shutdown.clone(),
        )
        .await
        .unwrap();
        let hub = Hub::new(20);
        hub.show(ShellEvent::Foreground {
            app: AppId::Browser,
        });
        let settings = Arc::new(Settings::new(cfg, std::collections::BTreeMap::new()));
        let bus = carlink_core::VehicleBus::new(5_000);
        let bus_of_lock = bus.clone();
        let places = Places::new(crate::places::Deps {
            hub: hub.clone(),
            settings: settings.clone(),
            clock: Arc::new(crate::resume::CarClock::new(bus.clone(), 5_000)),
            vehicle: bus,
            maps: apps.maps.clone(),
            file: dir.join("usual_places.json"),
        });
        let calls = &phone.telephony;
        let (pairing, music) = (&phone.bluetooth, &phone.music);
        let lock = PedalLock::load(hub.clone(), bus_of_lock, dir, false);
        let pedal = crate::pedal::start(&settings, calls, pairing, music, &lock, true, &shutdown);
        let services = Services {
            hub,
            events,
            settings,
            refresh: Arc::new(Notify::new()),
            triggers: mpsc::channel(1).0,
            navigator: apps.navigator,
            music: apps.music,
            video: apps.video,
            launcher: Arc::new(SignInPage),
            telephony: phone.telephony,
            phones: phone.phones,
            carplay,
            router: apps.router,
            pairing: apps.pairing,
            bluetooth: phone.bluetooth,
            spotify: apps.spotify,
            android: apps.android,
            wifi: Wifi::default(),
            pedal,
            places,
            directions: Directions::load(
                dir,
                carlink_core::VehicleBus::new(5_000),
                Arc::default(),
                carlink_core::ShutdownHandle::new().1,
            ),
            removed: Arc::default(),
            lock,
        };
        (Arc::new(services), stop)
    }

    /// Starts nothing until `slow` is over, and writes down what it is asked for.
    struct SlowMusic(Arc<Mutex<Vec<String>>>);

    #[async_trait::async_trait]
    impl MusicPlayer for SlowMusic {
        async fn search(
            &self,
            _: &str,
            _: &[MusicKind],
            _: usize,
        ) -> ServiceResult<Vec<MusicItem>> {
            Err(ServiceError::timeout("Spotify did not answer in time"))
        }
        async fn play(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
            let MusicTarget::Uri { uri } = target else {
                return Err(ServiceError::invalid("unused"));
            };
            self.starts_slowly(&uri).await?;
            Err(ServiceError::invalid("unused"))
        }
        async fn pause(&self) -> ServiceResult<()> {
            self.note("pause");
            Ok(())
        }
        async fn resume(&self) -> ServiceResult<()> {
            self.starts_slowly("resume").await
        }
        async fn radio(&self, uri: &str) -> ServiceResult<()> {
            self.starts_slowly(uri).await
        }
        async fn play_on(&self, device: &str) -> ServiceResult<()> {
            self.starts_slowly(device).await
        }
        async fn next(&self) -> ServiceResult<()> {
            self.note("next");
            Ok(())
        }
        async fn previous(&self) -> ServiceResult<()> {
            Err(ServiceError::unavailable("Spotify is not connected"))
        }
        async fn seek(&self, _: SeekTo) -> ServiceResult<()> {
            Ok(())
        }
        async fn queue(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
            let MusicTarget::Uri { uri } = target else {
                return Err(ServiceError::invalid("unused"));
            };
            self.note(&uri);
            match uri.as_str() {
                "gone" => Err(ServiceError::not_found("no such song")),
                _ => Ok(MusicItem::default()),
            }
        }
        async fn set_volume(&self, _: u8) -> ServiceResult<()> {
            Ok(())
        }
        async fn now_playing(&self) -> ServiceResult<Option<NowPlaying>> {
            Ok(None)
        }
        async fn set_liked(&self, _: bool) -> ServiceResult<()> {
            Ok(())
        }
        async fn set_shuffle(&self, _: bool) -> ServiceResult<()> {
            self.note("shuffle");
            Ok(())
        }
    }

    impl SlowMusic {
        fn note(&self, what: &str) {
            self.0.lock().unwrap().push(what.into());
        }

        async fn starts_slowly(&self, what: &str) -> ServiceResult<()> {
            self.note(what);
            tokio::time::sleep(Duration::from_secs(8)).await;
            self.note("too slow");
            Err(ServiceError::timeout("Spotify did not start that"))
        }
    }

    #[tokio::test]
    async fn a_pause_does_not_wait_for_a_list_that_is_slow_to_start() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let mut to = Arc::try_unwrap(to).ok().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        to.music = Arc::new(SlowMusic(log.clone()));
        let to = Arc::new(to);
        let (reply, mut replies) = mpsc::channel(8);
        let lanes = Lanes::start(&to, &reply);
        let play = |uri: &str| MusicCommand::Play {
            target: MusicTarget::Uri { uri: uri.into() },
            options: PlayOptions::default(),
        };
        tokio::time::pause();
        for command in [
            play("one"),
            MusicCommand::SetShuffle { on: true },
            play("two"),
            MusicCommand::Next,
            MusicCommand::Radio {
                uri: "radio".into(),
            },
            MusicCommand::Next,
            MusicCommand::PlayOn {
                device: "kitchen".into(),
            },
            MusicCommand::PlayOn {
                device: "phone".into(),
            },
            MusicCommand::Next,
            MusicCommand::Resume,
            MusicCommand::Pause,
        ] {
            lanes.dispatch(ShellCommand::Music(command)).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        // Each has reached the player, and the order is kept.
        assert_eq!(
            *log.lock().unwrap(),
            [
                "one", "shuffle", "two", "next", "radio", "next", "kitchen", "phone", "next",
                "resume", "pause"
            ]
        );
        // What nobody waits for any more is no failure.
        assert!(replies.try_recv().is_err());
        // There is nothing to skip before the music is here.
        log.lock().unwrap().clear();
        for command in [MusicCommand::Resume, MusicCommand::Next] {
            lanes.dispatch(ShellCommand::Music(command)).await;
        }
        tokio::time::sleep(Duration::from_secs(9)).await;
        assert_eq!(*log.lock().unwrap(), ["resume", "too slow", "next"]);
        assert!(replies.try_recv().is_ok());
        lanes.dispatch(ShellCommand::Music(play("three"))).await;
        tokio::time::sleep(Duration::from_secs(9)).await;
        let failed = replies.try_recv();
        assert!(matches!(failed, Ok(ShellEvent::CommandFailed { .. })));
    }

    /// These services with a player that fails to search and to go back.
    async fn with_slow_music(
        dir: &std::path::Path,
    ) -> (Arc<Services>, carlink_core::ShutdownHandle) {
        let (to, stop) = services(dir).await;
        let mut to = Arc::try_unwrap(to).ok().unwrap();
        to.music = Arc::new(SlowMusic(Arc::default()));
        (Arc::new(to), stop)
    }

    #[tokio::test]
    async fn photos_of_contacts_come_from_the_store_and_only_from_there() {
        let dir = tempfile::tempdir().unwrap();
        let photo = [&[0xff, 0xd8, 0xff][..], &[7; 500]].concat();
        let address = carlink_phone::photos::address_of(&photo);
        // As the version before has left it: one folder, of the phone of the last drive.
        let phone = "AA:BB:CC:DD:EE:01";
        let hash = contact_photo::hash_of(&address).unwrap();
        let folder = dir.path().join("contact-photos");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(hash), &photo).unwrap();
        std::fs::write(dir.path().join("last-phone"), phone).unwrap();
        let card = serde_json::json!({"photo": address, "bytes": photo.len(), "pass": 1});
        let index = serde_json::json!({
            "version": 1, "phone": phone, "book": "", "pass": 1, "cards": {"somebody": card},
        });
        std::fs::write(folder.join("index.json"), index.to_string()).unwrap();
        let (to, _stop) = with_slow_music(dir.path()).await;
        // Nobody waited for that at the start.
        for _ in 0..500 {
            if to.phones.picture(&address).await.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let ask = async |url: &str| {
            let (reply, mut replies) = mpsc::channel(8);
            let picture = MusicCommand::Picture { url: url.into() };
            run(&to, ShellCommand::Music(picture), &AppId::Home, &reply).await;
            let Ok(ShellEvent::Picture { url: of, data }) = replies.try_recv() else {
                panic!("no answer");
            };
            assert_eq!(of, url);
            assert!(replies.try_recv().is_err(), "no error for the owner");
            data
        };
        use base64::Engine as _;
        let text = base64::engine::general_purpose::STANDARD.encode(&photo);
        assert_eq!(ask(&address).await, Some(text));
        for unknown in [
            contact_photo::address(&[1; 16]),
            "contact-photo:../../index.json".to_owned(),
            "contact-photo:index.json".to_owned(),
            "https://example.com/cover.jpg".to_owned(),
        ] {
            assert_eq!(ask(&unknown).await, None, "{unknown}");
        }
    }

    #[tokio::test]
    async fn a_search_that_fails_answers_with_its_number() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = with_slow_music(dir.path()).await;
        let (reply, mut replies) = mpsc::channel(8);
        let search = MusicCommand::Search {
            request_id: 7,
            query: "words".into(),
        };
        run(&to, ShellCommand::Music(search), &AppId::Spotify, &reply).await;
        let Ok(ShellEvent::MusicResults { request_id, result }) = replies.try_recv() else {
            panic!("no answer");
        };
        assert_eq!(request_id, 7);
        let words = "Could not search for music: Spotify did not answer in time";
        assert_eq!(result.unwrap_err().message(), words);
        assert!(replies.try_recv().is_err(), "it is told once");
    }

    #[tokio::test]
    async fn a_button_of_the_wheel_that_did_nothing_says_why() {
        use carlink_core::{Button, ButtonEvent, InputEvent};
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = with_slow_music(dir.path()).await;
        let (_, mut screen) = to.hub.attach();
        let (_stop, stopped) = carlink_core::ShutdownHandle::new();
        let (press, input) = mpsc::channel(4);
        let buttons = crate::input::Buttons {
            media: crate::media::Media {
                hub: to.hub.clone(),
                music: to.music.clone(),
                video: to.video.clone(),
            },
            launcher: to.launcher.clone(),
            calls: mpsc::channel(1).0,
            triggers: mpsc::channel(1).0,
            events: to.events.clone(),
        };
        tokio::spawn(crate::input::run(buttons, input, stopped));
        for button in [Button::Next, Button::Previous] {
            let pressed = true;
            let event = InputEvent::Button(ButtonEvent {
                button,
                pressed,
                time_ms: 0,
            });
            press.send(event).await.unwrap();
        }
        let told = async {
            loop {
                if let ShellEvent::CommandFailed { command, error } = &*screen.recv().await.unwrap()
                {
                    return (command.clone(), error.message().to_owned());
                }
            }
        };
        let told = tokio::time::timeout(Duration::from_secs(20), told).await;
        let (command, words) = told.expect("the driver reads why");
        // Next worked, and nothing is said of it.
        assert_eq!(command, "music.previous");
        assert_eq!(
            words,
            "Could not control the music: Spotify is not connected"
        );
    }

    #[tokio::test]
    async fn a_cleared_queue_comes_back_in_its_order_without_a_message_for_each_song() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let mut to = Arc::try_unwrap(to).ok().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        to.music = Arc::new(SlowMusic(log.clone()));
        let mut told = to.events.subscribe();
        let (reply, _replies) = mpsc::channel(8);
        let again = async |uris: &[&str]| {
            let uris = uris.iter().map(|uri| (*uri).to_owned()).collect();
            music(&to, MusicCommand::QueueAgain { uris }, &reply).await
        };
        assert!(again(&["one", "two", "three"]).await.is_ok());
        assert!(again(&["gone", "four"]).await.is_err());
        let queued = ["one", "two", "three", "gone", "four"];
        assert_eq!(*log.lock().unwrap(), queued);
        while let Ok(event) = told.try_recv() {
            assert!(
                !matches!(event, carlink_core::CoreEvent::Toast { .. }),
                "{event:?}"
            );
        }
    }

    #[tokio::test]
    async fn typed_text_never_reaches_an_app_that_came_to_the_front_later() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let (reply, mut replies) = mpsc::channel(8);
        let lanes = Lanes::start(&to, &reply);
        let text = "words".to_owned();
        lanes.dispatch(ShellCommand::TypeText { text }).await;
        // The queue has not run yet: a launch before it brings up another app.
        to.hub.show(ShellEvent::Foreground { app: AppId::Waze });
        let answer = tokio::time::timeout(Duration::from_secs(5), replies.recv()).await;
        assert!(
            matches!(
                &answer,
                Ok(Some(ShellEvent::CommandFailed { error, .. })) if error.kind() == "denied"
            ),
            "{answer:?}"
        );
    }

    #[tokio::test]
    async fn a_sign_in_field_is_gone_once_it_was_left_or_typed_into() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let (reply, _replies) = mpsc::channel(8);
        for command in [
            ShellCommand::Video(VideoCommand::LeaveField),
            ShellCommand::TypeText {
                text: "words".into(),
            },
        ] {
            let field = Some(carlink_core::TextField::default());
            to.hub.sign_in_field(to.hub.sign_in_look(), field);
            let what = name(&command);
            run(&to, command, &AppId::Browser, &reply).await;
            assert_eq!(to.hub.read(|s| s.sign_in_field.clone()), None, "{what}");
        }
    }

    #[tokio::test]
    async fn the_account_page_takes_text_and_only_while_the_keyboard_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let account = AppId::StarlinkAccount;
        to.hub.show(ShellEvent::Foreground {
            app: account.clone(),
        });
        assert!(type_text(&to, "words", &account).await.is_ok());
        to.hub.show(ShellEvent::Gates {
            keyboard_allowed: false,
            video_allowed: false,
        });
        let refused = type_text(&to, "words", &account).await;
        assert!(matches!(refused, Err(ServiceError::Denied(_))));
        // The page itself is no video: it may be opened, and left.
        let (reply, mut replies) = mpsc::channel(8);
        for command in [
            ShellCommand::Launch {
                app: account.clone(),
            },
            ShellCommand::AccountBack,
        ] {
            run(&to, command, &account, &reply).await;
        }
        assert!(replies.try_recv().is_err(), "nothing failed");
    }

    #[tokio::test]
    async fn the_colours_chosen_on_the_screen_reach_android_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let cfg = to.settings.current();
        let android = carlink_apps::waydroid::Waydroid::new(
            cfg.apps.waydroid.clone(),
            carlink_apps::process::ChildEnv::session(&cfg.media),
        );
        let night = android.night();
        let mut to = Arc::into_inner(to).unwrap();
        to.android = android;
        let to = Arc::new(to);
        let (reply, _replies) = mpsc::channel(8);
        let choose = async |key: &str, value: &str| {
            let (key, value) = (key.to_owned(), serde_json::json!(value));
            let command = ShellCommand::SetSetting { key, value };
            run(&to, command, &AppId::Home, &reply).await;
            *night.borrow()
        };
        assert_eq!(*night.borrow(), None);
        assert_eq!(choose("shell.theme", "light").await, Some(false));
        // Not a choice, and another setting: nothing changes.
        assert_eq!(choose("shell.theme", "purple").await, Some(false));
        assert_eq!(choose("nav.default_app", "google_maps").await, Some(false));
        assert_eq!(choose("shell.theme", "dark").await, Some(true));
    }

    #[tokio::test]
    async fn full_screen_brings_the_video_to_the_front_standing_or_moving() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let mut to = Arc::into_inner(to).unwrap();
        let (launched, mut launches) = mpsc::unbounded_channel();
        to.launcher = Arc::new(SlowAndroid(launched));
        let (reply, _replies) = mpsc::channel(8);
        let mut ask = async |motion, front, fullscreen| {
            let state = Box::default();
            to.hub.show(ShellEvent::Vehicle { state, motion });
            to.hub.show(ShellEvent::Foreground { app: front });
            // No browser runs here, so the player itself refuses each time.
            let command = VideoCommand::SetFullscreen { fullscreen };
            assert!(video(&to, command, &reply).await.is_err());
            launches.try_recv().ok()
        };
        use carlink_core::MotionState::{Moving, Parked, Stopped, Unknown};
        for any in [Parked, Stopped, Moving, Unknown] {
            assert_eq!(ask(any, AppId::Home, true).await, Some(AppId::YouTube));
        }
        assert_eq!(ask(Parked, AppId::YouTube, true).await, None);
        assert_eq!(ask(Parked, AppId::Home, false).await, None);
    }

    #[test]
    fn a_restart_of_spotify_holds_up_no_other_music() {
        let restart = |app| lane(&ShellCommand::RestartApp { app });
        assert_eq!(restart(AppId::Spotify), Lane::Free);
        assert_eq!(restart(AppId::Waze), Lane::Front);
        assert_eq!(lane(&ShellCommand::RestartAll), Lane::Free);
    }

    /// Waze waits for Android for ever; everything else opens at once.
    struct SlowAndroid(mpsc::UnboundedSender<AppId>);

    #[async_trait::async_trait]
    impl AppLauncher for SlowAndroid {
        async fn launch(&self, app: AppId) -> ServiceResult<()> {
            let _ = self.0.send(app.clone());
            if app == AppId::Waze {
                std::future::pending::<()>().await;
            }
            Ok(())
        }
        async fn close(&self, _: AppId) -> ServiceResult<()> {
            Ok(())
        }
        async fn go_home(&self) -> ServiceResult<()> {
            let _ = self.0.send(AppId::Home);
            Ok(())
        }
        async fn foreground(&self) -> ServiceResult<AppId> {
            Ok(AppId::Home)
        }
        async fn list(&self) -> ServiceResult<Vec<carlink_core::AppInfo>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn a_new_tap_does_not_wait_for_an_app_that_is_still_starting() {
        let dir = tempfile::tempdir().unwrap();
        let (mut to, _stop) = services(dir.path()).await;
        let (opened, mut opens) = mpsc::unbounded_channel();
        Arc::get_mut(&mut to).unwrap().launcher = Arc::new(SlowAndroid(opened));
        let (reply, _replies) = mpsc::channel(8);
        let lanes = Lanes::start(&to, &reply);
        let launch = |app| ShellCommand::Launch { app };
        for (command, app) in [
            (launch(AppId::Waze), AppId::Waze),
            (ShellCommand::GoHome, AppId::Home),
            (launch(AppId::Waze), AppId::Waze),
            (launch(AppId::Settings), AppId::Settings),
        ] {
            lanes.dispatch(command).await;
            let open = tokio::time::timeout(Duration::from_secs(5), opens.recv()).await;
            assert_eq!(open.unwrap(), Some(app));
        }
        // The same app again while it is starting: the first tap goes on.
        lanes.dispatch(launch(AppId::Waze)).await;
        assert_eq!(opens.recv().await, Some(AppId::Waze));
        lanes.dispatch(launch(AppId::Waze)).await;
        let again = tokio::time::timeout(Duration::from_millis(100), opens.recv()).await;
        assert!(again.is_err(), "{again:?}");
        lanes.dispatch(launch(AppId::Settings)).await;
        let open = tokio::time::timeout(Duration::from_secs(5), opens.recv()).await;
        assert_eq!(open.unwrap(), Some(AppId::Settings));
    }

    #[tokio::test]
    async fn a_new_size_that_no_car_can_give_is_told_to_the_driver() {
        let dir = tempfile::tempdir().unwrap();
        let (to, _stop) = services(dir.path()).await;
        let (reply, mut replies) = mpsc::channel(8);
        let lanes = Lanes::start(&to, &reply);
        lanes.dispatch(ShellCommand::SwitchScreenSize).await;
        let answer = tokio::time::timeout(Duration::from_secs(5), replies.recv()).await;
        assert!(
            matches!(
                &answer,
                Ok(Some(ShellEvent::CommandFailed { command, error }))
                    if command == "switch_screen_size"
                        && error.message().starts_with("Could not change the size")
            ),
            "{answer:?}"
        );
    }

    #[test]
    fn a_failure_is_told_in_words() {
        let ShellEvent::CommandFailed { command, error } =
            failure("call.dial", ServiceError::unavailable("no phone"))
        else {
            panic!("not a failure");
        };
        assert_eq!(command, "call.dial");
        assert_eq!(error.message(), "Could not place the call: no phone");
        for other in ["music.next", "video.seek", "suggest"] {
            assert_ne!(trouble(other), "That did not work", "{other}");
        }
    }

    #[tokio::test]
    async fn only_loopback_is_served() {
        assert!(bind("0.0.0.0:0").await.is_err());
        assert!(bind("127.0.0.1:0").await.is_ok());
    }
}
