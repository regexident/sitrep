//! Errors for progress updates and graph edits.

use std::fmt;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateError {
    /// The update set a completion on a group task.
    NotWork,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWork => formatter.write_str("only work tasks have a completion"),
        }
    }
}

impl std::error::Error for UpdateError {}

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphError {
    /// A child was added to a work task.
    NotAGroup,
    /// A link weight was not finite or not strictly positive.
    InvalidWeight,
    /// The linked task belongs to another progress session.
    ForeignNode,
    /// A task was linked to itself.
    SelfLink,
    /// The root task was linked as a child.
    RootLink,
    /// The link already exists.
    DuplicateLink,
    /// The link would create a cycle.
    Cycle,
    /// The task is absent from the progress session.
    UnknownNode,
    /// The link to reweight does not exist.
    MissingLink,
}

impl fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAGroup => formatter.write_str("only group tasks can have children"),
            Self::InvalidWeight => {
                formatter.write_str("link weight must be finite and strictly positive")
            }
            Self::ForeignNode => {
                formatter.write_str("the task belongs to another progress session")
            }
            Self::SelfLink => formatter.write_str("a task cannot link to itself"),
            Self::RootLink => formatter.write_str("the root task cannot be linked as a child"),
            Self::DuplicateLink => formatter.write_str("the link already exists"),
            Self::Cycle => formatter.write_str("the link would create a cycle"),
            Self::UnknownNode => formatter.write_str("no such task in this progress session"),
            Self::MissingLink => formatter.write_str("no such link"),
        }
    }
}

impl std::error::Error for GraphError {}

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    /// The progress session is closed.
    SessionClosed,
    /// The requested task is not reachable from the root.
    TaskUnavailable,
    /// The requested action is not registered on the task.
    ActionUnavailable,
}

impl fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SessionClosed => formatter.write_str("the progress session is closed"),
            Self::TaskUnavailable => formatter.write_str("the task is not reachable from the root"),
            Self::ActionUnavailable => {
                formatter.write_str("the action is not registered on the task")
            }
        }
    }
}

impl std::error::Error for RequestError {}
