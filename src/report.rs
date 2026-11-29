//! A progress' report.

use std::{
    borrow::{Borrow, Cow},
    collections::HashMap,
    fmt,
    sync::Arc,
};

use crate::{
    action::{ActionDescriptor, ActionKind},
    graph::Graph,
    sync_point::{self, SyncPoint},
    task::{State, TaskKind},
    ProgressId,
};

/// A flat report of a progress graph.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{Completion, NopObserver, Progress, Task};
///
/// let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
/// let child = root
///     .add_child(
///         Task::work(Completion::Determinate {
///             completed: 1,
///             total: 4,
///         }),
///         1.0,
///     )
///     .unwrap();
///
/// let report = reporter.report();
///
/// assert_eq!(report.root, root.id());
/// assert_eq!(report.nodes.len(), 2);
/// assert_eq!(report.get(child.id()).unwrap().fraction, Some(0.25));
/// ```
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
    /// let (progress, reporter, _requester) = Progress::new(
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
    /// let (group, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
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
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{Completion, NopObserver, Progress, Task, TaskKind};
///
/// let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
/// let child = root
///     .add_child(
///         Task::work(Completion::Determinate {
///             completed: 1,
///             total: 4,
///         }),
///         1.0,
///     )
///     .unwrap();
///
/// let root_report = reporter.report().root().clone();
///
/// assert_eq!(root_report.kind, TaskKind::Group);
/// assert_eq!((root_report.completed, root_report.total), (1, 4));
/// assert_eq!(root_report.fraction, Some(0.25));
/// ```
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
    /// The actions the node's task advertises.
    pub actions: Vec<ActionDescriptor>,
}

impl NodeReport {
    /// Returns the action advertised for `kind`, if any.
    ///
    /// Actions match by slot: custom kinds with the same key match even when
    /// their labels differ.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{ActionKind, NopObserver, Progress, Task};
    ///
    /// let (progress, reporter, _requester) =
    ///     Progress::new(Task::group(), Arc::new(NopObserver));
    /// let id = progress.register_action(ActionKind::Cancel, || {});
    ///
    /// let report = reporter.report();
    ///
    /// assert_eq!(
    ///     report.root().get_action(ActionKind::Cancel).unwrap().id,
    ///     id
    /// );
    /// assert!(report.root().get_action(ActionKind::Pause).is_none());
    /// ```
    #[must_use]
    pub fn get_action(&self, kind: impl Borrow<ActionKind>) -> Option<&ActionDescriptor> {
        let kind = kind.borrow();

        self.actions
            .iter()
            .find(|action| action.kind.same_slot(kind))
    }
}

/// A weighted edge from a node to one of its children.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{Completion, Link, NopObserver, Progress, Task};
///
/// let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
/// let child = root
///     .add_child(Task::work(Completion::Indeterminate), 2.0)
///     .unwrap();
///
/// assert_eq!(
///     reporter.report().root().links,
///     vec![Link {
///         child: child.id(),
///         weight: 2.0,
///     }]
/// );
/// ```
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

/// Generates reports for a progress graph.
///
/// A reporter shares the session's graph but owns no writer handle, so it
/// stays usable after the last progress handle drops.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{Completion, NopObserver, Progress, Task};
///
/// let (progress, reporter, _requester) = Progress::new(
///     Task::work(Completion::Indeterminate),
///     Arc::new(NopObserver),
/// );
///
/// progress.set_label(Some("done".into()));
/// drop(progress);
///
/// assert_eq!(reporter.report().root().label.as_deref(), Some("done"));
/// ```
#[derive(Clone)]
pub struct Reporter {
    /// The graph reported on.
    graph: Arc<Graph>,
}

impl Reporter {
    pub(crate) fn new(graph: Arc<Graph>) -> Self {
        Self { graph }
    }

    /// Generates the full report for the progress graph.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (progress, reporter, _requester) = Progress::new(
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
        let root = self.graph.root();
        let captured = self
            .graph
            .read(|topology| topology.capture_post_order(root));

        let mut nodes: HashMap<ProgressId, NodeReport> = HashMap::with_capacity(captured.len());

        for captured in captured {
            let id = captured.node.id();

            sync_point::hit(SyncPoint::BeforeSample(id));

            let (task, actions) = captured.node.sample();

            let mut completed: usize = 0;
            let mut total: usize = 0;
            let mut fractions = Vec::with_capacity(captured.links.len());
            let mut links = Vec::with_capacity(captured.links.len());

            for (child, weight) in captured.links {
                let record = nodes
                    .get(&child)
                    .expect("a captured child is recorded before its parent");

                completed = completed.saturating_add(record.completed);
                total = total.saturating_add(record.total);
                fractions.push((record.fraction, weight));
                links.push(Link { child, weight });
            }

            let (completed, total, fraction) = match task.kind {
                TaskKind::Work(completion) => {
                    let (completed, total) = completion.counts();

                    (completed, total, completion.fraction())
                }
                TaskKind::Group => (completed, total, weighted_mean(fractions.into_iter())),
            };

            nodes.insert(
                id,
                NodeReport {
                    id,
                    label: task.label,
                    state: task.state,
                    kind: task.kind,
                    completed,
                    total,
                    fraction,
                    links,
                    actions,
                },
            );
        }

        Report { root, nodes }
    }
}

impl fmt::Debug for Reporter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Reporter")
            .field("root", &self.graph.root())
            .finish()
    }
}

#[cfg(test)]
mod tests;
