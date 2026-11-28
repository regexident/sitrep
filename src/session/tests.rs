use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::RecvError,
        Arc,
    },
};

use crate::{
    observer::{Observer, StdMpscObserver},
    ActionDescriptor, ActionKind, Completion, Progress, RequestError, State, Task, TaskKind,
};

fn assert_fraction(actual: Option<f64>, expected: f64) {
    let actual = actual.expect("expected a fraction");

    assert!(
        (actual - expected).abs() <= 1e-12,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn queued_hint_survives_writer_shutdown() {
    let (observer, receiver) = StdMpscObserver::channel();
    let (root, reporter, requester) = Progress::new(
        Task::work(Completion::Determinate {
            completed: 0,
            total: 3,
        }),
        Arc::new(observer),
    );
    let root_id = root.id();
    let cancel = root.register_action(ActionKind::Cancel, || {});

    root.set_completion(Completion::Determinate {
        completed: 3,
        total: 3,
    })
    .unwrap();
    root.set_state(State::Finished);

    drop(root);

    assert_eq!(receiver.recv(), Ok(()));

    let report = reporter.report();
    let root = report.root();

    assert_eq!(
        root.kind,
        TaskKind::Work(Completion::Determinate {
            completed: 3,
            total: 3,
        })
    );
    assert_eq!(root.state, State::Finished);
    assert_eq!(
        root.actions,
        vec![ActionDescriptor {
            id: cancel,
            kind: ActionKind::Cancel,
        }]
    );

    assert_eq!(
        requester.request(root_id, cancel),
        Err(RequestError::SessionClosed)
    );
    assert_eq!(receiver.recv(), Err(RecvError));
}

#[test]
fn late_reader_replaces_view_from_one_report() {
    let (observer, receiver) = StdMpscObserver::channel();
    let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(observer));

    let work = || {
        Task::work(Completion::Determinate {
            completed: 0,
            total: 2,
        })
    };

    let p = root.add_child(work(), 1.0).unwrap();
    let q = root.add_child(work(), 1.0).unwrap();

    p.set_completed(1).unwrap();
    q.set_completed(2).unwrap();
    p.set_completed(2).unwrap();

    assert_eq!(receiver.try_recv(), Ok(()));

    let report = reporter.report();
    let root_report = report.root();

    assert_eq!((root_report.completed, root_report.total), (4, 4));
    assert_fraction(root_report.fraction, 1.0);

    for child in [p.id(), q.id()] {
        let record = report.get(child).expect("expected a child record");

        assert_eq!((record.completed, record.total), (2, 2));
    }
}

#[derive(Default)]
struct PanicOnce {
    fired: AtomicBool,
}

impl Observer for PanicOnce {
    fn notify(&self) {
        if !self.fired.swap(true, Ordering::SeqCst) {
            panic!("observer");
        }
    }
}

#[test]
fn observer_panic_leaves_mutation_committed() {
    let (root, reporter, _requester) = Progress::new(
        Task::work(Completion::Indeterminate),
        Arc::new(PanicOnce::default()),
    );

    let panic = catch_unwind(AssertUnwindSafe(|| root.set_label(Some("a".into()))))
        .expect_err("the observer panic propagates");
    let message = panic
        .downcast_ref::<&str>()
        .expect("the panic payload is a string");

    assert_eq!(*message, "observer");
    assert_eq!(reporter.report().root().label.as_deref(), Some("a"));

    root.set_label(Some("b".into()));

    assert_eq!(reporter.report().root().label.as_deref(), Some("b"));
}
