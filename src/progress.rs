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
    session::{Registration, Session},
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

/// A progress handle.
///
/// Cloning a handle registers another writer in the progress' session and
/// keeps the node in its graph. The session releases its observer when the
/// last writer drops.
pub struct Progress {
    /// The node written through this handle.
    node: Arc<Node>,
    /// The graph shared by every handle in the session.
    graph: Arc<Graph>,
    /// The session shared by every handle in the graph.
    session: Arc<Session>,
}

impl Progress {
    /// Creates a progress for `task` and starts a session with `observer`.
    ///
    /// Returns the progress handle, a `Reporter` for the same graph, and an
    /// `ActionRequester` for the actions registered on the graph.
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
        let session = Session::new(observer, Arc::clone(&graph));
        let reporter = Reporter::new(Arc::clone(&graph));
        let requester = ActionRequester::new(Arc::downgrade(&session));

        let progress = Self {
            node,
            graph,
            session,
        };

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
        if !self.node.is_group() {
            return Err(GraphError::NotAGroup);
        }

        if !(weight.is_finite() && weight > 0.0) {
            return Err(GraphError::InvalidWeight);
        }

        let session = Arc::clone(&self.session);
        session.acquire_writer();

        let child = Self {
            node: self.graph.add_child(self.node.id(), task, weight),
            graph: Arc::clone(&self.graph),
            session,
        };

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
        if !self.node.is_group() {
            return Err(GraphError::NotAGroup);
        }

        if !(weight.is_finite() && weight > 0.0) {
            return Err(GraphError::InvalidWeight);
        }

        if !Arc::ptr_eq(&self.graph, &child.graph) {
            return Err(GraphError::ForeignNode);
        }

        if self.node.id() == child.node.id() {
            return Err(GraphError::SelfLink);
        }

        self.graph.link(self.node.id(), child.node.id(), weight)?;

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
        if !self.node.is_group() {
            return Err(GraphError::NotAGroup);
        }

        if !(weight.is_finite() && weight > 0.0) {
            return Err(GraphError::InvalidWeight);
        }

        if self.graph.set_link_weight(self.node.id(), child, weight)? {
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
        if !self.node.is_group() {
            return Err(GraphError::NotAGroup);
        }

        let (changed, pruned) = self.graph.unlink(self.node.id(), child)?;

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
        let handler: Arc<dyn Fn() + Send + Sync> = Arc::new(handler);

        let (id, retired) = self.node.edit(|data| {
            let id = ActionId::new_unique();

            let mut registry = self.session.registry.lock();
            let mut retired = Vec::new();

            if let Some(position) = data
                .actions
                .iter()
                .position(|action| action.kind.same_slot(&kind))
            {
                let action = data.actions.remove(position);

                if let Some(registration) = registry.handlers.remove(&action.id) {
                    retired.push(registration.handler);
                }
            }

            data.actions.push(ActionDescriptor {
                id,
                kind: kind.clone(),
            });

            if registry.open {
                registry.handlers.insert(
                    id,
                    Registration {
                        task: self.node.id(),
                        handler,
                    },
                );
            } else {
                retired.push(handler);
            }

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

            let mut registry = self.session.registry.lock();

            Some(
                registry
                    .handlers
                    .remove(&id)
                    .map(|registration| registration.handler),
            )
        });

        if let Some(handler) = removed {
            drop(handler);

            self.session.notify();
        }
    }

    /// Returns the associated unique ID.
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

        let changed = self.node.edit(|data| {
            let changed = data.task.label != label;

            data.task.label = label;

            changed
        });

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
        let changed = self.node.edit(|data| {
            let changed = data.task.state != state;

            data.task.state = state;

            changed
        });

        if changed {
            self.session.notify();
        }
    }

    fn change_completion(
        &self,
        change: impl FnOnce(Completion) -> Completion,
    ) -> Result<(), UpdateError> {
        let changed = self.node.edit(|data| {
            let completion = match data.task.kind {
                TaskKind::Work(completion) => completion,
                TaskKind::Group => return Err(UpdateError::NotWork),
            };

            let next = change(completion);
            let changed = next != completion;

            data.task.kind = TaskKind::Work(next);

            Ok(changed)
        })?;

        if changed {
            self.session.notify();
        }

        Ok(())
    }

    /// Removes the registrations of the pruned nodes and returns their handlers.
    ///
    /// The caller drops the returned handlers after every library lock is
    /// released.
    fn retire_registrations(&self, pruned: &[Arc<Node>]) -> Vec<Arc<dyn Fn() + Send + Sync>> {
        if pruned.is_empty() {
            return Vec::new();
        }

        let tasks: Vec<ProgressId> = pruned.iter().map(|node| node.id()).collect();

        self.session.retire(&tasks)
    }
}

impl Clone for Progress {
    fn clone(&self) -> Self {
        self.node.acquire_handle();
        self.session.acquire_writer();

        Self {
            node: Arc::clone(&self.node),
            graph: Arc::clone(&self.graph),
            session: Arc::clone(&self.session),
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        let last_handle = self.node.release_handle();

        self.session.release_writer();

        if last_handle {
            let pruned = self.graph.prune_unretained(self.node.id());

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

    #[doc(hidden)]
    pub struct NopObserver;

    impl Observer for NopObserver {
        fn notify(&self) {
            std::hint::black_box(());
        }
    }

    fn leaf_task() -> Task {
        Task::work(Completion::Determinate {
            completed: 0,
            total: 10,
        })
    }

    #[doc(hidden)]
    pub fn make_stand_alone() -> (Progress, Reporter, ActionRequester) {
        Progress::new(leaf_task(), Arc::new(NopObserver))
    }

    #[doc(hidden)]
    pub fn make_hierarchy() -> (Arc<Vec<Progress>>, Reporter, ActionRequester) {
        let (root, reporter, requester) = Progress::new(Task::group(), Arc::new(NopObserver));

        let mut leaves = Vec::with_capacity(100);

        for _ in 0..10 {
            let child = root
                .add_child(Task::group(), 1.0)
                .expect("a group accepts children");

            for _ in 0..10 {
                let leaf = child
                    .add_child(leaf_task(), 1.0)
                    .expect("a group accepts children");

                leaves.push(leaf);
            }
        }

        (Arc::new(leaves), reporter, requester)
    }

    #[doc(hidden)]
    pub fn make_shared_hierarchy() -> (Arc<Vec<Progress>>, Reporter, ActionRequester) {
        let (root, reporter, requester) = Progress::new(Task::group(), Arc::new(NopObserver));

        let mut groups = Vec::with_capacity(10);
        let mut leaves = Vec::with_capacity(100);

        for _ in 0..10 {
            let group = root
                .add_child(Task::group(), 1.0)
                .expect("a group accepts children");

            for _ in 0..10 {
                let leaf = group
                    .add_child(leaf_task(), 1.0)
                    .expect("a group accepts children");

                leaves.push(leaf);
            }

            groups.push(group);
        }

        for index in 0..groups.len() {
            let next = &groups[(index + 1) % groups.len()];

            for leaf in &leaves[index * 10..(index + 1) * 10] {
                next.link(leaf, 1.0)
                    .expect("a group links a leaf of the same session");
            }
        }

        (Arc::new(leaves), reporter, requester)
    }
}

#[cfg(test)]
mod tests;
