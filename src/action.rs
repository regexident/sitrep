//! Actions a frontend may offer for a task.

use std::{
    borrow::Cow,
    collections::HashSet,
    fmt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Weak,
    },
};

use crate::{
    error::RequestError,
    graph::Topology,
    session::Session,
    sync_point::{self, SyncPoint},
    ProgressId,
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
/// let (progress, _reporter, _requester) =
///     Progress::new(Task::group(), Arc::new(NopObserver));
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
    /// let (progress, _reporter, _requester) =
    ///     Progress::new(Task::group(), Arc::new(NopObserver));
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

/// Selects the action a request targets.
///
/// A request can name a specific [`ActionId`] or an [`ActionKind`]. A kind is
/// resolved against the task when the request is admitted, so it always targets
/// the registration the task currently advertises for that kind.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{ActionKind, ActionSelector, NopObserver, Progress, Task};
///
/// let (progress, _reporter, _requester) =
///     Progress::new(Task::group(), Arc::new(NopObserver));
/// let id = progress.register_action(ActionKind::Cancel, || {});
///
/// let by_id = ActionSelector::from(id);
/// let by_kind = ActionSelector::from(ActionKind::Cancel);
///
/// assert!(matches!(by_id, ActionSelector::Id(_)));
/// assert!(matches!(by_kind, ActionSelector::Kind(ActionKind::Cancel)));
/// ```
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum ActionSelector {
    /// A specific registration identifier.
    Id(ActionId),
    /// The registration the task currently advertises for this kind.
    Kind(ActionKind),
}

impl From<ActionId> for ActionSelector {
    fn from(id: ActionId) -> Self {
        Self::Id(id)
    }
}

impl From<ActionKind> for ActionSelector {
    fn from(kind: ActionKind) -> Self {
        Self::Kind(kind)
    }
}

impl From<&ActionKind> for ActionSelector {
    fn from(kind: &ActionKind) -> Self {
        Self::Kind(kind.clone())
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
/// let (progress, reporter, _requester) =
///     Progress::new(Task::group(), Arc::new(NopObserver));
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

/// Requests registered actions of a progress graph.
///
/// A requester holds only a weak reference to its session, so it never keeps
/// the progress graph or its observer alive. After the last progress handle
/// drops, requests fail with [`RequestError::SessionClosed`].
///
/// Requests name either a specific registration by identifier or an action kind
/// that is resolved against the task on admission. A [`crate::Report`] may be
/// stale by the time a frontend submits a request, so admission checks that the
/// task is still reachable from the root and that the selected action is still
/// registered on that task.
#[derive(Clone)]
pub struct ActionRequester {
    /// The session whose actions may be requested.
    session: Weak<Session>,
}

impl ActionRequester {
    /// Creates a requester for `session`.
    pub(crate) fn new(session: Weak<Session>) -> Self {
        Self { session }
    }

    /// Requests `action` on `task`.
    ///
    /// `action` may be an [`ActionId`], targeting that registration exactly, or
    /// an [`ActionKind`], targeting whatever registration the task advertises
    /// for that kind when the request is admitted. Both are accepted through
    /// [`ActionSelector`].
    ///
    /// The handler runs synchronously on the calling thread, after every
    /// library lock is released and after the request stops holding the
    /// session. A handler may therefore re-enter the library. The handler runs
    /// at most once, and only for the registration that was live when the
    /// request was admitted.
    ///
    /// Dispatch never changes task state and never sends a hint. A handler
    /// signals the worker, and the worker publishes any state change through
    /// the ordinary update methods.
    ///
    /// # Errors
    ///
    /// Returns [`RequestError::SessionClosed`] when the progress session is
    /// closed, [`RequestError::TaskUnavailable`] when `task` is not reachable
    /// from the root, and [`RequestError::ActionUnavailable`] when `action` is
    /// not registered on `task` or the task does not advertise that kind.
    ///
    /// # Panics
    ///
    /// Propagates a panic from the handler.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::{
    ///     atomic::{AtomicUsize, Ordering},
    ///     Arc,
    /// };
    ///
    /// use sitrep::{ActionKind, NopObserver, Progress, Task};
    ///
    /// let (progress, _reporter, requester) =
    ///     Progress::new(Task::group(), Arc::new(NopObserver));
    ///
    /// let calls = Arc::new(AtomicUsize::new(0));
    /// let count = Arc::clone(&calls);
    /// let id = progress.register_action(ActionKind::Cancel, move || {
    ///     count.fetch_add(1, Ordering::SeqCst);
    /// });
    ///
    /// requester.request(progress.id(), id).unwrap();
    /// requester.request(progress.id(), ActionKind::Cancel).unwrap();
    ///
    /// assert_eq!(calls.load(Ordering::SeqCst), 2);
    /// ```
    pub fn request(
        &self,
        task: ProgressId,
        action: impl Into<ActionSelector>,
    ) -> Result<(), RequestError> {
        let selector = action.into();
        let session = self.session.upgrade().ok_or(RequestError::SessionClosed)?;

        let (handler, action) = session.graph.read(|topology| {
            let open = session.registry.lock().open;

            if !open {
                return Err(RequestError::SessionClosed);
            }

            if !reachable(topology, session.graph.root(), task) {
                return Err(RequestError::TaskUnavailable);
            }

            let action = match &selector {
                ActionSelector::Id(id) => *id,
                ActionSelector::Kind(kind) => topology
                    .entries
                    .get(&task)
                    .and_then(|entry| entry.node.find_action(kind))
                    .ok_or(RequestError::ActionUnavailable)?,
            };

            let registry = session.registry.lock();

            if !registry.open {
                return Err(RequestError::SessionClosed);
            }

            match registry.handlers.get(&action) {
                Some(registration) if registration.task == task => {
                    Ok((Arc::clone(&registration.handler), action))
                }
                _ => Err(RequestError::ActionUnavailable),
            }
        })?;

        drop(session);

        sync_point::hit(SyncPoint::HandlerClaimed(action));

        handler();

        Ok(())
    }
}

impl fmt::Debug for ActionRequester {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ActionRequester")
    }
}

/// Returns whether `task` is reachable from `root` by walking parent edges.
///
/// A node stays in the topology while a handle or another parent retains it,
/// so presence in the graph does not by itself make a task reachable.
fn reachable(topology: &Topology, root: ProgressId, task: ProgressId) -> bool {
    if !topology.entries.contains_key(&task) {
        return false;
    }

    let mut seen = HashSet::new();
    let mut pending = vec![task];

    while let Some(id) = pending.pop() {
        if id == root {
            return true;
        }

        if !seen.insert(id) {
            continue;
        }

        if let Some(entry) = topology.entries.get(&id) {
            pending.extend(entry.parents.iter().copied());
        }
    }

    false
}

#[cfg(test)]
mod tests;
