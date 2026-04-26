//! A progress event.

use crate::ProgressId;

/// A progress event.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum Event {
    /// A progress had its task updated.
    Update(UpdateEvent),
    /// A progress has been removed.
    Detachment(DetachmentEvent),
}

/// A update event.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct UpdateEvent {
    /// The associated progress' identifier.
    pub id: ProgressId,
}

/// A detachment event.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct DetachmentEvent {
    /// The associated progress' identifier.
    pub id: ProgressId,
}
