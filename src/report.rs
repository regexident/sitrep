//! A progress' report.

use std::{borrow::Cow, fmt, sync::Arc};

use crate::{progress::Node, task::State, ProgressId};

/// A progress' report.
#[derive(Clone, PartialEq, Debug)]
pub struct Report {
    /// The associated progress' identifier.
    pub progress_id: ProgressId,
    /// The associated progress' label.
    pub label: Option<Cow<'static, str>>,
    /// The number of accumulative completed units of work
    /// (i.e. including sub-reports' completed units).
    pub completed: usize,
    /// The number of accumulative total units of work
    /// (i.e. including sub-reports' total units).
    pub total: usize,
    /// A fractional representation of accumulative progress
    /// (i.e. including sub-reports) within range of `0.0..=1.0`.
    pub fraction: f64,
    /// A boolean value that indicates whether the tracked progress is indeterminate.
    pub is_indeterminate: bool,
    /// The associated progress' state.
    pub state: State,
    /// The reports of the associated progress' children.
    pub subreports: Vec<Report>,
}

impl Report {
    pub(crate) fn new(
        progress_id: ProgressId,
        label: Option<Cow<'static, str>>,
        completed: usize,
        total: usize,
        state: State,
        subreports: Vec<Report>,
    ) -> Self {
        let completed = Self::completed(completed, total);
        let total = Self::total(completed, total);
        let fraction = Self::fraction(completed, total);
        let is_indeterminate = Self::is_indeterminate(completed, total);

        Self {
            progress_id,
            label,
            completed,
            total,
            fraction,
            is_indeterminate,
            state,
            subreports,
        }
    }

    fn completed(completed: usize, total: usize) -> usize {
        completed.min(total)
    }

    fn total(completed: usize, total: usize) -> usize {
        completed.max(total)
    }

    fn fraction(completed: usize, total: usize) -> f64 {
        match (completed, total) {
            (0, 0) => 0.0,
            (_, 0) => 1.0,
            (completed, total) => 1.0 * (completed as f64) / (total as f64),
        }
    }

    fn is_indeterminate(completed: usize, total: usize) -> bool {
        (completed == 0) && (total == 0)
    }

    pub(crate) fn discrete(&self) -> (usize, usize) {
        (self.completed, self.total)
    }
}

/// Generates reports for a progress tree.
///
/// A reporter owns readable node data but not the writer session, so it stays
/// usable after the last progress handle drops.
#[derive(Clone)]
pub struct Reporter {
    /// The root node reported on.
    root: Arc<Node>,
}

impl Reporter {
    pub(crate) fn new(root: Arc<Node>) -> Self {
        Self { root }
    }

    /// Generates the full report for the progress tree.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{NopObserver, Progress, Task};
    ///
    /// let (progress, reporter) = Progress::new(Task::default(), Arc::new(NopObserver));
    ///
    /// progress.set_label(Some("loading".into()));
    ///
    /// assert_eq!(reporter.report().label.as_deref(), Some("loading"));
    /// ```
    #[must_use]
    pub fn report(&self) -> Report {
        self.root.report()
    }
}

impl fmt::Debug for Reporter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Reporter")
            .field("root", &self.root.id())
            .finish()
    }
}
