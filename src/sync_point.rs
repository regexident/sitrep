//! Thread-local sync points for observing lock-boundary interleavings.

use crate::{ActionId, ProgressId};

/// A boundary in library code where a test may force an interleaving.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum SyncPoint {
    /// A topology read guard was just released.
    TopologyReadReleased,
    /// A node's data is about to be sampled.
    BeforeSample(ProgressId),
    /// A node's data lock was just released after an edit.
    NodeEditReleased(ProgressId),
    /// An action request claimed its handler and released every lock.
    HandlerClaimed(ActionId),
    /// Pruned nodes left the topology and their registrations are not yet retired.
    NodesPruned,
}

/// Signals that library code reached `point`.
///
/// Without a test hook this is a no-op.
#[inline]
#[cfg(not(test))]
pub(crate) fn hit(_point: SyncPoint) {}

/// Signals that library code reached `point`.
///
/// The hook is taken out of the thread-local slot while it runs, so a hook may
/// re-enter library code without recursing into itself or borrowing twice.
#[cfg(test)]
pub(crate) fn hit(point: SyncPoint) {
    let hook = HOOK.with(|slot| slot.borrow_mut().take());

    if let Some(mut hook) = hook {
        hook(point);

        HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    }
}

/// Clears the thread-local sync hook when dropped.
#[cfg(test)]
pub(crate) struct HookGuard;

#[cfg(test)]
impl Drop for HookGuard {
    fn drop(&mut self) {
        HOOK.with(|slot| *slot.borrow_mut() = None);
    }
}

/// Installs `hook` as the calling thread's sync hook.
///
/// The hook runs on the thread that reaches a sync point and is cleared when
/// the returned guard drops.
#[cfg(test)]
pub(crate) fn set_hook(hook: impl FnMut(SyncPoint) + 'static) -> HookGuard {
    HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));

    HookGuard
}

#[cfg(test)]
type Hook = Box<dyn FnMut(SyncPoint)>;

#[cfg(test)]
thread_local! {
    /// The sync hook installed on this thread, if any.
    static HOOK: std::cell::RefCell<Option<Hook>> = std::cell::RefCell::new(None);
}
