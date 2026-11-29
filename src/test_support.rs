//! Shared helpers and fixtures for the crate's unit tests.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use crate::{Completion, Link, Observer, Progress, Reporter, Task};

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

/// A diamond-shaped graph in which one task is shared by two groups.
pub(crate) struct SharedGraph {
    /// Counts the notifications sent by the graph's session.
    pub(crate) observer: Arc<HintCounter>,
    /// Reports on the graph.
    pub(crate) reporter: Reporter,
    /// The group at the top of the graph.
    pub(crate) root: Progress,
    /// The group with weight `1.0` under `root`, which owns `shared`.
    pub(crate) left: Progress,
    /// The group with weight `3.0` under `root`, which links `shared` and owns `cover`.
    pub(crate) right: Progress,
    /// The task at `3/10` that is a child of both `left` and `right`, each with weight `1.0`.
    pub(crate) shared: Progress,
    /// The task at `1/1` under `right` with weight `3.0`.
    pub(crate) cover: Progress,
}

/// Builds a [`SharedGraph`] observed by a fresh [`HintCounter`].
pub(crate) fn shared_graph() -> SharedGraph {
    let (observer, erased_observer) = HintCounter::new();
    let (root, reporter, _requester) = Progress::new(Task::group(), erased_observer);
    let left = root.add_child(Task::group(), 1.0).unwrap();
    let right = root.add_child(Task::group(), 3.0).unwrap();
    let shared = left.add_child(Task::work(determinate(3, 10)), 1.0).unwrap();

    right.link(&shared, 1.0).unwrap();

    let cover = right.add_child(Task::work(determinate(1, 1)), 3.0).unwrap();

    SharedGraph {
        observer,
        reporter,
        root,
        left,
        right,
        shared,
        cover,
    }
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
