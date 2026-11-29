//! A progress.

use std::{
    borrow::Cow,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use crate::{
    action::{ActionDescriptor, ActionId, ActionKind, ActionRequester},
    error::{GraphError, UpdateError},
    graph::{Graph, Node},
    observer::Observer,
    report::Reporter,
    session::{Handler, Session},
    sync_point::{self, SyncPoint},
    task::{Completion, State, Task, TaskUpdate},
};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

/// Allocates the next identifier from `counter`.
///
/// # Panics
///
/// Panics with `identifier space exhausted` when `counter` is `usize::MAX`,
/// leaving it unchanged, so an identifier is never issued twice.
// `fetch_update` is deprecated in favor of `try_update`, which is newer than
// the crate's minimum supported Rust version.
#[allow(deprecated)]
pub(crate) fn allocate_id(counter: &AtomicUsize) -> usize {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .unwrap_or_else(|_| panic!("identifier space exhausted"))
}

/// A progress' unique identifier.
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
///     .add_child(Task::work(Completion::Indeterminate), 1.0)
///     .unwrap();
///
/// let report = reporter.report();
///
/// assert_eq!(report.root, root.id());
/// assert_eq!(report.get(child.id()).unwrap().id, child.id());
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ProgressId(pub(crate) usize);

impl ProgressId {
    pub(crate) fn new_unique() -> Self {
        Self(allocate_id(&NEXT_ID))
    }

    /// Returns the raw internal identifier value.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (root, _reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    /// let first = root
    ///     .add_child(Task::work(Completion::Indeterminate), 1.0)
    ///     .unwrap();
    /// let second = root
    ///     .add_child(Task::work(Completion::Indeterminate), 1.0)
    ///     .unwrap();
    ///
    /// assert_ne!(first.id().as_raw(), second.id().as_raw());
    /// ```
    pub fn as_raw(&self) -> usize {
        self.0
    }
}

/// A progress handle.
///
/// Cloning a handle registers another writer in the progress' session and
/// keeps the node in its graph. The session releases its observer when the
/// last writer drops.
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
/// let clone = progress.clone();
///
/// clone.set_label(Some("shared".into()));
///
/// assert_eq!(clone.id(), progress.id());
/// assert_eq!(reporter.report().root().label.as_deref(), Some("shared"));
/// ```
pub struct Progress {
    /// The node written through this handle.
    node: Arc<Node>,
    /// The session shared by every handle in the graph.
    session: Arc<Session>,
}

impl Progress {
    /// Creates a progress for `task` and starts a session with `observer`.
    ///
    /// Returns the progress handle, a [`Reporter`] for the same graph, and an
    /// [`ActionRequester`] for the actions registered on the graph.
    ///
    /// # Panics
    ///
    /// Panics when every [`ProgressId`] value has been allocated in the
    /// process.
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
    pub fn new(task: Task, observer: Arc<dyn Observer>) -> (Self, Reporter, ActionRequester) {
        let (graph, node) = Graph::new(task);
        let reporter = Reporter::new(Arc::clone(&graph));
        let session = Session::new(observer, graph);
        let requester = ActionRequester::new(Arc::downgrade(&session.dispatch));

        let progress = Self { node, session };

        (progress, reporter, requester)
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
    /// # Panics
    ///
    /// Panics when every [`ProgressId`] value has been allocated in the
    /// process.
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
        self.require_group()?;
        validate_weight(weight)?;

        let session = Arc::clone(&self.session);
        session.acquire_writer();

        let graph = &session.dispatch.graph;
        let node = graph.add_child(self.node.id(), task, weight);

        let child = Self { node, session };

        child.session.notify();

        Ok(child)
    }

    /// Links `child` under this progress by an edge of `weight`.
    ///
    /// The child may already belong to another group in the same session.
    /// Linking sends one hint after the graph changes.
    ///
    /// # Errors
    ///
    /// Returns [`GraphError::NotAGroup`] when `self` is a work task,
    /// [`GraphError::InvalidWeight`] unless `weight` is finite and strictly
    /// positive, [`GraphError::ForeignNode`] when `child` belongs to another
    /// session, [`GraphError::SelfLink`] when `child` is `self`,
    /// [`GraphError::RootLink`] when `child` is the root,
    /// [`GraphError::DuplicateLink`] when the link already exists, and
    /// [`GraphError::Cycle`] when the link would create a cycle. A rejected
    /// call changes nothing and sends no hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    /// let left = root.add_child(Task::group(), 1.0).unwrap();
    /// let right = root.add_child(Task::group(), 1.0).unwrap();
    /// let work = left
    ///     .add_child(
    ///         Task::work(Completion::Determinate {
    ///             completed: 1,
    ///             total: 2,
    ///         }),
    ///         1.0,
    ///     )
    ///     .unwrap();
    ///
    /// right.link(&work, 3.0).unwrap();
    ///
    /// assert_eq!(
    ///     reporter.report().get(right.id()).unwrap().links[0].weight,
    ///     3.0
    /// );
    /// ```
    pub fn link(&self, child: &Progress, weight: f64) -> Result<(), GraphError> {
        self.require_group()?;
        validate_weight(weight)?;

        if !Arc::ptr_eq(&self.session, &child.session) {
            return Err(GraphError::ForeignNode);
        }

        if self.node.id() == child.node.id() {
            return Err(GraphError::SelfLink);
        }

        let graph = &self.session.dispatch.graph;

        graph.link(self.node.id(), child.node.id(), weight)?;

        self.session.notify();

        Ok(())
    }

    /// Sets the weight of the link from this progress to `child`.
    ///
    /// An unchanged weight is a no-op and sends no hint.
    ///
    /// # Errors
    ///
    /// Returns [`GraphError::NotAGroup`] when `self` is a work task,
    /// [`GraphError::InvalidWeight`] unless `weight` is finite and strictly
    /// positive, [`GraphError::UnknownNode`] when `child` is not in this
    /// session, and [`GraphError::MissingLink`] when no link to `child`
    /// exists. A rejected call changes nothing and sends no hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (group, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    /// let child = group
    ///     .add_child(Task::work(Completion::Indeterminate), 1.0)
    ///     .unwrap();
    ///
    /// group.set_link_weight(child.id(), 2.0).unwrap();
    ///
    /// assert_eq!(reporter.report().root().links[0].weight, 2.0);
    /// ```
    pub fn set_link_weight(&self, child: ProgressId, weight: f64) -> Result<(), GraphError> {
        self.require_group()?;
        validate_weight(weight)?;

        let graph = &self.session.dispatch.graph;

        if graph.set_link_weight(self.node.id(), child, weight)? {
            self.session.notify();
        }

        Ok(())
    }

    /// Removes the link from this progress to `child`.
    ///
    /// A task that loses its last incoming link stays in the graph while a
    /// handle keeps it alive, and can be linked again by the same identifier.
    /// A task left with no incoming link and no live handle is removed, along
    /// with any descendants the removal no longer retains. Removing the link
    /// leaves the child's own links untouched. A successful call sends one
    /// hint.
    ///
    /// # Errors
    ///
    /// Returns [`GraphError::NotAGroup`] when `self` is a work task, and
    /// [`GraphError::UnknownNode`] when `child` is not in this session. An
    /// absent link is a no-op. A rejected call changes nothing and sends no
    /// hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, NopObserver, Progress, Task};
    ///
    /// let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    ///
    /// let child = root
    ///     .add_child(Task::work(Completion::Indeterminate), 1.0)
    ///     .unwrap();
    ///
    /// root.unlink(child.id()).unwrap();
    ///
    /// assert!(reporter.report().root().links.is_empty());
    /// ```
    pub fn unlink(&self, child: ProgressId) -> Result<(), GraphError> {
        self.require_group()?;

        let graph = &self.session.dispatch.graph;
        let (changed, pruned) = graph.unlink(self.node.id(), child)?;

        let handlers = self.retire_registrations(&pruned);

        drop(handlers);
        drop(pruned);

        if changed {
            self.session.notify();
        }

        Ok(())
    }

    /// Registers `handler` for an action of `kind` on this task.
    ///
    /// A fresh [`ActionId`] is returned and advertised in the task's report.
    /// Registering a standard kind that the task already advertises, or a
    /// custom kind with the same key, replaces the earlier registration and
    /// its handler; the custom label does not distinguish registrations. A
    /// successful call sends one hint.
    ///
    /// A handler that strongly captures a `Progress` handle of the same
    /// session creates an ownership cycle that keeps the session open. The
    /// session therefore never releases the handler, so prefer signalling
    /// through an `Arc<AtomicBool>` or a channel sender shared with the
    /// frontend.
    ///
    /// # Panics
    ///
    /// Panics when every [`ActionId`] value has been allocated in the
    /// process.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::{
    ///     atomic::{AtomicBool, Ordering},
    ///     Arc,
    /// };
    ///
    /// use sitrep::{ActionKind, NopObserver, Progress, Task};
    ///
    /// let cancelled = Arc::new(AtomicBool::new(false));
    /// let flag = Arc::clone(&cancelled);
    ///
    /// let (progress, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    ///
    /// let id = progress.register_action(ActionKind::Cancel, move || {
    ///     flag.store(true, Ordering::SeqCst);
    /// });
    ///
    /// let actions = reporter.report().root().actions.clone();
    ///
    /// assert_eq!(actions[0].id, id);
    /// assert_eq!(actions[0].kind, ActionKind::Cancel);
    /// ```
    pub fn register_action(
        &self,
        kind: ActionKind,
        handler: impl Fn() + Send + Sync + 'static,
    ) -> ActionId {
        let handler: Handler = Arc::new(handler);

        let (id, retired) = self.node.edit(|data| {
            let id = ActionId::new_unique();

            let mut registry = self.session.dispatch.registry.lock();
            let mut retired = Vec::new();

            if let Some(position) = data
                .actions
                .iter()
                .position(|action| action.kind.same_slot(&kind))
            {
                let action = data.actions.remove(position);

                retired.extend(registry.remove(action.id));
            }

            data.actions.push(ActionDescriptor {
                id,
                kind: kind.clone(),
            });

            retired.extend(registry.register(id, self.node.id(), handler));

            (id, retired)
        });

        drop(retired);

        self.session.notify();

        id
    }

    /// Removes the action with `id` from this task.
    ///
    /// The registration is removed only when this task advertises `id`, so an
    /// identifier registered on another task is left untouched. A removed
    /// handler is dropped after every library lock is released. Removing an
    /// absent identifier changes nothing and sends no hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{ActionKind, NopObserver, Progress, Task};
    ///
    /// let (progress, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
    /// let id = progress.register_action(ActionKind::Pause, || {});
    ///
    /// progress.remove_action(id);
    ///
    /// assert!(reporter.report().root().actions.is_empty());
    /// ```
    pub fn remove_action(&self, id: ActionId) {
        let removed = self.node.edit(|data| {
            let position = data.actions.iter().position(|action| action.id == id)?;

            data.actions.remove(position);

            let mut registry = self.session.dispatch.registry.lock();

            Some(registry.remove(id))
        });

        if let Some(handler) = removed {
            drop(handler);

            self.session.notify();
        }
    }

    /// Returns the associated unique ID.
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
    /// assert_eq!(reporter.report().root, progress.id());
    /// ```
    pub fn id(&self) -> ProgressId {
        self.node.id()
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
    /// let (progress, reporter, _requester) = Progress::new(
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
        let changed = self.node.edit(|data| data.task.apply(update))?;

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
    /// let (progress, reporter, _requester) = Progress::new(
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

        let changed = self.node.edit(|data| data.task.replace_label(label));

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
    /// let (progress, _reporter, _requester) = Progress::new(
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
    /// let (progress, reporter, _requester) = Progress::new(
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
    /// let (progress, reporter, _requester) = Progress::new(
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
    /// let (progress, reporter, _requester) = Progress::new(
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
    /// let (progress, reporter, _requester) = Progress::new(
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
    /// let (progress, reporter, _requester) = Progress::new(
    ///     Task::work(Completion::Indeterminate),
    ///     Arc::new(NopObserver),
    /// );
    ///
    /// progress.set_state(State::Paused);
    ///
    /// assert_eq!(reporter.report().root().state, State::Paused);
    /// ```
    pub fn set_state(&self, state: State) {
        let changed = self.node.edit(|data| data.task.replace_state(state));

        if changed {
            self.session.notify();
        }
    }

    fn change_completion(
        &self,
        change: impl FnOnce(Completion) -> Completion,
    ) -> Result<(), UpdateError> {
        let changed = self.node.edit(|data| data.task.change_completion(change))?;

        if changed {
            self.session.notify();
        }

        Ok(())
    }

    /// Removes the registrations of the pruned nodes and returns their handlers.
    ///
    /// The caller drops the returned handlers after every library lock is
    /// released.
    fn retire_registrations(&self, pruned: &[Arc<Node>]) -> Vec<Handler> {
        if pruned.is_empty() {
            return Vec::new();
        }

        sync_point::hit(SyncPoint::NodesPruned);

        let tasks: Vec<ProgressId> = pruned.iter().map(|node| node.id()).collect();

        self.session.retire(&tasks)
    }

    /// Returns [`GraphError::NotAGroup`] unless the task is a group.
    fn require_group(&self) -> Result<(), GraphError> {
        if !self.node.is_group() {
            return Err(GraphError::NotAGroup);
        }

        Ok(())
    }
}

/// Returns [`GraphError::InvalidWeight`] unless `weight` is finite and strictly positive.
fn validate_weight(weight: f64) -> Result<(), GraphError> {
    if !(weight.is_finite() && weight > 0.0) {
        return Err(GraphError::InvalidWeight);
    }

    Ok(())
}

impl Clone for Progress {
    fn clone(&self) -> Self {
        self.node.acquire_handle();
        self.session.acquire_writer();

        Self {
            node: Arc::clone(&self.node),
            session: Arc::clone(&self.session),
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        let last_handle = self.node.release_handle();

        self.session.release_writer();

        if last_handle {
            let graph = &self.session.dispatch.graph;
            let pruned = graph.prune_unretained(self.node.id());

            let handlers = self.retire_registrations(&pruned);

            drop(handlers);
            drop(pruned);
        }
    }
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Progress")
            .field("id", &self.node.id())
            .finish()
    }
}

#[doc(hidden)]
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils {
    use super::*;

    use crate::observer::NopObserver;

    /// Number of groups the hierarchy fixtures place under the root.
    const GROUPS: usize = 10;

    /// Number of leaves each fixture group owns.
    const LEAVES_PER_GROUP: usize = 10;

    /// Total work of every fixture leaf.
    const LEAF_TOTAL: usize = 10;

    fn leaf_task() -> Task {
        Task::work(Completion::Determinate {
            completed: 0,
            total: LEAF_TOTAL,
        })
    }

    /// Adds `GROUPS` groups under `root`, each owning `LEAVES_PER_GROUP` leaves.
    ///
    /// Returns the groups and the leaves. The leaves of one group are contiguous, in group order.
    fn build_groups(root: &Progress) -> (Vec<Progress>, Vec<Progress>) {
        let mut groups = Vec::with_capacity(GROUPS);
        let mut leaves = Vec::with_capacity(GROUPS * LEAVES_PER_GROUP);

        for _ in 0..GROUPS {
            let group = root
                .add_child(Task::group(), 1.0)
                .expect("a group accepts children");

            for _ in 0..LEAVES_PER_GROUP {
                let leaf = group
                    .add_child(leaf_task(), 1.0)
                    .expect("a group accepts children");

                leaves.push(leaf);
            }

            groups.push(group);
        }

        (groups, leaves)
    }

    #[doc(hidden)]
    pub fn make_stand_alone() -> (Progress, Reporter, ActionRequester) {
        Progress::new(leaf_task(), Arc::new(NopObserver))
    }

    #[doc(hidden)]
    pub fn make_hierarchy() -> (Arc<Vec<Progress>>, Reporter, ActionRequester) {
        let (root, reporter, requester) = Progress::new(Task::group(), Arc::new(NopObserver));

        let (_groups, leaves) = build_groups(&root);

        (Arc::new(leaves), reporter, requester)
    }

    #[doc(hidden)]
    pub fn make_shared_hierarchy() -> (Arc<Vec<Progress>>, Reporter, ActionRequester) {
        let (root, reporter, requester) = Progress::new(Task::group(), Arc::new(NopObserver));

        let (groups, leaves) = build_groups(&root);

        for (index, chunk) in leaves.chunks(LEAVES_PER_GROUP).enumerate() {
            let next = &groups[(index + 1) % groups.len()];

            for leaf in chunk {
                next.link(leaf, 1.0)
                    .expect("a group links a leaf of the same session");
            }
        }

        (Arc::new(leaves), reporter, requester)
    }
}

#[cfg(test)]
mod tests;
