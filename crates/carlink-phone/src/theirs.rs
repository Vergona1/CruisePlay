//! What the phone service keeps of each phone while it runs, and the work on the card for
//! it, which nobody waits for.

use std::sync::Arc;

use carlink_core::{ContactsRead, PhoneLists};
use tokio::sync::mpsc;

use crate::contacts::ContactBook;
use crate::phones::{Met, Phones};
use crate::photos::PhotoStore;

/// The lists of one phone.
#[derive(Debug, Default)]
pub(crate) struct Theirs {
    /// Its address in capitals, when known.
    pub address: Option<String>,
    /// `CallState::phone`. 0 while it was not here yet.
    pub number: u64,
    pub book: ContactBook,
    /// How the last read of the contacts ended, and when contacts came last.
    pub contacts: (ContactsRead, Option<u64>),
    /// Its one living store.
    pub store: Arc<PhotoStore>,
    /// Favourites and calls, while another phone is in use. In memory only.
    pub lists: PhoneLists,
}

/// Work on the card. One after the other, so that a list is never written before the
/// folder of its phone is there, nor an old list after a new one.
#[derive(Debug)]
pub(crate) enum Job {
    /// What is there of the phone of the last drive?
    Last,
    /// This phone has come.
    Meet(String),
    /// It has sent its contacts.
    Save(String, ContactBook),
}

/// What is stored of a phone.
#[derive(Debug)]
pub(crate) struct Stored {
    pub phone: String,
    /// Asked for before a phone was here.
    pub last: bool,
    pub met: Met,
}

/// Does the jobs until nobody gives any more.
pub(crate) fn keeper(phones: Arc<Phones>) -> (mpsc::UnboundedSender<Job>, mpsc::Receiver<Stored>) {
    let (jobs, mut todo) = mpsc::unbounded_channel();
    let (found, stored) = mpsc::channel(8);
    tokio::spawn(async move {
        while let Some(job) = todo.recv().await {
            let phones = Arc::clone(&phones);
            let work = tokio::task::spawn_blocking(move || work(&phones, job));
            match work.await {
                Ok(Some(answer)) => {
                    // The service can be over. What is to be saved is saved all the same.
                    let _ = found.send(answer).await;
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "contacts not read or saved"),
            }
        }
    });
    (jobs, stored)
}

fn work(phones: &Phones, job: Job) -> Option<Stored> {
    match job {
        Job::Last => {
            let (phone, met) = phones.last()?;
            tracing::info!(
                contacts = met.book.len(),
                "contacts of the last drive loaded"
            );
            Some(Stored {
                phone,
                last: true,
                met,
            })
        }
        Job::Meet(phone) => {
            let met = phones.meet(&phone);
            tracing::info!(
                contacts = met.book.len(),
                "stored contacts of the phone loaded"
            );
            Some(Stored {
                phone,
                last: false,
                met,
            })
        }
        Job::Save(phone, book) => {
            phones.save(&phone, &book);
            None
        }
    }
}
