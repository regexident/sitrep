//! Actions a frontend may offer for a task.

use std::{
    borrow::Cow,
    sync::atomic::{AtomicUsize, Ordering},
};

/// The next identifier handed out to an action registration.
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

/// A registered action's unique identifier.
///
/// Identifiers are allocated from a global counter and never reused, so the
/// identifier of a removed registration never matches a later registration.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{ActionKind, NopObserver, Progress, Task};
///
/// let (progress, _reporter) = Progress::new(Task::group(), Arc::new(NopObserver));
///
/// let cancel = progress.register_action(ActionKind::Cancel, || {});
/// let pause = progress.register_action(ActionKind::Pause, || {});
///
/// assert!(cancel.as_raw() < pause.as_raw());
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct ActionId(pub(crate) usize);

impl ActionId {
    /// Allocates an identifier that no other registration has used.
    pub(crate) fn new_unique() -> Self {
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the raw internal identifier value.
    ///
    /// The value stays unique for the lifetime of the process, including after
    /// the registration is removed.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{ActionKind, NopObserver, Progress, Task};
    ///
    /// let (progress, _reporter) = Progress::new(Task::group(), Arc::new(NopObserver));
    /// let id = progress.register_action(ActionKind::Cancel, || {});
    ///
    /// println!("registered action {}", id.as_raw());
    /// ```
    pub fn as_raw(&self) -> usize {
        self.0
    }
}

/// The kind of an action a task advertises.
///
/// Each standard kind is unique per task. Custom kinds are unique per task by
/// their key; their label only affects presentation.
///
/// # Examples
///
/// ```
/// use sitrep::ActionKind;
///
/// let retry = ActionKind::Custom {
///     key: "retry".into(),
///     label: "Retry".into(),
/// };
///
/// assert_ne!(retry, ActionKind::Cancel);
/// ```
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum ActionKind {
    /// Requests cancellation of the task.
    Cancel,
    /// Requests pausing the task.
    Pause,
    /// Requests resuming the task.
    Resume,
    /// A frontend-defined action.
    Custom {
        /// The key that identifies the action slot on a task.
        key: Cow<'static, str>,
        /// The human-readable label shown for the action.
        label: Cow<'static, str>,
    },
}

impl ActionKind {
    /// Returns whether both kinds occupy the same slot on a task.
    ///
    /// A custom kind occupies the slot of its key, so two custom kinds with the
    /// same key match even when their labels differ.
    pub(crate) fn same_slot(&self, other: &Self) -> bool {
        if let (Self::Custom { key: left, .. }, Self::Custom { key: right, .. }) = (self, other) {
            return left == right;
        }

        matches!(
            (self, other),
            (Self::Cancel, Self::Cancel)
                | (Self::Pause, Self::Pause)
                | (Self::Resume, Self::Resume)
        )
    }
}

/// A task action and the identifier of its registration.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{ActionDescriptor, ActionKind, NopObserver, Progress, Task};
///
/// let (progress, reporter) = Progress::new(Task::group(), Arc::new(NopObserver));
/// let id = progress.register_action(ActionKind::Cancel, || {});
///
/// assert_eq!(
///     reporter.report().root().actions,
///     vec![ActionDescriptor {
///         id,
///         kind: ActionKind::Cancel,
///     }],
/// );
/// ```
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct ActionDescriptor {
    /// The identifier of the registration that handles the action.
    pub id: ActionId,
    /// The action's kind.
    pub kind: ActionKind,
}
