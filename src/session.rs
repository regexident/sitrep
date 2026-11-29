//! A writer session shared by a progress graph.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use parking_lot::Mutex;

use crate::{graph::Graph, observer::Observer, ActionId, ProgressId};

/// A shared action handler.
pub(crate) type Handler = Arc<dyn Fn() + Send + Sync>;

/// A registered action handler bound to one task.
pub(crate) struct Registration {
    /// The task whose report advertises the action.
    pub(crate) task: ProgressId,
    /// The handler to run for the action.
    pub(crate) handler: Handler,
}

/// The action registrations of a session.
pub(crate) struct Registry {
    /// Whether the session still accepts registrations.
    pub(crate) open: bool,
    /// The registered handlers, keyed by action identifier.
    pub(crate) handlers: HashMap<ActionId, Registration>,
}

/// Tracks the writers of a progress graph and owns its observer and actions.
///
/// The observer and every action handler are released when the writer count
/// transitions to zero. Calls into the observer happen after every library
/// lock is released, so an observer may re-enter the writer without
/// deadlocking.
pub(crate) struct Session {
    /// The number of live progress handles in the session.
    writers: AtomicUsize,
    /// The graph whose nodes may receive action requests.
    pub(crate) graph: Arc<Graph>,
    /// The shared observer, present until the last writer drops.
    observer: Mutex<Option<Arc<dyn Observer>>>,
    /// The action registrations, present while the session is open.
    pub(crate) registry: Mutex<Registry>,
}

impl Session {
    /// Creates a session whose first writer is the calling handle.
    pub(crate) fn new(observer: Arc<dyn Observer>, graph: Arc<Graph>) -> Arc<Self> {
        Arc::new(Self {
            writers: AtomicUsize::new(1),
            graph,
            observer: Mutex::new(Some(observer)),
            registry: Mutex::new(Registry {
                open: true,
                handlers: HashMap::new(),
            }),
        })
    }

    /// Registers one additional writer handle.
    pub(crate) fn acquire_writer(&self) {
        self.writers.fetch_add(1, Ordering::Relaxed);
    }

    /// Releases one writer handle.
    ///
    /// When the last writer is released the registry closes, and every action
    /// handler and the observer are taken under their locks. Both are dropped
    /// only after the locks are released.
    pub(crate) fn release_writer(&self) {
        if self.writers.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }

        let handlers = {
            let mut registry = self.registry.lock();

            registry.open = false;

            std::mem::take(&mut registry.handlers)
        };

        let observer = {
            let mut observer = self.observer.lock();

            observer.take()
        };

        drop(handlers);
        drop(observer);
    }

    /// Signals the observer that a fresh report may differ.
    ///
    /// The observer lock is released before the observer runs. A closed
    /// session has no observer and ignores the hint.
    pub(crate) fn notify(&self) {
        let observer = self.observer.lock().clone();

        if let Some(observer) = observer {
            observer.notify();
        }
    }

    /// Removes the registrations bound to `tasks` and returns their handlers.
    ///
    /// The caller drops the returned handlers after every library lock is
    /// released.
    pub(crate) fn retire(&self, tasks: &[ProgressId]) -> Vec<Handler> {
        let mut registry = self.registry.lock();

        let retired: Vec<ActionId> = registry
            .handlers
            .iter()
            .filter(|(_, registration)| tasks.contains(&registration.task))
            .map(|(id, _)| *id)
            .collect();

        retired
            .into_iter()
            .filter_map(|id| registry.handlers.remove(&id).map(|entry| entry.handler))
            .collect()
    }
}

#[cfg(test)]
mod tests;
