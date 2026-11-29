#![warn(missing_docs)]

//! Frontend-agnostic progress reporting for units of work that form a graph.
//!
//! A progress graph is written by workers and read by a frontend that renders
//! whatever it likes: a terminal, a GUI, a log, or a metrics pipeline. The
//! crate owns no presentation and spawns no threads. It stores the graph,
//! applies updates, and tells the frontend when a fresh report may differ.
//!
//! # Starting a session
//!
//! [`Progress::new`] takes the root [`Task`] and an [`Observer`], and returns
//! three handles that divide the work:
//!
//! - [`Progress`] writes the graph. It is a cloneable handle: every clone keeps
//!   the node and the session alive, and the last handle to drop closes the
//!   session and releases the observer.
//! - [`Reporter`] reads the graph. It holds no writer, so it remains usable
//!   after the last writer drops.
//! - [`ActionRequester`] dispatches actions registered on the graph. It holds
//!   only a weak reference to the session, so it never keeps the graph alive.
//!
//! ```rust
//! use std::sync::Arc;
//!
//! use sitrep::{Completion, NopObserver, Progress, Task};
//!
//! let (progress, reporter, _requester) = Progress::new(
//!     Task::work(Completion::Indeterminate),
//!     Arc::new(NopObserver),
//! );
//!
//! progress.set_label(Some("loading".into()));
//!
//! assert_eq!(reporter.report().root().label.as_deref(), Some("loading"));
//! ```
//!
//! # Work, groups, and updates
//!
//! A [`Task`] is either a work task, which owns its own completion, or a group
//! task, which aggregates the children reached from it. [`Progress::add_child`]
//! attaches a child to a group by an edge weight; work tasks reject children.
//!
//! Work completion has three shapes:
//!
//! | [`Completion`] | `completed` | `total` | `fraction` |
//! | --- | --- | --- | --- |
//! | `Indeterminate` | `0` | `0` | `None` |
//! | `Discovering { completed }` | `completed` | `0` | `None` |
//! | `Determinate { completed, total }` | `completed` | `total` | `Some` when `total > 0` |
//!
//! A work task's fraction is its completed count divided by its total, capped
//! at `1.0`. A group has no completion of its own: its `completed` and `total`
//! are the saturating sums over its children, and its fraction is the
//! link-weighted mean of the child fractions that are present. A child with no
//! fraction contributes its counts but does not pull the mean.
//!
//! [`Progress::update`] applies a [`TaskUpdate`] as one batch under one node
//! lock. A batch that sets a completion on a group is rejected as a whole.
//! Narrower setters exist for the common edits, such as
//! [`Progress::set_completion`] and [`Progress::set_state`].
//!
//! # Shared work
//!
//! [`Progress::link`] adds another parent edge to a task that is already in the
//! same session. The same node can then be reached through several groups,
//! which is how a shared download or build step is represented. Each edge has
//! its own weight. Counts are literal sums: a shared node contributes once per
//! incoming link, so an ancestor counts the shared work once for every path.
//!
//! The example below reports one download shared by two groups. The download
//! is three tenths complete. The right group also contains finished work with
//! weight three, so its weighted mean is `(0.3 * 1 + 1.0 * 3) / 4 = 0.825`.
//! The root weights the left group at `1` and the right group at `3`, giving
//! `(0.3 * 1 + 0.825 * 3) / 4 = 0.69375`. The root counts the download once
//! through each group, hence seven completed of twenty-one total units.
//!
//! ```rust
//! use std::sync::Arc;
//!
//! use sitrep::{Completion, NopObserver, Progress, Task};
//!
//! let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
//!
//! let left = root.add_child(Task::group(), 1.0).unwrap();
//! let right = root.add_child(Task::group(), 3.0).unwrap();
//!
//! let download = left
//!     .add_child(
//!         Task::work(Completion::Determinate {
//!             completed: 3,
//!             total: 10,
//!         }),
//!         1.0,
//!     )
//!     .unwrap();
//! right.link(&download, 1.0).unwrap();
//!
//! let _cover = right
//!     .add_child(
//!         Task::work(Completion::Determinate {
//!             completed: 1,
//!             total: 1,
//!         }),
//!         3.0,
//!     )
//!     .unwrap();
//!
//! let report = reporter.report();
//! let right_report = report.get(right.id()).unwrap();
//!
//! assert!((right_report.fraction.unwrap() - 0.825).abs() < 1e-12);
//! assert!((report.root().fraction.unwrap() - 0.69375).abs() < 1e-12);
//! assert_eq!((report.root().completed, report.root().total), (7, 21));
//! ```
//!
//! # Reports
//!
//! [`Reporter::report`] returns a flat [`Report`]: a map from [`ProgressId`] to
//! [`NodeReport`], plus the root identifier. The topology is captured once
//! under one read lock, then every captured node is sampled once under its own
//! data lock. The samples are not one atomic instant across the whole graph,
//! but each node's task and actions come from one consistent read.
//!
//! The report holds no history. It does not carry deltas, generations, or a
//! previous version; it describes the graph as it is. Take a report, render it,
//! then wait for the next hint before taking another. After a hint, the first
//! read taken with no newer hint pending is current, because every change
//! publishes a hint once the change is visible. Do not drain hints after a
//! read: a drained hint is a wakeup that would have produced the next read.
//!
//! # Refresh hints
//!
//! [`Observer::notify`] is a payload-free hint, not an event. It carries no
//! task identity, ordering, or data, because a frontend that renders full
//! reports does not need any. [`StdMpscObserver::channel`] provides a
//! capacity-one `std::sync::mpsc` adapter: hints coalesce and producers use
//! `try_send`, so a slow or absent reader never blocks a worker.
//!
//! A consumer reads, renders, then waits:
//!
//! ```plain
//! let mut report = reporter.report();
//! loop {
//!     render(&report);
//!     if receiver.recv().is_err() {
//!         break;
//!     }
//!     report = reporter.report();
//! }
//! ```
//!
//! One coalesced hint may stand for several changes. The next read reflects
//! all of them, so a frontend never needs to process every intermediate state.
//!
//! # Actions
//!
//! A task can advertise actions such as cancel or pause. Registering a handler
//! with [`Progress::register_action`] gives it an [`ActionId`], which the
//! frontend reads from the report and submits to [`ActionRequester::request`].
//! A request may also name an [`ActionKind`], which is resolved against the task
//! when the request is admitted. [`NodeReport::get_action`] is a shorthand for
//! finding an advertised action by kind. A handler signals work owned by the
//! application; it does not itself change task state, and dispatch sends no
//! hint. The worker observes the signal, performs the work, and publishes state
//! through the ordinary update methods.
//!
//! Requests return typed errors: [`RequestError::SessionClosed`] after the last
//! writer drops, [`RequestError::TaskUnavailable`] when the task is no longer
//! reachable from the root, and [`RequestError::ActionUnavailable`] when the
//! registration is gone. A stale report is therefore safe input.
//!
//! A handler that strongly captures a [`Progress`] of the same session creates
//! an ownership cycle: the session keeps the handler until the last writer
//! drops, while the captured handle is itself a writer, so neither is released.
//! Signal through application-owned state, such as an `Arc<AtomicBool>` or a
//! channel sender.
//!
//! ```rust
//! use std::sync::{
//!     atomic::{AtomicBool, Ordering},
//!     Arc,
//! };
//!
//! use sitrep::{ActionKind, Completion, NopObserver, Progress, Task};
//!
//! let (root, _reporter, requester) = Progress::new(
//!     Task::work(Completion::Indeterminate),
//!     Arc::new(NopObserver),
//! );
//!
//! let cancelled = Arc::new(AtomicBool::new(false));
//! let flag = Arc::clone(&cancelled);
//!
//! let action = root.register_action(ActionKind::Cancel, move || {
//!     flag.store(true, Ordering::SeqCst);
//! });
//!
//! assert_eq!(requester.request(root.id(), action), Ok(()));
//! assert!(cancelled.load(Ordering::SeqCst));
//! ```
//!
//! # Locks and callbacks
//!
//! The library never calls user code while holding one of its locks. Observer
//! notifications run, action handlers run, and removed handlers drop only after
//! every library lock is released, so an observer or handler may re-enter the
//! library without deadlocking. The topology lock is never held while node data
//! or the session registry is locked, and node data is locked before the
//! session registry when both are held. Writers of the same node serialize on
//! its data lock; unrelated nodes proceed in parallel.

mod action;
mod error;
mod graph;
mod observer;
mod progress;
mod report;
mod session;
mod sync_point;
mod task;

#[cfg(test)]
mod test_support;

pub use self::{
    action::{ActionDescriptor, ActionId, ActionKind, ActionRequester, ActionSelector},
    error::{GraphError, RequestError, UpdateError},
    observer::{NopObserver, Observer, StdMpscObserver},
    progress::{Progress, ProgressId},
    report::{Link, NodeReport, Report, Reporter},
    task::{Completion, State, Task, TaskKind, TaskUpdate},
};

#[cfg(any(test, feature = "test-utils"))]
pub use self::progress::test_utils;
