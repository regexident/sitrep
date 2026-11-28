use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};

use sitrep::{ActionKind, Completion, Progress, State, StdMpscObserver, Task};

const TOTAL: usize = 1_000_000;

fn main() {
    let (observer, receiver) = StdMpscObserver::channel();

    let (root, reporter, requester) = Progress::new(
        Task::work(Completion::Determinate {
            completed: 0,
            total: TOTAL,
        })
        .label("crunching"),
        Arc::new(observer),
    );

    let cancelled = Arc::new(AtomicBool::new(false));
    // One-shot start gate: parks the worker until the UI has requested
    // cancellation, so the demo cannot race past the flag check.
    let (start_sender, start_receiver) = mpsc::channel();

    let worker_handle = thread::spawn(move || {
        // The handler captures only the flag, never this session's progress.
        let handler_flag = Arc::clone(&cancelled);
        root.register_action(ActionKind::Cancel, move || {
            handler_flag.store(true, Ordering::SeqCst);
        });

        // The UI requests cancellation before the worker takes its first step.
        start_receiver
            .recv()
            .expect("the UI signals after requesting cancellation");

        for completed in 0..TOTAL {
            if cancelled.load(Ordering::SeqCst) {
                root.set_state(State::Canceled);
                println!("worker stopped at {completed}");

                return;
            }

            root.set_completed(completed + 1).unwrap();
        }

        root.set_state(State::Finished);
    });

    // Wait for the registration hint, then request the advertised action.
    receiver
        .recv()
        .expect("the worker registers the cancel action");

    let report = reporter.report();
    let cancel = report
        .root()
        .actions
        .iter()
        .find(|action| action.kind == ActionKind::Cancel)
        .expect("the root advertises the cancel action");

    requester
        .request(report.root, cancel.id)
        .expect("the root is reachable and advertises the action");

    start_sender
        .send(())
        .expect("the worker waits for the start signal");

    worker_handle.join().unwrap();

    let report = reporter.report();

    println!("final state: {:?}", report.root().state);
}
