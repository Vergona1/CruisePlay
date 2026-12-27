use crate::{
    core::{Error, Session, error::ErrorKind},
    protocol::{
        autoplay_context_request::AutoplayContextRequest, context::Context,
        transfer_state::TransferState,
    },
    state::{ConnectState, context::ContextType},
};
use std::{
    cmp::PartialEq,
    collections::{HashMap, VecDeque},
    fmt::{Display, Formatter},
    hash::Hash,
    time::Duration,
};
use thiserror::Error as ThisError;
use tokio::time::{Instant, sleep_until, timeout};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
enum Resolve {
    Uri(String),
    Context(Context),
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(super) enum ContextAction {
    Append,
    Replace,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(super) struct ResolveContext {
    resolve: Resolve,
    fallback: Option<String>,
    update: ContextType,
    action: ContextAction,
}

impl ResolveContext {
    fn append_context(uri: impl Into<String>) -> Self {
        Self {
            resolve: Resolve::Uri(uri.into()),
            fallback: None,
            update: ContextType::Default,
            action: ContextAction::Append,
        }
    }

    pub fn from_uri(
        uri: impl Into<String>,
        fallback: impl Into<String>,
        update: ContextType,
        action: ContextAction,
    ) -> Self {
        let fallback_uri = fallback.into();
        Self {
            resolve: Resolve::Uri(uri.into()),
            fallback: (!fallback_uri.is_empty()).then_some(fallback_uri),
            update,
            action,
        }
    }

    pub fn from_context(context: Context, update: ContextType, action: ContextAction) -> Self {
        Self {
            resolve: Resolve::Context(context),
            fallback: None,
            update,
            action,
        }
    }

    /// the uri which should be used to resolve the context, might not be the context uri
    fn resolve_uri(&self) -> Option<&str> {
        // it's important to call this always, or at least for every ResolveContext
        // otherwise we might not even check if we need to fallback and just use the fallback uri
        match self.resolve {
            Resolve::Uri(ref uri) => ConnectState::valid_resolve_uri(uri),
            Resolve::Context(ref ctx) => {
                ConnectState::find_valid_uri(ctx.uri.as_deref(), ctx.pages.first())
            }
        }
        .or(self.fallback.as_deref())
    }

    /// the actual context uri
    fn context_uri(&self) -> &str {
        match self.resolve {
            Resolve::Uri(ref uri) => uri,
            Resolve::Context(ref ctx) => ctx.uri.as_deref().unwrap_or_default(),
        }
    }
}

impl Display for ResolveContext {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "resolve_uri: <{:?}>, context_uri: <{}>, update: <{:?}>",
            self.resolve_uri(),
            self.context_uri(),
            self.update,
        )
    }
}

#[derive(Debug, ThisError)]
enum ContextResolverError {
    #[error("no next context to resolve")]
    NoNext,
    #[error("tried appending context with {0} pages")]
    UnexpectedPagesSize(usize),
    #[error("tried resolving not allowed context: {0:?}")]
    NotAllowedContext(String),
}

impl From<ContextResolverError> for Error {
    fn from(value: ContextResolverError) -> Self {
        Error::failed_precondition(value)
    }
}

#[derive(Clone)]
pub struct ContextResolver {
    session: Session,
    /// what the requests of a test give, by their uri
    #[cfg(test)]
    pub answers: HashMap<String, Context>,
    /// and until when there is no answer to some
    #[cfg(test)]
    pub gaps: HashMap<String, Instant>,
    queue: VecDeque<ResolveContext>,
    unavailable_contexts: HashMap<ResolveContext, Instant>,
    /// how often the next page of the list did not come, and when it is asked for again
    missed: u32,
    retry_at: Option<Instant>,
    /// a page of this list did not come at once
    late: bool,
}

// time after which an unavailable context is retried
const RETRY_UNAVAILABLE: Duration = Duration::from_secs(3600);
// a page of the list that didn't come is asked for again after a while, each time a longer one
const RETRY_PAGE: Duration = Duration::from_secs(5);
const RETRY_PAGE_MAX: Duration = Duration::from_secs(60);
// without a network an answer might never come
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

