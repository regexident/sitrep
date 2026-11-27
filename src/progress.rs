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
    error::{GraphError, UpdateError},
    observer::Observer,
    report::{weighted_mean, Link, NodeReport, Report, Reporter},
    session::Session,
    task::{Completion, State, Task, TaskKind, TaskUpdate},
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
    /// The node's child nodes and the weights of the edges to them.
    children: HashMap<ProgressId, (Arc<Node>, f64)>,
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
        let mut nodes = HashMap::new();
        let root = self.report_into(&mut nodes);

        Report { root, nodes }
    }

    /// Records this node and its descendants in `nodes` and returns this node's ID.
    fn report_into(&self, nodes: &mut HashMap<ProgressId, NodeReport>) -> ProgressId {
        let children: Vec<_> = self
            .relationships
            .read()
            .children
            .iter()
            .map(|(id, (node, weight))| (*id, Arc::clone(node), *weight))
            .collect();

        let mut completed: usize = 0;
        let mut total: usize = 0;
        let mut fractions = Vec::with_capacity(children.len());
        let mut links = Vec::with_capacity(children.len());

        for (id, node, weight) in children {
            node.report_into(nodes);

            let child = &nodes[&id];

            completed = completed.saturating_add(child.completed);
            total = total.saturating_add(child.total);
            fractions.push((child.fraction, weight));
            links.push(Link { child: id, weight });
        }

        let (label, state, kind) = {
            let state = self.state.read();

            (state.task.label.clone(), state.task.state, state.task.kind)
        };

        let (completed, total, fraction) = match kind {
            TaskKind::Work(completion) => {
                let (completed, total) = completion.counts();

                (completed, total, completion.fraction())
            }
            TaskKind::Group => (completed, total, weighted_mean(fractions.into_iter())),
        };

        nodes.insert(
            self.id,
            NodeReport {
                id: self.id,
                label,
                state,
                kind,
                completed,
                total,
                fraction,
                links,
            },
        );

        self.id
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
    pub fn new(task: Task, observer: Arc<dyn Observer>) -> (Self, Reporter) {
        let session = Session::new(observer);
        let node = Node::new(task);
        let reporter = Reporter::new(Arc::clone(&node));

        let progress = Self { node, session };

        (progress, reporter)
    }

    /// Adds `task` as a child reached by an edge of `weight`.
    ///
    /// The new handle joins this progress' session and shares its observer.
    ///
    /// # Errors
    ///
    /// Returns [`GraphError::NotAGroup`] when `self` is a work task, and
    /// [`GraphError::InvalidWeight`] unless `weight` is finite and strictly
    /// positive. A rejected call changes nothing and sends no hint.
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
    ///     .add_child(
    ///         Task::work(Completion::Determinate {
    ///             completed: 1,
    ///             total: 2,
    ///         }),
    ///         1.0,
    ///     )
    ///     .unwrap();
    ///
    /// assert_eq!(child.id(), reporter.report().root().links[0].child);
    /// ```
    pub fn add_child(&self, task: Task, weight: f64) -> Result<Self, GraphError> {
        let kind = self.node.state.read().task.kind;

        if kind != TaskKind::Group {
            return Err(GraphError::NotAGroup);
        }

        if !(weight.is_finite() && weight > 0.0) {
            return Err(GraphError::InvalidWeight);
        }

        let session = Arc::clone(&self.session);
        session.acquire_writer();

        let child = Self {
            node: Node::new(task),
            session,
        };

        self.node
            .relationships
            .write()
            .children
            .insert(child.id(), (Arc::clone(&child.node), weight));

        child.session.notify();

        Ok(child)
    }

    /// Returns the associated unique ID.
    pub fn id(&self) -> ProgressId {
        self.node.id
    }

    /// Applies `update` to the task and notifies the observer when a value changes.
    ///
    /// The whole batch applies under one node lock, and a rejected batch
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when `update` sets a completion on a
    /// group task.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{
    ///     Completion, NopObserver, Progress, State, Task, TaskUpdate,
    /// };
    ///
    /// let (progress, reporter) = Progress::new(
    ///     Task::work(Completion::Indeterminate),
    ///     Arc::new(NopObserver),
    /// );
    ///
    /// progress
    ///     .update(
    ///         TaskUpdate::new()
    ///             .label(Some("loading".into()))
    ///             .completion(Completion::Determinate {
    ///                 completed: 1,
    ///                 total: 4,
    ///             })
    ///             .state(State::Paused),
    ///     )
    ///     .unwrap();
    ///
    /// let report = reporter.report();
    ///
    /// assert_eq!(report.root().label.as_deref(), Some("loading"));
    /// assert_eq!(report.root().fraction, Some(0.25));
    /// assert_eq!(report.root().state, State::Paused);
    /// ```
    pub fn update(&self, update: TaskUpdate) -> Result<(), UpdateError> {
        let changed = {
            let mut state = self.node.state.write();

            state.task.apply(update)?
        };

        if changed {
            self.session.notify();
        }

        Ok(())
    }

    /// Sets the task's label, notifying the observer when it changes.
    ///
    /// Passing `None` clears the label.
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
    pub fn set_label(&self, label: impl Into<Option<Cow<'static, str>>>) {
        let label = label.into();

        let changed = {
            let mut state = self.node.state.write();

            let changed = state.task.label != label;

            state.task.label = label;

            changed
        };

        if changed {
            self.session.notify();
        }
    }

    /// Sets the task's completion, notifying the observer when it changes.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group. A rejected
    /// call changes nothing and sends no hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (progress, _reporter) = Progress::new(
    ///     Task::work(Completion::Indeterminate),
    ///     Arc::new(NopObserver),
    /// );
    ///
    /// progress
    ///     .set_completion(Completion::Determinate {
    ///         completed: 1,
    ///         total: 4,
    ///     })
    ///     .unwrap();
    /// ```
    pub fn set_completion(&self, completion: Completion) -> Result<(), UpdateError> {
        self.change_completion(|_| completion)
    }

    /// Sets the task's completed unit count, notifying the observer when it changes.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group. A rejected
    /// call changes nothing and sends no hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (progress, reporter) = Progress::new(
    ///     Task::work(Completion::Discovering { completed: 1 }),
    ///     Arc::new(NopObserver),
    /// );
    ///
    /// progress.set_completed(2).unwrap();
    ///
    /// assert_eq!(reporter.report().root().completed, 2);
    /// ```
    pub fn set_completed(&self, completed: usize) -> Result<(), UpdateError> {
        self.change_completion(|completion| completion.with_completed(completed))
    }

    /// Sets the task's total unit count, notifying the observer when it changes.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group. A rejected
    /// call changes nothing and sends no hint.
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
    /// progress.set_total(4).unwrap();
    ///
    /// assert_eq!(reporter.report().root().total, 4);
    /// ```
    pub fn set_total(&self, total: usize) -> Result<(), UpdateError> {
        self.change_completion(|completion| completion.with_total(total))
    }

    /// Increments the task's completed unit count by `1`.
    ///
    /// An indeterminate task becomes discovering.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group. A rejected
    /// call changes nothing and sends no hint.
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
    /// progress.increment_completed().unwrap();
    ///
    /// assert_eq!(reporter.report().root().completed, 1);
    /// ```
    pub fn increment_completed(&self) -> Result<(), UpdateError> {
        self.change_completion(|completion| completion.incremented_by(1))
    }

    /// Increments the task's completed unit count by `increment`.
    ///
    /// The count saturates at `usize::MAX`. An indeterminate task becomes
    /// discovering.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group. A rejected
    /// call changes nothing and sends no hint.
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
    /// progress.increment_completed_by(5).unwrap();
    ///
    /// assert_eq!(reporter.report().root().completed, 5);
    /// ```
    pub fn increment_completed_by(&self, increment: usize) -> Result<(), UpdateError> {
        self.change_completion(|completion| completion.incremented_by(increment))
    }

    /// Sets the task's state, notifying the observer when it changes.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, State, Task};
    ///
    /// let (progress, reporter) = Progress::new(
    ///     Task::work(Completion::Indeterminate),
    ///     Arc::new(NopObserver),
    /// );
    ///
    /// progress.set_state(State::Paused);
    ///
    /// assert_eq!(reporter.report().root().state, State::Paused);
    /// ```
    pub fn set_state(&self, state: State) {
        let changed = {
            let mut node_state = self.node.state.write();

            let changed = node_state.task.state != state;

            node_state.task.state = state;

            changed
        };

        if changed {
            self.session.notify();
        }
    }

    fn change_completion(
        &self,
        change: impl FnOnce(Completion) -> Completion,
    ) -> Result<(), UpdateError> {
        let changed = {
            let mut state = self.node.state.write();

            let completion = match state.task.kind {
                TaskKind::Work(completion) => completion,
                TaskKind::Group => return Err(UpdateError::NotWork),
            };

            let next = change(completion);
            let changed = next != completion;

            state.task.kind = TaskKind::Work(next);

            changed
        };

        if changed {
            self.session.notify();
        }

        Ok(())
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

        Progress::new(Task::work(Completion::Indeterminate), observer)
    }

    #[doc(hidden)]
    pub fn make_hierarchy() -> (Arc<Vec<Progress>>, Reporter) {
        let (root, reporter) = Progress::new(Task::group(), Arc::new(NopObserver));

        let mut leaves = Vec::new();

        for _ in 1..=10 {
            let child = root
                .add_child(Task::group(), 1.0)
                .expect("a group accepts children");

            for _ in 1..=10 {
                let leaf = child
                    .add_child(Task::work(Completion::Indeterminate), 1.0)
                    .expect("a group accepts children");

                leaves.push(leaf);
            }
        }

        (Arc::new(leaves), reporter)
    }
}

#[cfg(test)]
mod tests;
