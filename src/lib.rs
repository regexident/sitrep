#![warn(missing_docs)]

//! Frontend-agnostic progress reporting.

mod event;
mod observer;
mod progress;
mod report;
mod task;

pub use self::{
    event::{DetachmentEvent, Event, UpdateEvent},
    observer::{NopObserver, StdMpscObserver},
    progress::{Controller, DetachedObserver, Observer, Progress, ProgressId, Reporter},
    report::Report,
    task::{State, Task},
};

#[cfg(any(test, feature = "test-utils"))]
pub use self::progress::test_utils;
