//! A progress' report.

use std::{borrow::Cow, fmt, sync::Arc};

use crate::{
    progress::Node,
    task::{State, TaskKind},
    ProgressId,
};

/// A progress' report.
#[derive(Clone, PartialEq, Debug)]
pub struct Report {
    /// The associated progress' identifier.
    pub progress_id: ProgressId,
    /// The associated progress' label.
    pub label: Option<Cow<'static, str>>,
    /// The associated progress' state.
    pub state: State,
    /// The associated progress' kind.
    pub kind: TaskKind,
    /// The number of accumulative completed units of work
    /// (i.e. including sub-reports' completed units).
    pub completed: usize,
    /// The number of accumulative total units of work
    /// (i.e. including sub-reports' total units).
    pub total: usize,
    /// The accumulative fraction of completed work, if the total is known.
    pub fraction: Option<f64>,
    /// The reports of the associated progress' children.
    pub subreports: Vec<Report>,
}

impl Report {
    pub(crate) fn new(
        progress_id: ProgressId,
        label: Option<Cow<'static, str>>,
        state: State,
        kind: TaskKind,
        subreports: Vec<(Report, f64)>,
    ) -> Self {
        let (completed, total, fraction) = match kind {
            TaskKind::Work(completion) => {
                let (completed, total) = completion.counts();

                (completed, total, completion.fraction())
            }
            TaskKind::Group => {
                let mut completed: usize = 0;
                let mut total: usize = 0;

                for (report, _) in &subreports {
                    completed = completed.saturating_add(report.completed);
                    total = total.saturating_add(report.total);
                }

                let fraction = weighted_mean(
                    subreports
                        .iter()
                        .map(|(report, weight)| (report.fraction, *weight)),
                );

                (completed, total, fraction)
            }
        };

        Self {
            progress_id,
            label,
            state,
            kind,
            completed,
            total,
            fraction,
            subreports: subreports.into_iter().map(|(report, _)| report).collect(),
        }
    }
}

/// Computes the weighted mean of the present fractions.
///
/// Weights are divided by the maximum participating weight before summing, so
/// that summing weights near `f64::MAX` stays finite. A missing fraction does
/// not participate. Returns `None` when no fraction participates.
fn weighted_mean(entries: impl Iterator<Item = (Option<f64>, f64)>) -> Option<f64> {
    let participating: Vec<(f64, f64)> = entries
        .filter_map(|(fraction, weight)| fraction.map(|fraction| (fraction, weight)))
        .collect();

    if participating.is_empty() {
        return None;
    }

    let max_weight = participating
        .iter()
        .map(|(_, weight)| *weight)
        .fold(0.0, f64::max);

    let mut weighted_sum = 0.0;
    let mut total_weight = 0.0;

    for (fraction, weight) in participating {
        let normalized_weight = weight / max_weight;

        weighted_sum += fraction * normalized_weight;
        total_weight += normalized_weight;
    }

    Some((weighted_sum / total_weight).clamp(0.0, 1.0))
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
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (progress, reporter) = Progress::new(
    ///     Task::work(Completion::Indeterminate),
    ///     Arc::new(NopObserver),
    /// );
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

#[cfg(test)]
mod tests;
