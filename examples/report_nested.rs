use std::{sync::Arc, thread, time::Duration};

use sitrep::{Completion, Progress, StdMpscObserver, Task};

fn main() {
    let (observer, receiver) = StdMpscObserver::channel();
    let observer = Arc::new(observer);

    let (parent, reporter, _requester) = Progress::new(Task::group(), observer);

    // The sending end of the progress report:
    let worker_handle = thread::spawn(move || {
        parent.set_label(Some("Crunching numbers ...".into()));

        for i in 0..3 {
            let child = parent
                .add_child(
                    Task::work(Completion::Determinate {
                        completed: 0,
                        total: 100,
                    }),
                    1.0,
                )
                .unwrap();

            child.set_label(Some(format!("{}..{}", i * 100, i * 100 + 100).into()));

            for _ in 1..=100 {
                thread::sleep(Duration::from_millis(25));

                child.increment_completed().unwrap();
            }
        }
    });

    // The receiving end of the progress report:
    let reporter_handle = thread::spawn(move || {
        while receiver.recv().is_ok() {
            let report = reporter.report();

            println!(
                "Progress updated: {fraction}% {label}",
                fraction = 100.0 * report.root().fraction.unwrap_or(0.0),
                label = report.root().label.as_deref().unwrap_or("")
            );
        }
    });

    worker_handle.join().unwrap();
    reporter_handle.join().unwrap();
}
