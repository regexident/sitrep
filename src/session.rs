//! A writer session shared by a progress tree.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use parking_lot::Mutex;

use crate::observer::Observer;

/// Tracks the writers of a progress tree and owns its observer.
///
/// The observer is released when the writer count transitions to zero.
/// Calls into the observer happen after every library lock is released, so an
/// observer may re-enter the writer without deadlocking.
pub(crate) struct Session {
    /// The number of live progress handles in the session.
    writers: AtomicUsize,
    /// The shared observer, present until the last writer drops.
    observer: Mutex<Option<Arc<dyn Observer>>>,
}

impl Session {
    /// Creates a session whose first writer is the calling handle.
    pub(crate) fn new(observer: Arc<dyn Observer>) -> Arc<Self> {
        Arc::new(Self {
            writers: AtomicUsize::new(1),
            observer: Mutex::new(Some(observer)),
        })
    }

    /// Registers one additional writer handle.
    pub(crate) fn acquire_writer(&self) {
        self.writers.fetch_add(1, Ordering::Relaxed);
    }

    /// Releases one writer handle.
    ///
    /// When the last writer is released the observer is taken out under the
    /// registry lock and dropped only after that lock is released.
    pub(crate) fn release_writer(&self) {
        if self.writers.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }

        let observer = {
            let mut observer = self.observer.lock();
            observer.take()
        };

        drop(observer);
    }

    /// Signals the observer that a fresh report may differ.
    ///
    /// The registry lock is released before the observer runs. A closed
    /// session ignores the hint.
    pub(crate) fn notify(&self) {
        let observer = self.observer.lock().clone();

        if let Some(observer) = observer {
            observer.notify();
        }
    }
}
