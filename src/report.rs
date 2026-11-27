//! A progress' report.

use std::{borrow::Cow, collections::HashMap, fmt, sync::Arc};

use crate::{
    progress::Node,
    task::{State, TaskKind},
    ProgressId,
};

/// A flat report of a progress tree.
#[derive(Clone, PartialEq, Debug)]
pub struct Report {
    /// The identifier of the reported root.
    pub root: ProgressId,
    /// The record of every node reachable from the root, keyed by identifier.
    pub nodes: HashMap<ProgressId, NodeReport>,
}

impl Report {
    /// Returns the root's record.
    ///
    /// # Panics
    ///
    /// Panics when the records omit the root, which the reporter never does.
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
    /// assert_eq!(reporter.report().root().id, progress.id());
    /// ```
    #[must_use]
    pub fn root(&self) -> &NodeReport {
        self.nodes
            .get(&self.root)
            .expect("a report always contains its root record")
    }

    /// Returns the record for `id` when it is reachable from the root.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (group, reporter) = Progress::new(Task::group(), Arc::new(NopObserver));
    ///
    /// let child = group
    ///     .add_child(Task::work(Completion::Indeterminate), 1.0)
    ///     .unwrap();
    ///
    /// assert!(reporter.report().get(child.id()).is_some());
    /// ```
    #[must_use]
    pub fn get(&self, id: ProgressId) -> Option<&NodeReport> {
        self.nodes.get(&id)
    }
}

/// The report of a single node.
#[derive(Clone, PartialEq, Debug)]
pub struct NodeReport {
    /// The node's identifier.
    pub id: ProgressId,
    /// The node's label.
    pub label: Option<Cow<'static, str>>,
    /// The node's state.
    pub state: State,
    /// The node's kind.
    pub kind: TaskKind,
    /// The number of accumulative completed units of work
    /// (i.e. including descendants' completed units).
    pub completed: usize,
    /// The number of accumulative total units of work
    /// (i.e. including descendants' total units).
    pub total: usize,
    /// The accumulative fraction of completed work, if the total is known.
    pub fraction: Option<f64>,
    /// The weighted edges from the node to its children.
    pub links: Vec<Link>,
}

/// A weighted edge from a node to one of its children.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Link {
    /// The child's identifier.
    pub child: ProgressId,
    /// The edge's weight.
    pub weight: f64,
}

/// Computes the weighted mean of the present fractions.
///
/// Weights are divided by the maximum participating weight before summing, so
/// that summing weights near `f64::MAX` stays finite. A missing fraction does
/// not participate. Returns `None` when no fraction participates.
pub(crate) fn weighted_mean(entries: impl Iterator<Item = (Option<f64>, f64)>) -> Option<f64> {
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
    /// assert_eq!(reporter.report().root().label.as_deref(), Some("loading"));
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
