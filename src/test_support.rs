//! Shared helpers and fixtures for the crate's unit tests.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use crate::{Completion, Link, Observer};

/// Asserts that `actual` holds a fraction within `1e-12` of `expected`.
pub(crate) fn assert_fraction(actual: Option<f64>, expected: f64) {
    let actual = actual.expect("expected a fraction");

    assert!(
        (actual - expected).abs() <= 1e-12,
        "expected {expected}, got {actual}"
    );
}

/// Returns a copy of `links` ordered by child identifier.
pub(crate) fn sorted_links(links: &[Link]) -> Vec<Link> {
    let mut links = links.to_vec();

    links.sort_by_key(|link| link.child);

    links
}

/// Returns a determinate completion of `completed` out of `total`.
pub(crate) fn determinate(completed: usize, total: usize) -> Completion {
    Completion::Determinate { completed, total }
}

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
