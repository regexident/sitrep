use std::{
    borrow::Cow,
    sync::{mpsc::TryRecvError, Arc},
};

use crate::{Completion, Progress, Task};

use super::*;

#[test]
fn burst_coalesces_into_one_pending_hint() {
    let (observer, receiver) = StdMpscObserver::channel();

    let (progress, _reporter, _requester) =
        Progress::new(Task::work(Completion::Indeterminate), Arc::new(observer));

    progress.set_label(Some("a".into()));
    progress.set_label(Some("b".into()));
    progress.set_label(Some("c".into()));

    assert_eq!(receiver.try_recv(), Ok(()));
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn commit_after_drain_delivers_new_hint() {
    let (observer, receiver) = StdMpscObserver::channel();

    let (progress, _reporter, _requester) =
        Progress::new(Task::work(Completion::Indeterminate), Arc::new(observer));

    progress.set_label(Some("a".into()));

    assert_eq!(receiver.try_recv(), Ok(()));
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));

    progress.set_label(Some("b".into()));

    assert_eq!(receiver.try_recv(), Ok(()));
}

#[test]
fn dropped_receiver_does_not_affect_mutations() {
    let (observer, receiver) = StdMpscObserver::channel();

    drop(receiver);

    let (progress, reporter, _requester) =
        Progress::new(Task::work(Completion::Indeterminate), Arc::new(observer));

    progress.set_label(Some("kept".into()));

    let report = reporter.report();

    assert_eq!(report.root().label, Some(Cow::Borrowed("kept")));
}
