//! A progress' associated task.

use std::borrow::Cow;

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

/// The task associated with a given progress object.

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
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Task {
    /// The task's label.
    pub label: Option<Cow<'static, str>>,
    /// The task's completed unit count.
    pub completed: usize,
    /// The task's total unit count.
    pub total: usize,
    /// The task's state.
    pub state: State,
}

impl Task {
    /// Builder-style method for setting the task's initial label.
    ///
    /// The default label is `None`.
    pub fn label(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Builder-style method for setting the task's initial completed unit count.
    ///
    /// The default completed unit count is `0`.
    pub fn completed(mut self, completed: usize) -> Self {
        self.completed = completed;
        self
    }

    /// Builder-style method for setting the task's initial total unit count.
    ///
    /// The default total unit count is `0`.
    ///
    /// A `self.total` of `0` results in an indeterminate task progress.
    pub fn total(mut self, total: usize) -> Self {
        self.total = total;
        self
    }

    // Returns the effective (completed, total) tuple.
    // Completed is clamped to not exceed total, and total is ensured to be at least completed.
    //
    // Regular arithmetic is safe here since we're only comparing two `usize` values,
    // not aggregating multiple values that could overflow.
    pub(crate) fn effective_discrete(&self) -> (usize, usize) {
        (
            self.completed.min(self.total),
            self.completed.max(self.total),
        )
    }
}
