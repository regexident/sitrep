//! A writer session shared by a progress graph.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use parking_lot::Mutex;

use crate::{graph::Graph, observer::Observer, ActionId, ProgressId, RequestError};

/// A shared action handler.
pub(crate) type Handler = Arc<dyn Fn() + Send + Sync>;

/// A registered action handler bound to one task.
struct Registration {
    /// The task whose report advertises the action.
    task: ProgressId,
    /// The handler to run for the action.
    handler: Handler,
}

/// The action registrations of a session.
pub(crate) struct Registry {
    /// Whether the session still accepts registrations.
    open: bool,
    /// The registered handlers, keyed by action identifier.
    handlers: HashMap<ActionId, Registration>,
}

impl Registry {
    /// Returns whether the session still accepts registrations.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Binds `handler` to the action `id` of `task` while the registry is open.
    ///
    /// A closed registry rejects the registration and returns `handler`, which
    /// the caller drops after every library lock is released.
    pub(crate) fn register(
        &mut self,
        id: ActionId,
        task: ProgressId,
        handler: Handler,
    ) -> Option<Handler> {
        if !self.open {
            return Some(handler);
        }

        self.handlers.insert(id, Registration { task, handler });

        None
    }

    /// Removes the registration of the action `id` and returns its handler.
    ///
    /// The caller drops the returned handler after every library lock is
    /// released.
    pub(crate) fn remove(&mut self, id: ActionId) -> Option<Handler> {
        self.handlers
            .remove(&id)
            .map(|registration| registration.handler)
    }

    /// Closes the registry and returns every registered handler.
    ///
    /// A closed registry rejects later registrations and claims. The caller
    /// drops the returned handlers after every library lock is released.
    pub(crate) fn close(&mut self) -> Vec<Handler> {
        self.open = false;

        std::mem::take(&mut self.handlers)
            .into_values()
            .map(|registration| registration.handler)
            .collect()
    }

    /// Removes the registrations bound to `tasks` and returns their handlers.
    ///
    /// The caller drops the returned handlers after every library lock is
    /// released.
    pub(crate) fn retire(&mut self, tasks: &[ProgressId]) -> Vec<Handler> {
        let retired: Vec<ActionId> = self
            .handlers
            .iter()
            .filter(|(_, registration)| tasks.contains(&registration.task))
            .map(|(id, _)| *id)
            .collect();

        retired
            .into_iter()
            .filter_map(|id| self.remove(id))
            .collect()
    }

    /// Returns a clone of the handler registered for the action `id` of `task`.
    ///
    /// # Errors
    ///
    /// Returns [`RequestError::SessionClosed`] when the registry is closed, and
    /// [`RequestError::ActionUnavailable`] when `id` is absent or bound to
    /// another task.
    pub(crate) fn claim(&self, id: ActionId, task: ProgressId) -> Result<Handler, RequestError> {
        if !self.open {
            return Err(RequestError::SessionClosed);
        }

        match self.handlers.get(&id) {
            Some(registration) if registration.task == task => {
                Ok(Arc::clone(&registration.handler))
            }
            _ => Err(RequestError::ActionUnavailable),
        }
    }
}

/// The graph and action registry that action requests resolve against.
///
/// Requesters hold the dispatch weakly, so an in-flight request never keeps the
/// session or its observer alive.
pub(crate) struct Dispatch {
    /// The graph whose nodes may receive action requests.
    pub(crate) graph: Arc<Graph>,
    /// The action registrations, open while the session has writers.
    pub(crate) registry: Mutex<Registry>,
}

/// Tracks the writers of a progress graph and owns its observer and actions.
///
/// Only progress handles own the session, so the observer is released when the
/// last handle drops, even while an action request is in flight. The registry
/// closes and releases every action handler when the writer count reaches
/// zero. The observer is called with no library lock held, so an observer may
/// re-enter the writer without deadlocking.
pub(crate) struct Session {
    /// The number of live progress handles in the session.
    writers: AtomicUsize,
    /// The shared observer, released when the session drops.
    observer: Arc<dyn Observer>,
    /// The graph and registry shared with action requesters.
    pub(crate) dispatch: Arc<Dispatch>,
}

impl Session {
    /// Creates a session whose first writer is the calling handle.
    pub(crate) fn new(observer: Arc<dyn Observer>, graph: Arc<Graph>) -> Arc<Self> {
        Arc::new(Self {
            writers: AtomicUsize::new(1),
            observer,
            dispatch: Arc::new(Dispatch {
                graph,
                registry: Mutex::new(Registry {
                    open: true,
                    handlers: HashMap::new(),
                }),
            }),
        })
    }

    /// Registers one additional writer handle.
    pub(crate) fn acquire_writer(&self) {
        self.writers.fetch_add(1, Ordering::Relaxed);
    }

    /// Releases one writer handle.
    ///
    /// When the last writer is released the registry closes and every action
    /// handler is taken under the registry lock. The handlers are dropped only
    /// after the lock is released.
    pub(crate) fn release_writer(&self) {
        if self.writers.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }

        let handlers = self.dispatch.registry.lock().close();

        drop(handlers);
    }

    /// Signals the observer that a fresh report may differ.
    pub(crate) fn notify(&self) {
        self.observer.notify();
    }

    /// Removes the registrations bound to `tasks` and returns their handlers.
    ///
    /// The caller drops the returned handlers after every library lock is
    /// released.
    pub(crate) fn retire(&self, tasks: &[ProgressId]) -> Vec<Handler> {
        self.dispatch.registry.lock().retire(tasks)
    }
}

#[cfg(test)]
mod tests;
