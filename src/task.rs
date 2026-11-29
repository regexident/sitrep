//! A progress' associated task.

use std::borrow::Cow;

use crate::error::UpdateError;

/// A task's state.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default, Debug)]
#[repr(u8)]
pub enum State {
    /// A running task.
    #[default]
    Running,
    /// A paused task.
    Paused,
    /// A finished task.
    Finished,
    /// A cancelled task.
    Canceled,
}

/// A work task's completion.
///
/// A work task either has no completion data at all, has started without
/// knowing its total, or knows both its completed and total unit counts.
///
/// # Examples
///
/// ```
/// use sitrep::Completion;
///
/// let completion = Completion::Determinate {
///     completed: 3,
///     total: 4,
/// };
///
/// assert_eq!(completion.counts(), (3, 4));
/// assert_eq!(completion.fraction(), Some(0.75));
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default, Debug)]
pub enum Completion {
    /// No completion data is known.
    #[default]
    Indeterminate,
    /// Some work is complete, but the total is not known.
    Discovering {
        /// The number of completed units.
        completed: usize,
    },
    /// Both the completed and total unit counts are known.
    Determinate {
        /// The number of completed units.
        completed: usize,
        /// The total number of units.
        total: usize,
    },
}

impl Completion {
    /// Returns the completed and total unit counts.
    ///
    /// An unknown total is reported as `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::Completion;
    ///
    /// assert_eq!(Completion::Indeterminate.counts(), (0, 0));
    /// assert_eq!(Completion::Discovering { completed: 2 }.counts(), (2, 0));
    /// ```
    pub fn counts(&self) -> (usize, usize) {
        match *self {
            Self::Indeterminate => (0, 0),
            Self::Discovering { completed } => (completed, 0),
            Self::Determinate { completed, total } => (completed, total),
        }
    }

    /// Returns the completed fraction when the total is known and non-zero.
    ///
    /// The fraction never exceeds `1.0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::Completion;
    ///
    /// assert_eq!(Completion::Indeterminate.fraction(), None);
    /// assert_eq!(
    ///     Completion::Determinate { completed: 5, total: 4 }.fraction(),
    ///     Some(1.0)
    /// );
    /// ```
    pub fn fraction(&self) -> Option<f64> {
        match *self {
            Self::Determinate { completed, total } if total > 0 => {
                Some((completed as f64 / total as f64).min(1.0))
            }
            _ => None,
        }
    }

    /// Replaces the completed count while keeping a known total.
    pub(crate) fn with_completed(self, completed: usize) -> Self {
        match self {
            Self::Indeterminate | Self::Discovering { .. } => Self::Discovering { completed },
            Self::Determinate { total, .. } => Self::Determinate { completed, total },
        }
    }

    /// Makes the completion determinate while keeping the known completed count.
    pub(crate) fn with_total(self, total: usize) -> Self {
        let completed = match self {
            Self::Indeterminate => 0,
            Self::Discovering { completed } | Self::Determinate { completed, .. } => completed,
        };

        Self::Determinate { completed, total }
    }

    /// Adds to the completed count and promotes to discovering when needed.
    pub(crate) fn incremented_by(self, increment: usize) -> Self {
        let completed = self.counts().0.saturating_add(increment);

        self.with_completed(completed)
    }
}

/// A task's kind.
///
/// A work task owns its completion; a group task aggregates its children.
///
/// # Examples
///
/// ```
/// use sitrep::{Completion, Task, TaskKind};
///
/// assert_eq!(
///     Task::work(Completion::Indeterminate).kind,
///     TaskKind::Work(Completion::Indeterminate)
/// );
/// assert_eq!(Task::group().kind, TaskKind::Group);
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum TaskKind {
    /// A task that tracks its own completion.
    Work(Completion),
    /// A task that aggregates its children.
    Group,
}

/// The task associated with a given progress object.
///
/// # Examples
///
/// ```
/// use sitrep::{Completion, State, Task};
///
/// let task = Task::work(Completion::Determinate { completed: 1, total: 2 })
///     .label("loading")
///     .state(State::Paused);
///
/// assert_eq!(task.label.as_deref(), Some("loading"));
/// assert_eq!(task.state, State::Paused);
/// ```
#[derive(Clone, PartialEq, Debug)]
pub struct Task {
    /// The task's label.
    pub label: Option<Cow<'static, str>>,
    /// The task's state.
    pub state: State,
    /// The task's kind.
    pub kind: TaskKind,
}

impl Task {
    /// Creates a work task with `completion`.
    ///
    /// The task starts with no label and in the running state.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{Completion, Task, TaskKind};
    ///
    /// let task = Task::work(Completion::Discovering { completed: 1 });
    ///
    /// assert_eq!(
    ///     task.kind,
    ///     TaskKind::Work(Completion::Discovering { completed: 1 })
    /// );
    /// assert_eq!(task.label, None);
    /// ```
    pub fn work(completion: Completion) -> Self {
        Self {
            label: None,
            state: State::default(),
            kind: TaskKind::Work(completion),
        }
    }

