//! A progress.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use parking_lot::RwLock;

use crate::{
    observer::Observer,
    report::{Report, Reporter},
    session::Session,
    task::{State, Task},
};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

/// A progress' unique identifier.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ProgressId(pub(crate) usize);

impl ProgressId {
    pub(crate) fn new_unique() -> Self {
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the raw internal identifier value.
    pub fn as_raw(&self) -> usize {
        self.0
    }
}

/// The state of a node.
pub(crate) struct NodeState {
    /// An associated task.
    task: Task,
}

/// The relationships of a node.
pub(crate) struct Relationships {
    /// The node's child nodes, if there are any.
    children: HashMap<ProgressId, Arc<Node>>,
}

/// A node in a progress tree.
pub(crate) struct Node {
    /// The node's unique identifier.
    id: ProgressId,
    /// The node's relationships.
    relationships: RwLock<Relationships>,
    /// The node's state.
    state: RwLock<NodeState>,
}

impl Node {
    fn new(task: Task) -> Arc<Self> {
        let id = ProgressId::new_unique();

        let relationships = RwLock::new(Relationships {
            children: HashMap::new(),
        });

        let state = RwLock::new(NodeState { task });

        Arc::new(Self {
            id,
            relationships,
            state,
        })
    }

    pub(crate) fn id(&self) -> ProgressId {
        self.id
    }

    pub(crate) fn report(&self) -> Report {
        let subreports: Vec<_> = self
            .relationships
            .read()
            .children
            .values()
            .map(|node| node.report())
            .collect();

        let progress_id = self.id;

        let (own_completed, own_total, label, state) = {
            let task = &self.state.read().task;
            let (completed, total) = task.effective_discrete();
            let label = task.label.clone();
            let state = task.state;
            (completed, total, label, state)
        };

        // Use saturating arithmetic to prevent overflow when aggregating child progress.
        // Individual task values are bounded by `usize::MAX`, but the sum of all children
        // could theoretically overflow. Saturating at `usize::MAX` is semantically correct.
        let (completed, total): (usize, usize) = subreports
            .iter()
            .map(|report| report.discrete())
            .fold((own_completed, own_total), |sum, item| {
                (sum.0.saturating_add(item.0), sum.1.saturating_add(item.1))
            });

        Report::new(progress_id, label, completed, total, state, subreports)
    }
}

/// A progress handle.
///
/// Cloning a handle registers another writer in the progress' session. The
/// session releases its observer when the last writer drops.
pub struct Progress {
    /// The node written through this handle.
    node: Arc<Node>,
    /// The session shared by every handle in the tree.
    session: Arc<Session>,
}

impl Progress {
    /// Creates a progress for `task` and starts a session with `observer`.
    ///
    /// Returns the progress handle and a `Reporter` for the same tree.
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
    pub fn new(task: Task, observer: Arc<dyn Observer>) -> (Self, Reporter) {
        let session = Session::new(observer);
        let node = Node::new(task);
        let reporter = Reporter::new(Arc::clone(&node));

        let progress = Self { node, session };

        (progress, reporter)
    }

    /// Creates a progress for `task` as a child of `parent`.
    ///
    /// The new handle joins the parent's session and shares its observer.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{NopObserver, Progress, Task};
    ///
    /// let (parent, _reporter) = Progress::new(Task::default(), Arc::new(NopObserver));
    /// let child = Progress::new_with_parent(Task::default(), &parent);
    ///
    /// assert_ne!(child.id(), parent.id());
    /// ```
    pub fn new_with_parent(task: Task, parent: &Self) -> Self {
        let session = Arc::clone(&parent.session);
        session.acquire_writer();

        let child = Self {
            node: Node::new(task),
            session,
        };

        parent
            .node
            .relationships
            .write()
            .children
            .insert(child.id(), Arc::clone(&child.node));

        child.session.notify();

        child
    }

    /// Returns the associated unique ID.
    pub fn id(&self) -> ProgressId {
        self.node.id
    }

    /// Sets the task's label to `label`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn set_label(&self, label: impl Into<Option<Cow<'static, str>>>) {
        self.update(|task| task.label = label.into());
    }

    /// Increments the task's completed unit count by `1`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn increment_completed(&self) {
        self.update(|task| task.completed += 1);
    }

    /// Increments the task's completed unit count by `increment`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn increment_completed_by(&self, increment: usize) {
        self.update(|task| task.completed += increment);
    }

    /// Sets the task's completed unit count to `completed`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn set_completed(&self, completed: usize) {
        self.update(|task| task.completed = completed);
    }

    /// Sets the task's total unit count to `total`.
    ///
    /// A `self.total` of `0` results in an indeterminate task progress.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn set_total(&self, total: usize) {
        self.update(|task| task.total = total);
    }

    /// Sets the task's state to `state`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn set_state(&self, state: State) {
        self.update(|task| task.state = state);
    }

    /// Updates the associated task, notifying its observer afterwards.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use this method over multiple
    /// individual calls to setters as those would emit one hint per setter call,
    /// while `progress.update(|task| … )` only emits a single hint at the very end.
    pub fn update(&self, update_task: impl FnOnce(&mut Task)) {
        {
            let mut state = self.node.state.write();
            update_task(&mut state.task);
        }

        self.session.notify();
    }
}

impl Clone for Progress {
    fn clone(&self) -> Self {
        self.session.acquire_writer();

        Self {
            node: Arc::clone(&self.node),
            session: Arc::clone(&self.session),
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.session.release_writer();
    }
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Progress")
            .field("id", &self.node.id)
            .finish()
    }
}

/// Types for generating progress reports.
pub trait Reporter: Send + Sync {
    /// Generates the full report for a progress.
    #[must_use]
    fn report(self: &Arc<Self>) -> Report;
}

impl Reporter for Progress {
    fn report(self: &Arc<Self>) -> Report {
        use std::ops::Deref;

        self.deref().report()
    }
}

#[doc(hidden)]
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils {
    use super::*;

    #[doc(hidden)]
    pub struct NopObserver;

    impl Observer for NopObserver {
        fn notify(&self) {
            std::hint::black_box(());
        }
    }

    #[doc(hidden)]
    pub fn make_stand_alone(observer: Option<Arc<dyn Observer>>) -> (Progress, Reporter) {
        let observer = observer.unwrap_or_else(|| Arc::new(NopObserver));

        Progress::new(Task::default(), observer)
    }

    #[doc(hidden)]
    pub fn make_hierarchy() -> (Arc<Vec<Progress>>, Reporter) {
        let (parent, reporter) = Progress::new(Task::default(), Arc::new(NopObserver));

        let mut progresses = vec![parent.clone()];

        for _ in 1..=10 {
            let child = Progress::new_with_parent(Task::default(), &parent);
            progresses.push(child.clone());

            for _ in 1..=10 {
                let grandchild = Progress::new_with_parent(Task::default(), &child);
                progresses.push(grandchild);
            }
        }

        let progresses = Arc::new(progresses);

        (progresses, reporter)
    }
}

#[cfg(test)]
mod tests;
