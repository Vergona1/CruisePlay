//! One media owner at a time (spec 06 section 7.3): when Spotify starts, a
//! playing YouTube video is paused, and when YouTube starts, playing Spotify
//! is paused. Both use the car's one media output, so they must not overlap.
//!
//! The two wrappers delegate every call to the player and then apply the rule
//! after a successful start or resume.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use carlink_core::ServiceResult;
use carlink_core::apps::{
    MusicItem, MusicKind, MusicPage, MusicTarget, NowPlaying, PickUp, RepeatMode, SeekTo,
    VideoItem, VideoStatus, VideoTarget,
};
use carlink_core::music::{
    Lyrics, MusicDevice, MusicSearches, MusicStatus, PageRequest, PlayOptions, SleepTimer,
    SoundSettings,
};
use carlink_core::services::{MusicPlayer, VideoPlayer};

use carlink_core::shutdown::Shutdown;
use tokio::sync::watch;

use crate::spotify::SpotifyPlayer;
use crate::youtube::YouTubePlayer;

/// Counts what the driver wants from the players: something else, or silence.
/// Music that was paused for a moment does not go on over that.
#[derive(Debug, Clone, Default)]
pub struct Wishes {
    count: Arc<AtomicU64>,
    /// How often the sleep timer was over.
    slept: Arc<AtomicU64>,
    /// How many are being worked on: nobody knows yet whether they fail.
    undecided: Arc<AtomicU64>,
    /// The count when music was asked to move here from the phone, until it is here.
    moves: Arc<Mutex<Option<u64>>>,
}

impl Wishes {
    /// Another count than before says that there was a wish.
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::SeqCst)
    }

    /// The driver chose who plays.
    pub fn note(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    /// The sleep timer is over: silence was wanted for now.
    pub fn sleep(&self) {
        self.slept.fetch_add(1, Ordering::SeqCst);
        self.note();
    }

    /// Another count than before says that the sleep timer is over.
    pub fn slept(&self) -> u64 {
        self.slept.load(Ordering::SeqCst)
    }

    /// Music is on its way here from the phone since this count; `None`: none is.
    pub fn moves_since(&self, count: Option<u64>) {
        *self.moves.lock().unwrap_or_else(PoisonError::into_inner) = count;
    }

    /// Music that begins here now was asked for before the last wish.
    fn is_late(&self) -> bool {
        let moves = *self.moves.lock().unwrap_or_else(PoisonError::into_inner);
        moves.is_some_and(|count| count != self.count())
    }

    /// Something that was asked for is still being started. When it fails, the count goes
    /// back.
    pub fn is_undecided(&self) -> bool {
        self.undecided.load(Ordering::SeqCst) > 0
    }

    /// Counts from the start of `work`, which can take seconds. What failed was
    /// no choice, nor was what is given up in the middle.
    pub async fn unless_failed<T>(
        &self,
        work: impl Future<Output = ServiceResult<T>>,
    ) -> ServiceResult<T> {
        self.undecided.fetch_add(1, Ordering::SeqCst);
        self.note();
        let mut wish = Undecided {
            wishes: self,
            worked: false,
        };
        let done = work.await;
        wish.worked = done.is_ok();
        done
    }
}

/// A wish that is being worked on. Also ends well when the work is dropped.
struct Undecided<'a> {
    wishes: &'a Wishes,
    worked: bool,
}

