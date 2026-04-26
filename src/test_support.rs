//! Test helpers for observing progress hints.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use crate::Observer;

/// Counts the number of times an observer was notified.
#[derive(Debug, Default)]
pub(crate) struct HintCounter {
    /// The number of notifications observed so far.
    count: AtomicUsize,
}

impl HintCounter {
    /// Creates a counter together with an observer that increments it.
    pub(crate) fn new() -> (Arc<Self>, Arc<dyn Observer>) {
        let counter = Arc::new(Self::default());
        let observer = Arc::<Self>::clone(&counter);

        (counter, observer)
    }

    /// Returns the number of notifications observed so far.
    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}

impl Observer for HintCounter {
    fn notify(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }
}
