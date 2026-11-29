//! Observers of progress changes.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};

/// Receives hints that a progress graph changed.
///
/// A notification is a hint that carries no task identity, order, or
/// reconstruction data. It only means that a fresh report may differ from
/// one obtained earlier.
///
/// # Examples
///
/// ```
/// use std::sync::{
///     atomic::{AtomicUsize, Ordering},
///     Arc,
/// };
///
/// use sitrep::{Completion, Observer, Progress, Task};
///
/// #[derive(Default)]
/// struct Counter(AtomicUsize);
///
/// impl Observer for Counter {
///     fn notify(&self) {
///         self.0.fetch_add(1, Ordering::SeqCst);
///     }
/// }
///
/// let counter = Arc::new(Counter::default());
/// let (progress, _reporter, _requester) = Progress::new(
///     Task::work(Completion::Indeterminate),
///     Arc::clone(&counter) as Arc<dyn Observer>,
/// );
///
/// progress.set_label(Some("a".into()));
/// progress.set_label(Some("a".into()));
///
/// assert_eq!(counter.0.load(Ordering::SeqCst), 1);
/// ```
pub trait Observer: Send + Sync {
    /// Signals that a fresh report may differ from one obtained earlier.
    fn notify(&self);
}

/// Implementation of [`Observer`] based on a capacity-one `std::sync::mpsc` channel.
///
/// Notifications coalesce: while one hint is pending, further hints are
/// dropped. This keeps producers from blocking on a slow or absent receiver.
#[derive(Clone, Debug)]
pub struct StdMpscObserver {
    /// The sending-half of std's synchronous channel type.
    sender: SyncSender<()>,
}

impl StdMpscObserver {
    /// Creates an observer and the receiver of its hints.
    ///
    /// The channel holds at most one pending hint.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use sitrep::{Completion, Progress, StdMpscObserver, Task};
    ///
    /// let (observer, receiver) = StdMpscObserver::channel();
    /// let (progress, _reporter, _requester) =
    ///     Progress::new(Task::work(Completion::Indeterminate), Arc::new(observer));
    ///
    /// progress.set_label(Some("loading".into()));
    ///
    /// assert_eq!(receiver.try_recv(), Ok(()));
    /// ```
    #[must_use]
    pub fn channel() -> (Self, Receiver<()>) {
        let (sender, receiver) = sync_channel(1);

        (Self { sender }, receiver)
    }
}

impl Observer for StdMpscObserver {
    fn notify(&self) {
        match self.sender.try_send(()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => {
                #[cfg(feature = "tracing")]
                tracing::debug!(
                    "Failed to send hint: receiver has been dropped. This is expected during shutdown."
                );
            }
        }
    }
}

/// Implementation of [`Observer`] that does nothing.
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use sitrep::{Completion, NopObserver, Progress, Task};
///
/// let (progress, reporter, _requester) = Progress::new(
///     Task::work(Completion::Indeterminate),
///     Arc::new(NopObserver),
/// );
///
/// progress
///     .set_completion(Completion::Determinate {
///         completed: 2,
///         total: 4,
///     })
///     .unwrap();
///
/// assert_eq!(reporter.report().root().fraction, Some(0.5));
/// ```
#[derive(Clone, Debug)]
pub struct NopObserver;

impl Observer for NopObserver {
    fn notify(&self) {}
}

#[cfg(test)]
mod tests;
