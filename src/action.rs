//! Actions a frontend may offer for a task.

use std::{
    borrow::Cow,
    fmt,
    sync::{atomic::AtomicUsize, Arc, Weak},
};

use parking_lot::Mutex;

use crate::{
    error::RequestError,
    graph::Node,
    progress::allocate_id,
    session::{Dispatch, Handler, Registry},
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
        Self(allocate_id(&NEXT_ID))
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
    /// let cancel = progress.register_action(ActionKind::Cancel, || {});
    /// let pause = progress.register_action(ActionKind::Pause, || {});
    ///
    /// assert_ne!(cancel.as_raw(), pause.as_raw());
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
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{ActionKind, NopObserver, Progress, RequestError, Task};
///
/// let (progress, _reporter, requester) = Progress::new(Task::group(), Arc::new(NopObserver));
/// let task = progress.id();
/// let cancel = progress.register_action(ActionKind::Cancel, || {});
///
/// assert_eq!(requester.request(task, cancel), Ok(()));
///
/// drop(progress);
///
/// assert_eq!(
///     requester.request(task, cancel),
///     Err(RequestError::SessionClosed)
/// );
/// ```
#[derive(Clone)]
pub struct ActionRequester {
    /// The graph and registry of the session whose actions may be requested.
    dispatch: Weak<Dispatch>,
}

impl ActionRequester {
    /// Creates a requester that resolves requests against `dispatch`.
    pub(crate) fn new(dispatch: Weak<Dispatch>) -> Self {
        Self { dispatch }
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
    /// at most once, and only for the registration the task advertises when the
    /// request claims it.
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
    /// not registered on `task`, when the task does not advertise that kind, or
    /// when the task leaves the graph before its handler is claimed.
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
        let dispatch = self.dispatch.upgrade().ok_or(RequestError::SessionClosed)?;

        if !dispatch.registry.lock().is_open() {
            return Err(RequestError::SessionClosed);
        }

        let node = dispatch.graph.read(|topology| {
            if !topology.is_reachable(dispatch.graph.root(), task) {
                return Err(RequestError::TaskUnavailable);
            }

            Ok(Arc::clone(
                topology
                    .node(task)
                    .expect("a reachable task is in the topology"),
            ))
        })?;

        let (handler, action) = claim(&node, &selector, &dispatch.registry)?;

        drop(node);
        drop(dispatch);

        sync_point::hit(SyncPoint::HandlerClaimed(action));

        handler();

        Ok(())
    }
}

/// Resolves `selector` against `node`'s advertised actions and claims its
/// handler from `registry` under one node data lock.
///
/// The registry is locked after node data. Holding the data lock across both
/// steps keeps a concurrent registration from retiring the resolved identifier
/// before it is claimed.
///
/// # Errors
///
/// Returns [`RequestError::ActionUnavailable`] when a kind selector matches no
/// advertised action, when the claim finds no matching registration, or when
/// `node` was pruned from the topology, even before its registrations are
/// retired. Returns [`RequestError::SessionClosed`] when the registry is
/// closed.
fn claim(
    node: &Node,
    selector: &ActionSelector,
    registry: &Mutex<Registry>,
) -> Result<(Handler, ActionId), RequestError> {
    let (handler, action) = node.with_data(|data| {
        let action = match selector {
            ActionSelector::Id(id) => *id,
            ActionSelector::Kind(kind) => data
                .actions
                .iter()
                .find(|action| action.kind.same_slot(kind))
                .map(|action| action.id)
                .ok_or(RequestError::ActionUnavailable)?,
        };

        registry
            .lock()
            .claim(action, node.id())
            .map(|handler| (handler, action))
    })?;

    // Pruning marks the node under the topology write guard before retirement
    // takes the registry lock, so a claim that wins the race against
    // retirement still sees the mark. The handler drops here, outside every
    // library lock.
    if node.is_removed() {
        drop(handler);

        return Err(RequestError::ActionUnavailable);
    }

    Ok((handler, action))
}

impl fmt::Debug for ActionRequester {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ActionRequester")
    }
}

#[cfg(test)]
mod tests;