impl Drop for Undecided<'_> {
    fn drop(&mut self) {
        if !self.worked {
            self.wishes.count.fetch_sub(1, Ordering::SeqCst);
        }
        self.wishes.undecided.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether music plays in the car, or does so in a moment unless it is paused. A speaker at
/// home on the same account takes no sound from the car and is left alone.
pub(crate) async fn music_plays(music: &dyn MusicPlayer) -> ServiceResult<bool> {
    let now = music.now_playing().await?;
    Ok(now.is_some_and(|now| now.playing && now.device.is_none()) || music.is_starting())
}

/// The same, or it plays on another device. To start it here would take it away there.
pub(crate) async fn music_plays_anywhere(music: &dyn MusicPlayer) -> ServiceResult<bool> {
    let now = music.now_playing().await?;
    Ok(now.is_some_and(|now| now.playing) || music.is_starting())
}

/// Spotify as the app sees it. Starting or resuming music pauses the video.
#[derive(Debug)]
pub struct FocusedMusic {
    music: Arc<SpotifyPlayer>,
    video: Arc<YouTubePlayer>,
    wishes: Wishes,
}

impl FocusedMusic {
    /// Wraps the two players.
    pub fn new(music: Arc<SpotifyPlayer>, video: Arc<YouTubePlayer>, wishes: Wishes) -> Self {
        Self {
            music,
            video,
            wishes,
        }
    }

    /// Pauses the video when it is playing.
    async fn yield_video(&self) {
        if let Ok(status) = self.video.status().await
            && status.playing
        {
            let _ = VideoPlayer::pause(self.video.as_ref()).await;
        }
    }
}

#[async_trait]
impl MusicPlayer for FocusedMusic {
    async fn search(
        &self,
        query: &str,
        kinds: &[MusicKind],
        limit: usize,
    ) -> ServiceResult<Vec<MusicItem>> {
        self.music.search(query, kinds, limit).await
    }

    async fn play(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
        let item = self.wishes.unless_failed(self.music.play(target)).await?;
        self.yield_video().await;
        Ok(item)
    }

    async fn play_with(
        &self,
        target: MusicTarget,
        options: PlayOptions,
    ) -> ServiceResult<MusicItem> {
        let started = self.music.play_with(target, options);
        let item = self.wishes.unless_failed(started).await?;
        self.yield_video().await;
        Ok(item)
    }

    async fn pause(&self) -> ServiceResult<()> {
        // Also when nothing is there to pause: silence is wanted.
        self.wishes.note();
        self.music.pause().await
    }

    async fn resume(&self) -> ServiceResult<()> {
        self.wishes.unless_failed(self.music.resume()).await?;
        self.yield_video().await;
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.music.is_connected()
    }

    fn is_starting(&self) -> bool {
        self.music.is_starting()
    }

    async fn pick_up(&self, music: PickUp) -> ServiceResult<()> {
        self.wishes.unless_failed(self.music.pick_up(music)).await?;
        self.yield_video().await;
        Ok(())
    }

    async fn restart(&self) -> ServiceResult<Option<PickUp>> {
        self.music.restart().await
    }

    async fn is_online(&self) -> bool {
        self.music.is_online().await
    }

    async fn next(&self) -> ServiceResult<()> {
        self.music.next().await
    }

    async fn previous(&self) -> ServiceResult<()> {
        self.music.previous().await
    }

    async fn seek(&self, to: SeekTo) -> ServiceResult<()> {
        self.music.seek(to).await
    }

    async fn queue(&self, target: MusicTarget) -> ServiceResult<MusicItem> {
        self.music.queue(target).await
    }

    async fn set_volume(&self, percent: u8) -> ServiceResult<()> {
        self.music.set_volume(percent).await
    }

    async fn now_playing(&self) -> ServiceResult<Option<NowPlaying>> {
        self.music.now_playing().await
    }

    async fn set_liked(&self, liked: bool) -> ServiceResult<()> {
        self.music.set_liked(liked).await
    }

    async fn set_shuffle(&self, on: bool) -> ServiceResult<()> {
        self.music.set_shuffle(on).await
    }

    async fn set_repeat(&self, mode: RepeatMode) -> ServiceResult<()> {
        self.music.set_repeat(mode).await
    }

    async fn skip_to(&self, uri: &str, uid: Option<&str>) -> ServiceResult<()> {
        self.music.skip_to(uri, uid).await
    }

    async fn remove_queued(&self, uid: &str) -> ServiceResult<()> {
        self.music.remove_queued(uid).await
    }

    async fn move_queued(&self, uid: &str, before: Option<&str>) -> ServiceResult<()> {
        self.music.move_queued(uid, before).await
    }

    async fn clear_queue(&self) -> ServiceResult<()> {
        self.music.clear_queue().await
    }

    async fn set_saved(&self, uri: &str, on: bool) -> ServiceResult<()> {
        self.music.set_saved(uri, on).await
    }

    async fn add_to_playlist(&self, playlist: &str, uri: &str) -> ServiceResult<String> {
        self.music.add_to_playlist(playlist, uri).await
    }

    async fn remove_from_playlist(
        &self,
        playlist: &str,
        uri: &str,
        uid: Option<&str>,
    ) -> ServiceResult<String> {
        self.music.remove_from_playlist(playlist, uri, uid).await
    }

    async fn page(&self, request: &PageRequest) -> ServiceResult<MusicPage> {
        self.music.page(request).await
    }

    async fn lyrics(&self, uri: &str) -> ServiceResult<Lyrics> {
        self.music.lyrics(uri).await
    }

    async fn devices(&self) -> ServiceResult<Vec<MusicDevice>> {
        self.music.devices().await
    }

    async fn play_on(&self, device: &str) -> ServiceResult<()> {
        self.music.play_on(device).await
    }

    async fn take_over(&self) -> ServiceResult<()> {
        self.wishes.unless_failed(self.music.take_over()).await?;
        self.yield_video().await;
        Ok(())
    }

    async fn set_sleep(&self, timer: Option<SleepTimer>) -> ServiceResult<()> {
        self.music.set_sleep(timer).await
    }

    async fn set_speed(&self, percent: u16) -> ServiceResult<()> {
        self.music.set_speed(percent).await
    }

    fn set_sound(&self, sound: SoundSettings) {
        self.music.set_sound(sound);
    }

    fn music_status(&self) -> MusicStatus {
        self.music.music_status()
    }

    fn searches(&self) -> MusicSearches {
        self.music.searches()
    }

    async fn note_search(&self, query: &str) {
        self.music.note_search(query).await;
    }

    async fn forget_search(&self, query: Option<&str>) -> ServiceResult<()> {
        self.music.forget_search(query).await
    }

    async fn browse(&self, uri: &str) -> ServiceResult<MusicPage> {
        self.music.browse(uri).await
    }

    async fn radio(&self, uri: &str) -> ServiceResult<()> {
        self.wishes.unless_failed(self.music.radio(uri)).await?;
        self.yield_video().await;
        Ok(())
    }

    async fn picture(&self, url: &str) -> ServiceResult<Vec<u8>> {
        self.music.picture(url).await
    }
}

/// Pauses the video whenever the player in this process starts. The phone can
/// start it without any command from the car. Music of the phone that arrives after
/// the video was started stops instead; who moved it sees to that.
pub async fn yield_to_local(
    mut playing: watch::Receiver<bool>,
    video: Arc<dyn VideoPlayer>,
    wishes: Wishes,
    mut stop: Shutdown,
) {
    loop {
        tokio::select! {
            _ = stop.wait() => return,
            started = playing.wait_for(|on| *on) => {
                if started.is_err() {
                    return;
                }
            }
        }
        if !wishes.is_late()
            && let Ok(status) = video.status().await
            && status.playing
        {
            let _ = video.pause().await;
        }
        tokio::select! {
            _ = stop.wait() => return,
            stopped = playing.wait_for(|on| !*on) => {
                if stopped.is_err() {
                    return;
                }
            }
        }
    }
}

/// YouTube as the app sees it. Starting or resuming video pauses the music.
#[derive(Debug)]
pub struct FocusedVideo {
    video: Arc<YouTubePlayer>,
    music: Arc<SpotifyPlayer>,
    wishes: Wishes,
}

impl FocusedVideo {
    /// Wraps the two players.
    pub fn new(video: Arc<YouTubePlayer>, music: Arc<SpotifyPlayer>, wishes: Wishes) -> Self {
        Self {
            video,
            music,
            wishes,
        }
    }

    /// Pauses Spotify when it is playing.
    async fn yield_music(&self) {
        if let Ok(true) = music_plays(self.music.as_ref()).await {
            let _ = MusicPlayer::pause(self.music.as_ref()).await;
        }
    }
}

#[async_trait]
impl VideoPlayer for FocusedVideo {
    async fn search(&self, query: &str, limit: usize) -> ServiceResult<Vec<VideoItem>> {
        self.video.search(query, limit).await
    }

    async fn play(&self, target: VideoTarget) -> ServiceResult<VideoItem> {
        let item = self.wishes.unless_failed(self.video.play(target)).await?;
        self.yield_music().await;
        Ok(item)
    }

    async fn pause(&self) -> ServiceResult<()> {
        self.wishes.note();
        self.video.pause().await
    }

    async fn resume(&self) -> ServiceResult<()> {
        self.wishes.unless_failed(self.video.resume()).await?;
        self.yield_music().await;
        Ok(())
    }

    async fn set_muted(&self, muted: bool) -> ServiceResult<()> {
        self.video.set_muted(muted).await
    }

    async fn set_volume(&self, percent: u8) -> ServiceResult<()> {
        self.video.set_volume(percent).await
    }

    async fn seek(&self, to: SeekTo) -> ServiceResult<()> {
        self.video.seek(to).await
    }

    async fn next(&self) -> ServiceResult<()> {
        self.video.next().await
    }

    async fn previous(&self) -> ServiceResult<()> {
        self.video.previous().await
    }

    async fn back(&self) -> ServiceResult<bool> {
        self.video.back().await
    }

    async fn type_text(&self, text: &str) -> ServiceResult<()> {
        self.video.type_text(text).await
    }

    async fn leave_field(&self) -> ServiceResult<()> {
        self.video.leave_field().await
    }

    fn set_shorts_autoplay(&self, on: bool) {
        self.video.set_shorts_autoplay(on);
    }

    async fn set_fullscreen(&self, fullscreen: bool) -> ServiceResult<()> {
        self.video.set_fullscreen(fullscreen).await
    }

    async fn close(&self) -> ServiceResult<()> {
        self.video.close().await
    }

    async fn status(&self) -> ServiceResult<VideoStatus> {
        self.video.status().await
    }
}