    /// Creates a group task.
    ///
    /// The task starts with no label and in the running state.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{Task, TaskKind};
    ///
    /// let task = Task::group();
    ///
    /// assert_eq!(task.kind, TaskKind::Group);
    /// assert_eq!(task.label, None);
    /// ```
    pub fn group() -> Self {
        Self {
            label: None,
            state: State::default(),
            kind: TaskKind::Group,
        }
    }

    /// Builder-style method for setting the task's label.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{Completion, Task};
    ///
    /// let task = Task::work(Completion::Indeterminate).label("loading");
    ///
    /// assert_eq!(task.label.as_deref(), Some("loading"));
    /// ```
    pub fn label(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.label = Some(label.into());

        self
    }

    /// Builder-style method for setting the task's state.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{Completion, State, Task};
    ///
    /// let task = Task::work(Completion::Indeterminate).state(State::Paused);
    ///
    /// assert_eq!(task.state, State::Paused);
    /// ```
    pub fn state(mut self, state: State) -> Self {
        self.state = state;

        self
    }

    /// Applies `update`, rejecting a completion edit on a group task.
    ///
    /// Every change is applied only when the whole update is valid. Returns
    /// whether any value changed.
    pub(crate) fn apply(&mut self, update: TaskUpdate) -> Result<bool, UpdateError> {
        if update.completion.is_some() && self.kind == TaskKind::Group {
            return Err(UpdateError::NotWork);
        }

        let mut changed = false;

        if let Some(label) = update.label {
            changed |= self.replace_label(label);
        }

        if let Some(completion) = update.completion {
            changed |= self.change_completion(|_| completion)?;
        }

        if let Some(state) = update.state {
            changed |= self.replace_state(state);
        }

        Ok(changed)
    }

    /// Replaces the task's label with `label`.
    ///
    /// Returns whether the label changed.
    pub(crate) fn replace_label(&mut self, label: Option<Cow<'static, str>>) -> bool {
        let changed = self.label != label;

        self.label = label;

        changed
    }

    /// Replaces the task's state with `state`.
    ///
    /// Returns whether the state changed.
    pub(crate) fn replace_state(&mut self, state: State) -> bool {
        let changed = self.state != state;

        self.state = state;

        changed
    }

    /// Replaces a work task's completion with the result of `change`.
    ///
    /// `change` receives the current completion. Returns whether the
    /// completion changed.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotWork`] when the task is a group, in which
    /// case the task is left unchanged and `change` is not called.
    pub(crate) fn change_completion(
        &mut self,
        change: impl FnOnce(Completion) -> Completion,
    ) -> Result<bool, UpdateError> {
        let completion = match self.kind {
            TaskKind::Work(completion) => completion,
            TaskKind::Group => return Err(UpdateError::NotWork),
        };

        let next = change(completion);
        let changed = next != completion;

        self.kind = TaskKind::Work(next);

        Ok(changed)
    }
}

/// A batch of changes to a task.
///
/// Every field is optional: a `Some` value replaces the current value, while
/// `None` leaves the task unchanged. The label uses a nested option so that
/// `Some(None)` clears it.
///
/// # Examples
///
/// ```
/// use sitrep::{Completion, State, TaskUpdate};
///
/// let update = TaskUpdate::new()
///     .label(Some("loading".into()))
///     .completion(Completion::Determinate { completed: 1, total: 4 })
///     .state(State::Paused);
///
/// assert_eq!(update.label, Some(Some("loading".into())));
/// ```
#[derive(Clone, PartialEq, Default, Debug)]
pub struct TaskUpdate {
    /// The label to set, if any. `Some(None)` clears the label.
    pub label: Option<Option<Cow<'static, str>>>,
    /// The completion to set, if any.
    pub completion: Option<Completion>,
    /// The state to set, if any.
    pub state: Option<State>,
}

impl TaskUpdate {
    /// Creates an update that changes nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::TaskUpdate;
    ///
    /// let update = TaskUpdate::new();
    ///
    /// assert_eq!(update.label, None);
    /// assert_eq!(update.completion, None);
    /// assert_eq!(update.state, None);
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the label to apply.
    ///
    /// Passing `None` clears the label.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::TaskUpdate;
    ///
    /// let update = TaskUpdate::new().label(Some("loading".into()));
    ///
    /// assert_eq!(update.label, Some(Some("loading".into())));
    /// ```
    pub fn label(mut self, label: impl Into<Option<Cow<'static, str>>>) -> Self {
        self.label = Some(label.into());

        self
    }

    /// Sets the completion to apply.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{Completion, TaskUpdate};
    ///
    /// let update = TaskUpdate::new().completion(Completion::Discovering { completed: 1 });
    ///
    /// assert_eq!(update.completion, Some(Completion::Discovering { completed: 1 }));
    /// ```
    pub fn completion(mut self, completion: Completion) -> Self {
        self.completion = Some(completion);

        self
    }

    /// Sets the state to apply.
    ///
    /// # Examples
    ///
    /// ```
    /// use sitrep::{State, TaskUpdate};
    ///
    /// let update = TaskUpdate::new().state(State::Paused);
    ///
    /// assert_eq!(update.state, Some(State::Paused));
    /// ```
    pub fn state(mut self, state: State) -> Self {
        self.state = Some(state);

        self
    }
}
