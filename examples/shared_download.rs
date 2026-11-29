use std::{sync::Arc, thread};

use sitrep::{Completion, Progress, State, StdMpscObserver, Task};

const TOTAL: usize = 10;

fn main() {
    let (observer, receiver) = StdMpscObserver::channel();

    let (root, reporter, _requester) =
        Progress::new(Task::group().label("build"), Arc::new(observer));

    let target_a = root
        .add_child(Task::group().label("target-a"), 1.0)
        .unwrap();
    let target_b = root
        .add_child(Task::group().label("target-b"), 3.0)
        .unwrap();

    let download = target_a
        .add_child(
            Task::work(Completion::Determinate {
                completed: 0,
                total: TOTAL,
            })
            .label("download"),
            1.0,
        )
        .unwrap();

    // The same work node is reachable through both target groups.
    target_b.link(&download, 1.0).unwrap();

    let download_id = download.id();

    // A hint carries no payload, so the reader samples a fresh report on each hint
    // and keeps the highest completed count it saw for the shared download.
    let reader_reporter = reporter.clone();
    let reader_handle = thread::spawn(move || {
        let mut max_completed = 0;

        while receiver.recv().is_ok() {
            let report = reader_reporter.report();

            if let Some(download) = report.get(download_id) {
                max_completed = max_completed.max(download.completed);
            }
        }

        max_completed
    });

    // The worker owns the download handle. Dropping it when the thread ends
    // leaves the node reachable through both parent links.
    let worker_handle = thread::spawn(move || {
        for completed in 1..=TOTAL {
            download
                .set_completion(Completion::Determinate {
                    completed,
                    total: TOTAL,
                })
                .unwrap();
        }

        download.set_state(State::Finished);
    });

    worker_handle.join().unwrap();

    // Dropping every handle releases the observer, which closes the hint
    // channel and lets the reader finish.
    drop(target_a);
    drop(target_b);
    drop(root);

    let max_completed = reader_handle.join().unwrap();

    let report = reporter.report();
    let download = report
        .get(download_id)
        .expect("the download stays linked from both groups");
    let groups = report
        .nodes
        .values()
        .filter(|node| node.links.iter().any(|link| link.child == download_id))
        .count();

    println!(
        "download shared by {groups} groups: {completed}/{total}, root fraction {fraction:.3}",
        completed = download.completed,
        total = download.total,
        fraction = report.root().fraction.unwrap_or(0.0),
    );
    println!("reader observed up to {max_completed}/{TOTAL} completed");
}
