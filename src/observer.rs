//! Observers of progress changes.

use std::sync::mpsc::Sender;

/// Types for observing changes of a progress tree.
///
/// A notification is a hint that carries no task identity, order, or
/// reconstruction data. It only means that a fresh report may differ from
/// one obtained earlier.
pub trait Observer: Send + Sync {
    /// Signals that a fresh report may differ from one obtained earlier.
    fn notify(&self);
}

/// Implementation of `Observer` based on `std::sync::mpsc::Sender`.
#[derive(Clone, Debug)]
pub struct StdMpscObserver {
    /// The sending-half of std's channel type.
    sender: Sender<()>,
}

impl Observer for StdMpscObserver {
    fn notify(&self) {
        #[cfg(feature = "tracing")]
        if let Err(err) = self.sender.send(()) {
            tracing::debug!(
                error = ?err,
                "Failed to send hint: receiver has been dropped. This is expected during shutdown."
            );
        }
        #[cfg(not(feature = "tracing"))]
        let _ = self.sender.send(());
    }
}

/// Implementation of `Observer` that does nothing.
#[derive(Clone, Debug)]
pub struct NopObserver;

impl Observer for NopObserver {
    fn notify(&self) {}
}
