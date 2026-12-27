use crate::{
    core::{Error, SpotifyUri},
    protocol::{context::Context, context_track::ContextTrack, player::ProvidedTrack},
    state::{
        ConnectState, SPOTIFY_MAX_NEXT_TRACKS_SIZE, SPOTIFY_MAX_PREV_TRACKS_SIZE, StateError,
        context::ContextType,
        metadata::Metadata,
        provider::{IsProvider, Provider},
        {NextTrack, TrackOrigin},
    },
};
use protobuf::MessageField;
use rand::Rng;

// identifier used as part of the uid
pub const IDENTIFIER_DELIMITER: &str = "delimiter";

impl<'ct> ConnectState {
    fn new_delimiter(iteration: i64) -> ProvidedTrack {
        let mut delimiter = ProvidedTrack {
            uri: format!("spotify:{IDENTIFIER_DELIMITER}"),
            uid: format!("{IDENTIFIER_DELIMITER}{iteration}"),
            provider: Provider::Context.to_string(),
            ..Default::default()
        };
        delimiter.set_hidden(true);
        delimiter.set_iteration(iteration);

        delimiter
    }

    fn push_prev(&mut self, prev: ProvidedTrack) {
        let prev_tracks = self.prev_tracks_mut();
        // add prev track, while preserving a length of 10
        if prev_tracks.len() >= SPOTIFY_MAX_PREV_TRACKS_SIZE {
            // todo: O(n), but technically only maximal O(SPOTIFY_MAX_PREV_TRACKS_SIZE) aka O(10)
            let _ = prev_tracks.remove(0);
        }
        prev_tracks.push(prev)
    }

    fn get_next_track(&mut self) -> Option<ProvidedTrack> {
        if self.next_tracks().is_empty() {
            None
        } else {
            // todo: O(n), but technically only maximal O(SPOTIFY_MAX_NEXT_TRACKS_SIZE) aka O(80)
            Some(self.next_tracks_mut().remove(0))
        }
    }

    /// bottom => top, aka the last track of the list is the prev track
    fn prev_tracks_mut(&mut self) -> &mut Vec<ProvidedTrack> {
        &mut self.player_mut().prev_tracks
    }

    /// bottom => top, aka the last track of the list is the prev track
    pub(super) fn prev_tracks(&self) -> &Vec<ProvidedTrack> {
        &self.player().prev_tracks
    }

    /// top => bottom, aka the first track of the list is the next track
    fn next_tracks_mut(&mut self) -> &mut Vec<ProvidedTrack> {
        &mut self.player_mut().next_tracks
    }

    /// top => bottom, aka the first track of the list is the next track
    pub(super) fn next_tracks(&self) -> &Vec<ProvidedTrack> {
        &self.player().next_tracks
    }

    pub fn set_current_track_random(&mut self) -> Result<(), Error> {
        let max_tracks = self.get_context(self.active_context)?.tracks.len();
        let rng_track = rand::rng().random_range(0..max_tracks);
        self.set_current_track(rng_track)
    }

    pub fn set_current_track(&mut self, index: usize) -> Result<(), Error> {
        let context = self.get_context(self.active_context)?;

        let new_track = context
            .tracks
            .get(index)
            .ok_or(StateError::CanNotFindTrackInContext(
                Some(index),
                context.tracks.len(),
            ))?;

        debug!(
            "set track to: {} at {} of {} tracks",
            new_track.uri,
            index,
            context.tracks.len()
        );

        self.set_track(new_track.clone());

        self.update_current_index(|i| i.track = index as u32);

        Ok(())
    }

    /// Makes a track that isn't one of the next tracks the current one
    pub fn jump_to_track(&mut self, uri: &str) -> Result<(), Error> {
        self.set_repeat_track(false);

        let index = self
            .get_context(ContextType::Default)
            .and_then(|ctx| Self::find_index_in_context(ctx, |t| t.uri == uri));

        if let Ok(index) = index {
            self.set_active_context(ContextType::Default);
            self.set_current_track(index)?;
            return self.reset_playback_to_position(Some(index));
        }

        let track = ContextTrack {
            uri: Some(uri.to_string()),
            ..Default::default()
        };
        let track =
            self.context_to_provided_track(&track, Some(self.context_uri()), None, None, None)?;
        self.set_track(track);
        Ok(())
    }

    /// Move to the next track
    ///
    /// Updates the current track to the next track. Adds the old track
    /// to prev tracks and fills up the next tracks from the current context
    pub fn next_track(&mut self) -> Result<Option<u32>, Error> {
        // when we skip in repeat track, we don't repeat the current track anymore
        if self.repeat_track() {
            self.set_repeat_track(false);
        }

        let old_track = self.player_mut().track.take();

        if let Some(old_track) = old_track {
            // only add songs from our context to our previous tracks
            if old_track.is_context() || old_track.is_autoplay() {
                self.push_prev(old_track)
            }
        }

        let new_track = loop {
            match self.get_next_track() {
                Some(next) if next.uid.starts_with(IDENTIFIER_DELIMITER) => {
                    self.push_prev(next);
                    continue;
                }
                Some(next) if next.is_unavailable() => continue,
                other => break other,
            };
        };

        let new_track = match new_track {
            None => return Ok(None),
            Some(t) => t,
        };

        self.fill_up_or_go_on();

        let update_index = if new_track.is_queue() {
            None
        } else if new_track.is_autoplay() {
            self.set_active_context(ContextType::Autoplay);
            None
        } else {
            match new_track.get_context_index() {
                Some(new_index) => Some(new_index as u32),
                None => {
                    error!("the given context track had no set context_index");
                    None
                }
            }
        };

        if let Some(update_index) = update_index {
            self.update_current_index(|i| i.track = update_index)
        } else {
            self.player_mut().index.clear()
        }

        self.set_track(new_track);
        self.update_restrictions();

        Ok(Some(self.player().index.track))
    }

    /// Move to the prev track
    ///
    /// Updates the current track to the prev track. Adds the old track
    /// to next tracks (when from the context). Without an earlier track nothing changes.
    pub fn prev_track(&mut self) -> Result<Option<&MessageField<ProvidedTrack>>, Error> {
        let is_delimiter = |t: &ProvidedTrack| t.uid.starts_with(IDENTIFIER_DELIMITER);
        if self.prev_tracks().iter().all(is_delimiter) {
            return Ok(None);
        }

        let old_track = self.player_mut().track.take();

        if let Some(old_track) = old_track {
            if old_track.is_context() || old_track.is_autoplay() {
                self.put_in_front(old_track);
            }
        }

        let new_track = loop {
            match self.prev_tracks_mut().pop() {
                Some(delimiter) if is_delimiter(&delimiter) => self.put_in_front(delimiter),
                Some(track) => break track,
                None => return Ok(None),
            }
        };

        if matches!(self.active_context, ContextType::Autoplay if new_track.is_context()) {
            // transition back to default context
            self.set_active_context(ContextType::Default);
        }

        self.fill_up_or_go_on();

        match new_track.get_context_index() {
            Some(index) => self.update_current_index(|i| i.track = index as u32),
            None => self.player_mut().index.clear(),
        }
        self.set_track(new_track);

        self.update_restrictions();

        Ok(Some(self.current_track(|t| t)))
    }

    /// The track that was taken out already plays also when nobody knows what follows it
    pub fn fill_up_or_go_on(&mut self) {
        if let Err(why) = self.fill_up_next_tracks() {
            error!("the next tracks could not be filled up: {why}");
        }
    }

    /// Makes `track` the next one after the queue, which always stands in front of the list.
    /// What no longer has a place at the end is kept aside
    fn put_in_front(&mut self, track: ProvidedTrack) {
        let queued = |t: &&ProvidedTrack| t.is_queue();
        let at = self.next_tracks().iter().take_while(queued).count();
        if at < self.next_tracks().len() || self.overflow.is_empty() {
            self.next_tracks_mut().insert(at, track);
        } else {
            let at = self.overflow.iter().take_while(queued).count();
            self.overflow.insert(at, track);
        }
        self.keep_overflow();
    }

    /// Nothing gets lost when there are too many next tracks: the last ones wait for
    /// [ConnectState::fill_up_next_tracks]
    fn keep_overflow(&mut self) {
        while self.next_tracks().len() > SPOTIFY_MAX_NEXT_TRACKS_SIZE {
            if let Some(last) = self.next_tracks_mut().pop() {
                self.overflow.push_front(last);
            }
        }
    }

    pub fn current_track<F: Fn(&'ct MessageField<ProvidedTrack>) -> R, R>(
        &'ct self,
        access: F,
    ) -> R {
        access(&self.player().track)
    }

    pub fn set_track(&mut self, track: ProvidedTrack) {
        if track.is_context() && track.get_context_index().is_some() {
            self.last_of_list = Some(track.clone());
        }
        self.player_mut().track = MessageField::some(track)
    }

    pub fn set_next_tracks(&mut self, mut tracks: Vec<ProvidedTrack>) {
        // mobile only sends a set_queue command instead of an add_to_queue command
        // in addition to handling the mobile add_to_queue handling, this should also handle
        // a mass queue addition
        tracks
            .iter_mut()
            .filter(|t| t.is_from_queue())
            .for_each(|t| {
                t.set_provider(Provider::Queue);
                // technically we could preserve the queue-uid here,
                // but it seems to work without that, so we just override it
                t.uid = format!("q{}", self.queue_count);
                self.queue_count += 1;
            });

        // when you drag 'n drop the current track in the queue view into the "Next from: ..."
        // section, it is only send as an empty item with just the provider and metadata, so we have
        // to provide set the uri from the current track manually
        tracks
            .iter_mut()
            .filter(|t| t.uri.is_empty())
            .for_each(|t| t.uri = self.current_track(|ct| ct.uri.clone()));

        self.player_mut().next_tracks = tracks;
    }

    pub fn set_prev_tracks(&mut self, tracks: Vec<ProvidedTrack>) {
        self.player_mut().prev_tracks = tracks;
    }

    pub fn clear_prev_track(&mut self) {
        self.prev_tracks_mut().clear()
    }

    pub fn clear_next_tracks(&mut self) {
        // respect queued track and don't throw them out of our next played tracks
        let queued = self.next_tracks().iter().take_while(|t| t.is_queue());
        let queued = queued.count();
        if queued < self.next_tracks().len() {
            self.overflow.clear();
        } else {
            self.overflow.retain(|t| t.is_queue());
        }
        self.next_tracks_mut().truncate(queued);
    }

    /// Fills up the next tracks. The index of the context counts the tracks that are in
    /// there already, its page the rounds of a repeated context
    pub fn fill_up_next_tracks(&mut self) -> Result<(), Error> {
        self.get_context(self.fill_up_context)?;

        while self.next_tracks().len() < SPOTIFY_MAX_NEXT_TRACKS_SIZE {
            if let Some(track) = self.overflow.pop_front() {
                self.next_tracks_mut().push(track);
                continue;
            }

            let is_list = self.fill_up_context == ContextType::Default;
            let ctx = self.get_context(self.fill_up_context)?;
            let (index, round) = (ctx.index.track as usize, ctx.index.page);

            let track = match ctx.tracks.get(index).cloned() {
                Some(track) => {
                    self.update_context_index(self.fill_up_context, index + 1)?;
                    if track.is_unavailable()
                        || (is_list && self.is_skip_track(&track, Some(round)))
                    {
                        debug!(
                            "skipped track {} during fillup as it's unavailable or should be skipped",
                            track.uri
                        );
                        continue;
                    }
                    track
                }
                // the rest of the list comes first
                None if is_list && self.more_pages => break,
                None if is_list && self.repeat_context() => {
                    self.start_round()?;
                    Self::new_delimiter(round.into())
                }
                None if is_list && self.autoplay_context.is_some() => {
                    // transition to autoplay as fill up context
                    self.fill_up_context = ContextType::Autoplay;

                    // add delimiter to only display the current context
                    Self::new_delimiter(round.into())
                }
                None => break,
            };

            self.next_tracks_mut().push(track);
        }

        debug!(
            "finished filling up next_tracks ({})",
            self.next_tracks().len()
        );

        // the web-player needs a revision update, otherwise the queue isn't updated in the ui
        self.update_queue_revision();

        Ok(())
    }

    /// The list starts again, in a new order when it is shuffled
    fn start_round(&mut self) -> Result<(), Error> {
        let shuffling = self.shuffling_context();
        let ctx = self.get_context_mut(ContextType::Default)?;

        ctx.index.track = 0;
        ctx.index.page += 1;

        if shuffling && ctx.tracks.len() > 1 {
            let last = ctx.tracks.last().map(|t| t.uri.clone());
            // not the same track twice in a row
            for _ in 0..8 {
                let seed = rand::rng().random_range(100_000_000_000..1_000_000_000_000);
                ctx.tracks.shuffle_with_seed(seed, |_| false);
                ctx.set_shuffle_seed(seed);
                if ctx.tracks.first().map(|t| &t.uri) != last.as_ref() {
                    break;
                }
            }
            ctx.remove_initial_track();
        }

        Ok(())
    }

    /// Whether more than this round of the list was put into the next tracks
    pub(super) fn has_next_round(&self) -> bool {
        let mut next = self.next_tracks().iter().chain(&self.overflow);
        next.any(|t| t.uid.starts_with(IDENTIFIER_DELIMITER))
    }

    /// Throws out what comes after this round of the list: its next rounds, or similar tracks
    pub(super) fn end_with_list(&mut self) -> Result<(), Error> {
        let is_after =
            |t: &ProvidedTrack| t.uid.starts_with(IDENTIFIER_DELIMITER) || t.is_autoplay();

        if let Some(end) = self.next_tracks().iter().position(is_after) {
            self.next_tracks_mut().truncate(end);
            self.overflow.clear();
        } else if let Some(end) = self.overflow.iter().position(is_after) {
            self.overflow.truncate(end);
        } else if self.fill_up_context == ContextType::Default {
            return Ok(());
        }

        // all of this round was in there
        let len = self.get_context(ContextType::Default)?.tracks.len();
        self.update_context_index(ContextType::Default, len)?;
        if let Ok(autoplay) = self.get_context_mut(ContextType::Autoplay) {
            autoplay.index.track = 0;
        }
        self.fill_up_context = ContextType::Default;

        Ok(())
    }

    /// Takes similar tracks out of the next ones and forgets them. The one that plays stays.
    pub fn drop_similar(&mut self) -> Result<(), Error> {
        if self.current_track(|t| t.is_autoplay()) {
            self.clear_next_tracks();
            let len = self.get_context(ContextType::Autoplay)?.tracks.len();
            self.update_context_index(ContextType::Autoplay, len)?;
        } else {
            if !self.repeat_context() || self.fill_up_context == ContextType::Autoplay {
                self.end_with_list()?;
            }
            if self.active_context == ContextType::Autoplay {
                self.set_active_context(ContextType::Default);
                self.update_restrictions();
            }
            self.autoplay_context = None;
        }
        self.update_queue_revision();
        Ok(())
    }

    /// Plays `uri` like a track of the queue. The list goes on after the current track
    pub fn play_queued(&mut self, uri: &str) -> Result<(), Error> {
        let track = self.queued_track(uri)?;
        if let Some(before) = self.player_mut().track.take() {
            self.push_prev(before);
        }
        self.player_mut().index.clear();
        self.set_track(track);
        self.update_restrictions();
        Ok(())
    }

    /// A track by its uri, to be added to the queue
    pub fn queued_track(&self, uri: &str) -> Result<ProvidedTrack, Error> {
        let track = ContextTrack {
            uri: Some(uri.to_string()),
            ..Default::default()
        };
        let provider = Some(Provider::Queue);
        let uri = self.context_uri();
        let mut track = self.context_to_provided_track(&track, Some(uri), None, None, provider)?;
        track.set_from_queue(true);
        Ok(track)
    }

    /// The list is over, and the first one of these similar tracks plays
    pub fn play_similar(&mut self, uris: Vec<String>) -> Result<(), Error> {
        let context = Context {
            uri: Some(self.context_uri().clone()),
            pages: vec![uris.into()],
            ..Default::default()
        };
        self.update_context(context, ContextType::Autoplay)?;
        let ctx = self.get_context(ContextType::Autoplay)?;
        let first = ctx.tracks.first().cloned();
        let first = first.ok_or(StateError::ContextHasNoTracks)?;

        let len = self.get_context(ContextType::Default)?.tracks.len();
        self.update_context_index(ContextType::Default, len)?;
        self.update_context_index(ContextType::Autoplay, 1)?;
        if let Some(before) = self.player_mut().track.take() {
            self.push_prev(before);
        }
        self.clear_next_tracks();
        self.set_active_context(ContextType::Autoplay);
        self.fill_up_context = ContextType::Autoplay;
        self.player_mut().index.clear();
        self.set_track(first);
        self.fill_up_next_tracks()?;
        self.update_restrictions();
        Ok(())
    }

    fn position_of_next(&self, uri: Option<&str>, uid: Option<&str>) -> Option<usize> {
        let fits = |uri: Option<&str>, uid: Option<&str>| {
            self.next_tracks().iter().position(|t| {
                !t.is_hidden()
                    && !t.is_unavailable()
                    && uri.is_none_or(|uri| t.uri == uri)
                    && uid.is_none_or(|uid| t.uid == uid)
            })
        };
        // the uid of a queued track changes when another device sends the queue anew
        fits(uri, uid).or_else(|| uri.and_then(|_| fits(uri, None)))
    }

    /// Goes to one of the next tracks. Queued tracks stay the next ones when it is one of
    /// the list. `false` when it isn't one of the next tracks
    pub fn skip_to(&mut self, uri: &str, uid: Option<&str>) -> Result<bool, Error> {
        let Some(at) = self.position_of_next(Some(uri), uid) else {
            return Ok(false);
        };

        let mut kept = Vec::new();
        let wanted = self.next_tracks()[at].uid.clone();
        if self.next_tracks()[at].is_queue() {
            let track = self.next_tracks_mut().remove(at);
            self.next_tracks_mut().insert(0, track);
        } else {
            let queued = self.next_tracks().iter().take(at);
            let queued = queued.take_while(|t| t.is_queue()).count();
            kept.extend(self.next_tracks_mut().drain(..queued));
        }

        while self.next_track()?.is_some() {
            if self.current_track(|t| t.uri == uri && t.uid == wanted) {
                break;
            }
        }

        for track in kept.into_iter().rev() {
            self.next_tracks_mut().insert(0, track);
        }
        self.keep_overflow();
        self.update_queue_revision();
        Ok(true)
    }

    fn position_of_queued(&self, uid: &str) -> Result<usize, StateError> {
        self.next_tracks()
            .iter()
            .position(|t| t.is_queue() && t.uid == uid)
            .ok_or(StateError::NotInQueue)
    }

    /// Takes a track out of the queue
    pub fn remove_queued(&mut self, uid: &str) -> Result<(), Error> {
        let at = self.position_of_queued(uid)?;
        self.next_tracks_mut().remove(at);
        self.after_queue_change()
    }

    /// Moves a track of the queue in front of another one, or to its end
    pub fn move_queued(&mut self, uid: &str, before: Option<&str>) -> Result<(), Error> {
        let from = self.position_of_queued(uid)?;
        if let Some(before) = before {
            self.position_of_queued(before)?;
        }
        if before == Some(uid) {
            return Ok(());
        }

        let track = self.next_tracks_mut().remove(from);
        let to = match before {
            Some(before) => self.position_of_queued(before)?,
            None => self
                .next_tracks()
                .iter()
                .position(|t| !t.is_queue())
                .unwrap_or(self.next_tracks().len()),
        };
        self.next_tracks_mut().insert(to, track);
        self.after_queue_change()
    }

    /// Takes all tracks out of the queue
    pub fn clear_queue(&mut self) -> Result<(), Error> {
        self.next_tracks_mut().retain(|t| !t.is_queue());
        self.overflow.retain(|t| !t.is_queue());
        self.after_queue_change()
    }

    fn after_queue_change(&mut self) -> Result<(), Error> {
        if self.get_context(self.fill_up_context).is_ok() {
            self.fill_up_next_tracks()?;
        }
        self.update_queue_revision();
        Ok(())
    }

    pub fn preview_next_track(&mut self) -> Option<SpotifyUri> {
        let next = if self.repeat_track() {
            self.current_track(|t| &t.uri)
        } else {
            &self.next_tracks().first()?.uri
        };

        SpotifyUri::from_uri(next).ok()
    }

    pub fn has_next_tracks(&self, min: Option<usize>) -> bool {
        if let Some(min) = min {
            self.next_tracks().len() >= min
        } else {
            !self.next_tracks().is_empty()
        }
    }

    /// The next tracks that can be played, at most `max`
    pub fn next_shown(&self, max: usize) -> Vec<NextTrack> {
        self.next_tracks()
            .iter()
            .filter(|t| {
                t.uri.starts_with("spotify:track:") || t.uri.starts_with("spotify:episode:")
            })
            .take(max)
            .map(|t| NextTrack {
                uri: t.uri.clone(),
                uid: t.uid.clone(),
                from: TrackOrigin::of(t),
            })
            .collect()
    }

    /// The last track of the list that was the current one, when it is still in the list
    pub fn last_of_list(&self) -> Option<&ProvidedTrack> {
        self.last_of_list.as_ref()
    }

    pub fn recent_track_uris(&self) -> Vec<String> {
        let mut prev = self
            .prev_tracks()
            .iter()
            .map(|t| t.uri.clone())
            .collect::<Vec<_>>();

        prev.push(self.current_track(|t| t.uri.clone()));
        prev
    }

    pub fn mark_unavailable(&mut self, id: &SpotifyUri) -> Result<(), Error> {
        let uri = id.to_uri()?;
        self.overflow.retain(|t| t.uri != uri);

        debug!("marking {uri} as unavailable");

        let next_tracks = self.next_tracks_mut();
        while let Some(pos) = next_tracks.iter().position(|t| t.uri == uri) {
            let _ = next_tracks.remove(pos);
        }

        for next_track in next_tracks {
            Self::mark_as_unavailable_for_match(next_track, &uri)
        }

        let prev_tracks = self.prev_tracks_mut();
        while let Some(pos) = prev_tracks.iter().position(|t| t.uri == uri) {
            let _ = prev_tracks.remove(pos);
        }

        for prev_track in prev_tracks {
            Self::mark_as_unavailable_for_match(prev_track, &uri)
        }

        self.unavailable_uri.push(uri);
        self.fill_up_next_tracks()?;
        self.update_queue_revision();

        Ok(())
    }

    pub fn add_to_queue(&mut self, mut track: ProvidedTrack, rev_update: bool) {
        track.uid = format!("q{}", self.queue_count);
        self.queue_count += 1;

        track.set_provider(Provider::Queue);
        if !track.is_from_queue() {
            track.set_from_queue(true);
        }

        self.put_in_front(track);

        if rev_update {
            self.update_queue_revision();
        }
        self.update_restrictions();
    }
}
