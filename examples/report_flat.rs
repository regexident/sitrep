use std::{sync::Arc, thread, time::Duration};

use sitrep::{Completion, Progress, StdMpscObserver, Task};

fn main() {
    let (observer, receiver) = StdMpscObserver::channel();
    let observer = Arc::new(observer);

    let (progress, reporter, _requester) = Progress::new(
        Task::work(Completion::Determinate {
            completed: 0,
            total: 100,
        }),
        observer,
    );

    // The sending end of the progress report:
    let worker_handle = thread::spawn(move || {
        progress.set_label(Some("Crunching numbers ...".into()));

        for _ in 1..=100 {
            thread::sleep(Duration::from_millis(25));

            progress.increment_completed().unwrap();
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