impl ContextResolver {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            #[cfg(test)]
            answers: HashMap::new(),
            #[cfg(test)]
            gaps: HashMap::new(),
            queue: VecDeque::new(),
            unavailable_contexts: HashMap::new(),
            missed: 0,
            retry_at: None,
            late: false,
        }
    }

    pub fn add(&mut self, resolve: ResolveContext) {
        let is_list = resolve.update == ContextType::Default;
        if is_list && resolve.action == ContextAction::Replace {
            if self.missed > 0 {
                // the new list brings its own pages, and must not wait for one of the old
                self.queue.retain(|c| c.update != ContextType::Default);
                self.expect_next();
            }
            self.late = false;
        }

        let last_try = self.unavailable_contexts.get(&resolve).map(|i| i.elapsed());

        let last_try = if matches!(last_try, Some(last_try) if last_try > RETRY_UNAVAILABLE) {
            let _ = self.unavailable_contexts.remove(&resolve);
            debug!(
                "context was requested {}s ago, trying again to resolve the requested context",
                last_try.expect("checked by condition").as_secs()
            );
            None
        } else {
            last_try
        };

        if last_try.is_some() {
            debug!("tried loading unavailable context: {resolve}");
            return;
        } else if self.queue.contains(&resolve) {
            debug!("update for {resolve} is already added");
            return;
        } else {
            trace!(
                "added {} to resolver queue",
                resolve.resolve_uri().unwrap_or(resolve.context_uri())
            )
        }

        self.queue.push_back(resolve)
    }

    pub fn add_list(&mut self, resolve: Vec<ResolveContext>) {
        for resolve in resolve {
            // the list was asked for anew, and so are its pages
            self.unavailable_contexts.remove(&resolve);
            self.add(resolve)
        }
    }

    pub fn remove_used_and_invalid(&mut self) {
        if let Some((_, _, remove)) = self.find_next() {
            let _ = self.queue.drain(0..remove); // remove invalid
        }
        self.queue.pop_front(); // remove used
        self.expect_next();
    }

    fn expect_next(&mut self) {
        self.missed = 0;
        self.retry_at = None;
    }

    /// Keeps the next page of the list, which did not come, and asks for it again after a
    /// while. With `moved` that is also the list itself. `false` when it is no such page, or
    /// when there is no use in it.
    pub fn try_page_again(&mut self, why: &Error, moved: bool) -> bool {
        let is_page = matches!(self.find_next(), Some((next, _, _))
            if next.update == ContextType::Default
                && (moved || next.action == ContextAction::Append));
        let is_refused = matches!(
            why.kind,
            ErrorKind::NotFound
                | ErrorKind::PermissionDenied
                | ErrorKind::FailedPrecondition
                | ErrorKind::InvalidArgument
                | ErrorKind::OutOfRange
                | ErrorKind::Unimplemented
        );
        if !is_page || is_refused {
            return false;
        }
        let pause = RETRY_PAGE * 2u32.pow(self.missed.min(4));
        self.missed += 1;
        self.late = true;
        self.retry_at = Some(Instant::now() + pause.min(RETRY_PAGE_MAX));
        true
    }

    /// The next page of the list did not come yet when it was asked for.
    pub fn is_page_missed(&self) -> bool {
        self.missed > 0
    }

    /// Does not wait any longer before it asks for the missing page again.
    pub fn hurry(&mut self) {
        self.retry_at = None;
    }

    /// Nothing similar is to follow the list any more.
    pub fn remove_similar(&mut self) {
        self.queue.retain(|c| c.update != ContextType::Autoplay);
    }

    pub fn clear(&mut self) {
        self.queue = VecDeque::new();
        // one failed request must not keep a list from being played later
        self.unavailable_contexts.clear();
        self.expect_next();
        self.late = false;
    }

    /// Whether pages of the list are still to come after the next context.
    pub fn more_of_list(&self) -> bool {
        let of_list = |c: &&ResolveContext| c.update == ContextType::Default;
        self.queue.iter().filter(of_list).count() > 1
    }

    /// Whether the next context belongs to the default context.
    pub fn next_is_default(&self) -> bool {
        matches!(self.find_next(), Some((next, _, _)) if next.update == ContextType::Default)
    }

    fn find_next(&self) -> Option<(&ResolveContext, &str, usize)> {
        for idx in 0..self.queue.len() {
            let next = self.queue.get(idx)?;
            match next.resolve_uri() {
                None => {
                    warn!("skipped {idx} because of invalid resolve_uri: {next}");
                    continue;
                }
                Some(uri) => return Some((next, uri, idx)),
            }
        }
        None
    }

    pub fn has_next(&self) -> bool {
        self.find_next().is_some()
    }

    pub async fn get_next_context(
        &self,
        recent_track_uri: impl Fn() -> Vec<String>,
    ) -> Result<Context, Error> {
        let (next, resolve_uri, _) = self.find_next().ok_or(ContextResolverError::NoNext)?;

        if let Some(at) = self.retry_at {
            sleep_until(at).await;
        }

        #[cfg(test)]
        if let Some(answer) = self.answers.get(resolve_uri) {
            // a moment, as from a service that is near
            tokio::time::sleep(Duration::from_millis(5)).await;
            let gap = self.gaps.get(resolve_uri);
            if gap.is_some_and(|till| *till > Instant::now()) {
                return Err(Error::unavailable("no network"));
            }
            return Ok(answer.clone());
        }

        let late = |_| Error::deadline_exceeded("no answer to the request for a context");
        match next.update {
            ContextType::Default => {
                let asked = self.session.spclient().get_context(resolve_uri);
                let mut ctx = timeout(ANSWER_TIMEOUT, asked).await.map_err(late)?;
                if let Ok(ctx) = ctx.as_mut() {
                    ctx.uri = Some(next.context_uri().to_string());
                    ctx.url = ctx.uri.as_ref().map(|s| format!("context://{s}"));
                }

                ctx
            }
            ContextType::Autoplay => {
                if resolve_uri.contains("spotify:show:") || resolve_uri.contains("spotify:episode:")
                {
                    // autoplay is not supported for podcasts
                    Err(ContextResolverError::NotAllowedContext(
                        resolve_uri.to_string(),
                    ))?
                }

                let request = AutoplayContextRequest {
                    context_uri: Some(resolve_uri.to_string()),
                    recent_track_uri: recent_track_uri(),
                    ..Default::default()
                };
                let asked = self.session.spclient().get_autoplay_context(&request);
                timeout(ANSWER_TIMEOUT, asked).await.map_err(late)?
            }
        }
    }

    pub fn mark_next_unavailable(&mut self) {
        if let Some((next, _, _)) = self.find_next() {
            self.unavailable_contexts
                .insert(next.clone(), Instant::now());
        }
    }

    pub fn apply_next_context(
        &self,
        state: &mut ConnectState,
        mut context: Context,
    ) -> Result<Option<Vec<ResolveContext>>, Error> {
        let (next, _, _) = self.find_next().ok_or(ContextResolverError::NoNext)?;

        let remaining = match next.action {
            ContextAction::Append if next.update == ContextType::Autoplay => {
                state.add_similar(context.pages).map(|_| None)
            }
            ContextAction::Append if context.pages.len() == 1 => state
                .fill_context_from_page(context.pages.remove(0))
                .map(|_| None),
            ContextAction::Replace => {
                let remaining = state.update_context(context, next.update);
                if let Resolve::Context(ref ctx) = next.resolve {
                    state.merge_context(ctx.pages.clone().pop());
                }

                remaining
            }
            ContextAction::Append => {
                warn!("unexpected page size: {context:#?}");
                Err(ContextResolverError::UnexpectedPagesSize(context.pages.len()).into())
            }
        }?;

        Ok(remaining.map(|remaining| {
            remaining
                .into_iter()
                .map(ResolveContext::append_context)
                .collect::<Vec<_>>()
        }))
    }

    pub fn try_finish(
        &self,
        state: &mut ConnectState,
        transfer_state: &mut Option<TransferState>,
    ) -> bool {
        let (next, _, _) = match self.find_next() {
            None => return false,
            Some(next) => next,
        };

        // when there is only one update type, we are the last of our kind, so we should update the state
        if self
            .queue
            .iter()
            .filter(|resolve| resolve.update == next.update)
            .count()
            != 1
        {
            return false;
        }

        match (next.update, state.active_context) {
            (ContextType::Default, ContextType::Default) | (ContextType::Autoplay, _) => {
                debug!(
                    "last item of type <{:?}>, finishing state setup",
                    next.update
                );
            }
            (ContextType::Default, _) => {
                debug!("skipped finishing default, because it isn't the active context");
                return false;
            }
        }

        let res = if let Some(transfer_state) = transfer_state.take() {
            state.finish_transfer(transfer_state)
        } else if state.shuffling_context() && next.update == ContextType::Default {
            if self.late {
                // much may have been heard since, and that does not come again
                state.shuffle_rest()
            } else {
                state.shuffle_new()
            }
        } else if next.update == ContextType::Default
            && (next.action == ContextAction::Replace || !state.has_next_tracks(None))
        {
            // the track that plays stays, also when the list doesn't have it
            state.go_on_in_list()
        } else {
            state.fill_up_next_tracks()
        };

        if let Err(why) = res {
            error!("setup of state failed: {why}, last used resolve {next:#?}")
        }

        state.update_restrictions();
        state.update_queue_revision();

        true
    }
}
