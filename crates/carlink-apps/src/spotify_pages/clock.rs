//! The time a page has, and what is missing from it.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use carlink_core::{ServiceError, ServiceResult};

use super::{AlbumRecord, ArtistRecord, Catalog, Found, ShowRecord, TrackRecord, in_order};

/// The time a page has left, and whether anything is missing from it.
pub(super) struct Clock {
    pub(super) end: tokio::time::Instant,
    /// A request failed.
    gaps: AtomicBool,
    /// Another one did not.
    came: AtomicBool,
}

impl Clock {
    pub(super) fn of(limit: Duration) -> Self {
        Self {
            end: tokio::time::Instant::now() + limit,
            gaps: AtomicBool::new(false),
            came: AtomicBool::new(false),
        }
    }

    pub(super) fn is_over(&self) -> bool {
        tokio::time::Instant::now() >= self.end
    }

    /// What a page cannot do without.
    pub(super) async fn need<T>(
        &self,
        work: impl Future<Output = ServiceResult<T>>,
    ) -> ServiceResult<T> {
        tokio::time::timeout_at(self.end, work)
            .await
            .unwrap_or_else(|_| Err(ServiceError::timeout("Spotify did not answer in time")))
    }

    /// What a page can leave out.
    pub(super) async fn want<T: Default>(&self, work: impl Future<Output = ServiceResult<T>>) -> T {
        match self.need(work).await {
            Ok(got) => {
                self.came.store(true, Ordering::Relaxed);
                got
            }
            Err(e) => {
                tracing::debug!(kind = e.kind(), "part of a Spotify page is missing");
                self.gap();
                T::default()
            }
        }
    }

    /// The same for records, of which some requests may have failed.
    pub(super) async fn found<T>(
        &self,
        work: impl Future<Output = ServiceResult<Found<T>>>,
    ) -> Vec<T> {
        let found = self.want(async {
            let found = work.await?;
            Ok(Some(found))
        });
        let Some(found) = found.await else {
            return Vec::new();
        };
        if !found.whole {
            self.gap();
        }
        found.all
    }

    /// Something nice to know. The page is complete without it and does not wait long.
    pub(super) async fn ask<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = ServiceResult<T>>,
    ) -> Option<T> {
        let end = self.end.min(tokio::time::Instant::now() + limit);
        tokio::time::timeout_at(end, work).await.ok()?.ok()
    }

    pub(super) fn gap(&self) {
        self.gaps.store(true, Ordering::Relaxed);
    }

    pub(super) fn complete(&self) -> bool {
        !self.gaps.load(Ordering::Relaxed)
    }

    /// Everything that was wanted failed: this is no page, not even one with gaps.
    pub(super) fn check(&self) -> ServiceResult<()> {
        if self.complete() || self.came.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err(ServiceError::unavailable("Spotify did not answer"))
        }
    }

    pub(super) async fn tracks(&self, from: &dyn Catalog, uris: &[String]) -> Vec<TrackRecord> {
        if uris.is_empty() {
            return Vec::new();
        }
        in_order(uris, self.found(from.tracks(uris)).await, |t| &t.uri)
    }

    pub(super) async fn albums(&self, from: &dyn Catalog, uris: &[String]) -> Vec<AlbumRecord> {
        if uris.is_empty() {
            return Vec::new();
        }
        in_order(uris, self.found(from.albums(uris)).await, |a| &a.uri)
    }

    pub(super) async fn artists(&self, from: &dyn Catalog, uris: &[String]) -> Vec<ArtistRecord> {
        if uris.is_empty() {
            return Vec::new();
        }
        in_order(uris, self.found(from.artists(uris)).await, |a| &a.uri)
    }

    pub(super) async fn shows(&self, from: &dyn Catalog, uris: &[String]) -> Vec<ShowRecord> {
        if uris.is_empty() {
            return Vec::new();
        }
        in_order(uris, self.found(from.shows(uris)).await, |s| &s.uri)
    }
}
