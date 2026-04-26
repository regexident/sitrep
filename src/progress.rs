//! A progress.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Weak,
    },
};

use parking_lot::RwLock;

use crate::{
    event::Event,
    report::Report,
    task::{State, Task},
    UpdateEvent,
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

/// Types for observing events of a progress.
pub trait Observer: Send + Sync {
    /// Observes an event emitted by a progress.
    fn observe(&self, event: Event);
}

/// Types for generating progress reports.
pub trait Reporter: Send + Sync {
    /// Generates the full report for a progress.
    #[must_use]
    fn report(self: &Arc<Self>) -> Report;
}

/// The progress' state.
struct ProgressState {
    /// An associated task.
    task: Task,
    /// The progress tree's `Observer`.
    ///
    /// All progresses in a progress tree share the same observer.
    observer: Arc<dyn Observer>,
}

/// The progress' relationships.
struct ProgressRelationships {
    /// The progress' parent progress, if there is one.
    parent: Weak<Progress>,
    /// The progress' child progresses, if there are any.
    children: HashMap<ProgressId, Arc<Progress>>,
}

/// A progress.
pub struct Progress {
    /// The progress' unique identifier.
    id: ProgressId,
    /// The progress' relationships.
    relationships: RwLock<ProgressRelationships>,
    /// The progress' state.
    state: RwLock<ProgressState>,
}

impl Progress {
    /// Creates a progress object for the given `task`,
    /// emitting relevant events to `observer`.
    ///
    /// Returned are the progress itself, as well as a `Reporter`
    /// which is used on the receiving end of the channel for obtaining reports.
    pub fn new(task: Task, observer: Arc<dyn Observer>) -> (Arc<Self>, Weak<impl Reporter>) {
        let parent = Weak::new();

        let progress = Self::new_impl(task, parent, observer);
        let reporter = Arc::downgrade(&progress);

        (progress, reporter)
    }

    /// Creates a progress object for the given `task` as a sub-progress of `parent`,
    /// emitting relevant events to `observer`.
    ///
    /// Returned are the progress itself, as well as a `Reporter`
    /// which is used on the receiving end of the channel for obtaining reports.
    pub fn new_with_parent(task: Task, parent: &Arc<Self>) -> Arc<Self> {
        let observer = parent.state.read().observer.clone();

        let child = Self::new_impl(task, Arc::downgrade(parent), observer);

        parent
            .relationships
            .write()
            .children
            .insert(child.id(), Arc::clone(&child));

        let parent_state = parent.state.read();

        parent.emit_update_event(&*parent_state.observer, parent.id);

        child
    }

    fn new_impl(task: Task, parent: Weak<Self>, observer: Arc<dyn Observer>) -> Arc<Self> {
        let id = ProgressId::new_unique();
        let children = HashMap::new();

        let relationships = RwLock::new(ProgressRelationships { parent, children });

        let state = RwLock::new(ProgressState { task, observer });

        Arc::new(Self {
            id,
            relationships,
            state,
        })
    }

    /// Returns the progress' parent, or `None` if `self` has no parent.
    #[must_use]
    pub fn parent(self: &Arc<Self>) -> Option<Arc<Self>> {
        self.relationships.read().parent.upgrade()
    }

    /// Returns the progress' children.
    pub fn children(self: &Arc<Self>) -> impl Iterator<Item = Arc<Self>> {
        self.relationships
            .read()
            .children
            .values()
            .map(Arc::clone)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Returns the child with the given `id` within the tree, or `None` if it doesn't exist.
    pub fn child(self: &Arc<Self>, id: ProgressId) -> Option<Arc<Progress>> {
        self.relationships.read().children.get(&id).cloned()
    }

    /// Returns the associated unique ID.
    pub fn id(&self) -> ProgressId {
        self.id
    }

    /// Sets the task's label to `label`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn set_label(self: &Arc<Self>, label: impl Into<Option<Cow<'static, str>>>) {
        self.update(|task| task.label = label.into());
    }

    /// Returns the task's label.
    #[must_use]
    pub fn label(self: &Arc<Self>) -> Option<Cow<'static, str>> {
        self.state.read().task.label.clone()
    }

    /// Increments the task's completed unit count by `1`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn increment_completed(self: &Arc<Self>) {
        self.update(|task| task.completed += 1);
    }

    /// Increments the task's completed unit count by `increment`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn increment_completed_by(self: &Arc<Self>, increment: usize) {
        self.update(|task| task.completed += increment);
    }

    /// Sets the task's completed unit count to `completed`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn set_completed(self: &Arc<Self>, completed: usize) {
        self.update(|task| task.completed = completed);
    }

    /// Returns the task's completed unit count.
    #[must_use]
    pub fn completed(self: &Arc<Self>) -> usize {
        self.state.read().task.completed
    }

    /// Sets the task's total unit count to `total`.
    ///
    /// A `self.total` of `0` results in an indeterminate task progress.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn set_total(self: &Arc<Self>, total: usize) {
        self.update(|task| task.total = total);
    }

    /// Returns the task's total unit count.
    #[must_use]
    pub fn total(self: &Arc<Self>) -> usize {
        self.state.read().task.total
    }

    /// Sets the task's state to `state`.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use the `update(…)` method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn set_state(self: &Arc<Self>, state: State) {
        self.update(|task| task.state = state);
    }

    /// Returns the task's state.
    #[must_use]
    pub fn state(self: &Arc<Self>) -> State {
        self.state.read().task.state
    }

    /// Updates the associated task, emitting a corresponding event afterwards.
    ///
    /// # Performance
    ///
    /// When making multiple changes prefer to use this method over multiple
    /// individual calls to setters as those would emit one event per setter call,
    /// while `progress.update(|task| … )` only emits a single event at the very end.
    pub fn update(self: &Arc<Self>, update_task: impl FnOnce(&mut Task)) {
        update_task(&mut self.state.write().task);

        self.emit_update_event(&*self.state.read().observer, self.id);
    }

    fn emit_update_event(self: &Arc<Self>, observer: &dyn Observer, id: ProgressId) {
        observer.observe(Event::Update(UpdateEvent { id }));
    }

    fn report(&self) -> Report {
        let subreports: Vec<_> = self
            .relationships
            .read()
            .children
            .values()
            .map(|progress| progress.report())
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

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let relationships = self.relationships.read();

        let parent = relationships.parent.upgrade().map(|parent| parent.id());
        let children: Vec<&ProgressId> = relationships.children.keys().collect();

        f.debug_struct("Progress")
            .field("id", &self.id)
            .field("parent", &parent)
            .field("children", &children)
            .field("report", &self.report())
            .finish()
    }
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
        fn observe(&self, event: Event) {
            std::hint::black_box(event);
        }
    }

    #[doc(hidden)]
    pub fn make_stand_alone(
        observer: Option<Arc<dyn Observer>>,
    ) -> (Arc<Progress>, Weak<impl Reporter>) {
        let observer = observer.unwrap_or_else(|| Arc::new(NopObserver));
        Progress::new(Task::default(), observer)
    }

    #[doc(hidden)]
    pub fn make_hierarchy() -> (Arc<Vec<Arc<Progress>>>, Weak<impl Reporter>) {
        let (parent, reporter) = Progress::new(Task::default(), Arc::new(NopObserver));

        let mut progresses = vec![Arc::clone(&parent)];

        for _ in 1..=10 {
            let child = Progress::new_with_parent(Task::default(), &parent);
            progresses.push(Arc::clone(&child));

            for _ in 1..=10 {
                let grandchild = Progress::new_with_parent(Task::default(), &child);
                progresses.push(Arc::clone(&grandchild));
            }
        }

        let progresses = Arc::new(progresses);

        (progresses, reporter)
    }
}

#[cfg(test)]
mod tests;
