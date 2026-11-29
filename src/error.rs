//! Errors for progress updates and graph edits.

use thiserror::Error;

/// An error returned when a task update is invalid for its task.
///
/// # Examples
///
/// ```
/// use sitrep::UpdateError;
///
/// assert_eq!(
///     UpdateError::NotWork.to_string(),
///     "only work tasks have a completion"
/// );
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Debug, Error)]
pub enum UpdateError {
    /// The update set a completion on a group task.
    #[error("only work tasks have a completion")]
    NotWork,
}

/// An error returned when a graph edit is invalid.
///
/// # Examples
///
/// ```
/// use sitrep::GraphError;
///
/// assert_eq!(
///     GraphError::InvalidWeight.to_string(),
///     "link weight must be finite and strictly positive"
/// );
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Debug, Error)]
pub enum GraphError {
    /// A child was added to a work task.
    #[error("only group tasks can have children")]
    NotAGroup,
    /// A link weight was not finite or not strictly positive.
    #[error("link weight must be finite and strictly positive")]
    InvalidWeight,
    /// The linked task belongs to another progress session.
    #[error("the task belongs to another progress session")]
    ForeignNode,
    /// A task was linked to itself.
    #[error("a task cannot link to itself")]
    SelfLink,
    /// The root task was linked as a child.
    #[error("the root task cannot be linked as a child")]
    RootLink,
    /// The link already exists.
    #[error("the link already exists")]
    DuplicateLink,
    /// The link would create a cycle.
    #[error("the link would create a cycle")]
    Cycle,
    /// The task is absent from the progress session.
    #[error("no such task in this progress session")]
    UnknownNode,
    /// The link to reweight does not exist.
    #[error("no such link")]
    MissingLink,
}

/// An error returned when an action request cannot be dispatched.
///
/// # Examples
///
/// ```
/// use sitrep::RequestError;
///
/// assert_eq!(
///     RequestError::TaskUnavailable.to_string(),
///     "the task is not reachable from the root"
/// );
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Debug, Error)]
pub enum RequestError {
    /// The progress session is closed.
    #[error("the progress session is closed")]
    SessionClosed,
    /// The requested task is not reachable from the root.
    #[error("the task is not reachable from the root")]
    TaskUnavailable,
    /// The requested action is not registered on the task.
    #[error("the action is not registered on the task")]
    ActionUnavailable,
}
