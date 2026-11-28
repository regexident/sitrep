#![warn(missing_docs)]

//! Frontend-agnostic progress reporting.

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
    action::{ActionDescriptor, ActionId, ActionKind, ActionRequester},
    error::{GraphError, RequestError, UpdateError},
    observer::{NopObserver, Observer, StdMpscObserver},
    progress::{Progress, ProgressId},
    report::{Link, NodeReport, Report, Reporter},
    task::{Completion, State, Task, TaskKind, TaskUpdate},
};

#[cfg(any(test, feature = "test-utils"))]
pub use self::progress::test_utils;
