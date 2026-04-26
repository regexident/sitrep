use super::*;

use crate::test_support::HintCounter;

struct NopObserver;

impl Observer for NopObserver {
    fn notify(&self) {}
}

#[test]
fn id_monotonically_increments() {
    let ids: Vec<_> = (0..1000).map(|_| ProgressId::new_unique()).collect();

    for window in ids.windows(2) {
        let [prev, next] = window else {
            panic!("expected window of size 2");
        };

        assert!(prev.0 < next.0);
    }
}

mod session {
    use std::{
        borrow::Cow,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc::{self, TryRecvError},
            Arc,
        },
        thread,
        time::Duration,
    };

    use parking_lot::Mutex;

    use crate::observer::StdMpscObserver;

    use super::*;

    type Label = Option<Cow<'static, str>>;

    #[derive(Default)]
    struct ReentryObserver {
        reporter: Mutex<Option<Reporter>>,
        progress: Mutex<Option<Progress>>,
        observed_label: Mutex<Option<Label>>,
        completed: Mutex<Option<mpsc::Sender<()>>>,
        entered: AtomicBool,
    }

    impl Observer for ReentryObserver {
        fn notify(&self) {
            if self.entered.swap(true, Ordering::SeqCst) {
                return;
            }

            let reporter = self.reporter.lock().clone();
            let progress = self.progress.lock().clone();

            if let Some(reporter) = reporter {
                *self.observed_label.lock() = Some(reporter.report().label);
            }

            if let Some(progress) = progress {
                progress.set_state(State::Paused);
            }

            if let Some(sender) = self.completed.lock().take() {
                let _ = sender.send(());
            }
        }
    }

    #[test]
    fn observer_released_when_last_writer_drops() {
        let (observer, receiver) = StdMpscObserver::channel();

        let (root, _reporter) = Progress::new(Task::group(), Arc::new(observer));

        let child = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let clone = child.clone();

        loop {
            match receiver.try_recv() {
                Ok(()) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    panic!("observer released while writers are alive");
                }
            }
        }

        drop(root);
        drop(child);

        assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));

        drop(clone);

        assert_eq!(receiver.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn reporter_outlives_writers() {
        let (progress, reporter) =
            Progress::new(Task::work(Completion::Indeterminate), Arc::new(NopObserver));
        let root_id = progress.id();

        progress.set_label(Some("done".into()));

        drop(progress);

        let report = reporter.report();

        assert_eq!(report.label, Some(Cow::Borrowed("done")));
        assert_eq!(report.progress_id, root_id);
    }

    #[test]
    fn observer_reentry_sees_committed_data() {
        let observer = Arc::new(ReentryObserver::default());

        let (progress, reporter) = Progress::new(
            Task::work(Completion::Indeterminate),
            Arc::clone(&observer) as Arc<dyn Observer>,
        );

        *observer.reporter.lock() = Some(reporter);
        *observer.progress.lock() = Some(progress.clone());

        let (sender, receiver) = mpsc::channel();
        *observer.completed.lock() = Some(sender);

        let progress_handle = thread::spawn(move || {
            progress.set_label(Some("a".into()));
        });

        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("observer did not finish within the timeout");

        progress_handle.join().unwrap();

        assert_eq!(
            *observer.observed_label.lock(),
            Some(Some(Cow::Borrowed("a")))
        );

        let report = {
            let reporter = observer.reporter.lock();
            reporter.as_ref().unwrap().report()
        };

        assert_eq!(report.state, State::Paused);

        observer.reporter.lock().take();

        let progress = observer.progress.lock().take();

        drop(progress);
    }
}

mod update {
    use super::*;

    #[test]
    fn stand_alone() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, _reporter) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress.set_label(Some("a".into()));

        assert_eq!(observer.count(), 1);
    }

    #[test]
    fn hierarchy() {
        let (observer, erased_observer) = HintCounter::new();

        let (parent, _reporter) = Progress::new(Task::group(), erased_observer);

        assert_eq!(observer.count(), 0);

        let child = parent.add_child(Task::group(), 1.0).unwrap();

        assert_eq!(observer.count(), 1);

        let grandchild = child
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        assert_eq!(observer.count(), 2);

        parent.set_label(Some("parent".into()));
        child.set_label(Some("child".into()));
        grandchild.set_label(Some("grandchild".into()));

        assert_eq!(observer.count(), 5);
    }
}

mod debug {
    use super::*;

    #[test]
    fn fmt() {
        let (progress, _reporter) =
            Progress::new(Task::work(Completion::Indeterminate), Arc::new(NopObserver));

        let id = progress.id();
        let actual = format!("{progress:?}");
        let expected = format!("Progress {{ id: {id:?} }}");

        assert_eq!(actual, expected);
    }
}

mod report {
    use super::*;

    #[test]
    fn stand_alone() {
        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress
            .update(TaskUpdate::new().label(Some("label".into())).completion(
                Completion::Determinate {
                    completed: 5,
                    total: 10,
                },
            ))
            .unwrap();

        let report = reporter.report();

        assert_eq!(report.progress_id, progress.id());
        assert_eq!(report.label.unwrap(), "label");
        assert_eq!(report.completed, 5);
        assert_eq!(report.total, 10);
        assert_eq!(report.fraction, Some(0.5));
        assert_eq!(report.subreports, vec![]);
    }

    #[test]
    fn hierarchy() {
        let (_observer, erased_observer) = HintCounter::new();

        let (parent, reporter) = Progress::new(Task::group(), erased_observer);
        let child = parent.add_child(Task::group(), 1.0).unwrap();
        let grandchild = child
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        parent.set_label(Some("parent".into()));
        child.set_label(Some("child".into()));
        grandchild.set_label(Some("grandchild".into()));

        grandchild
            .set_completion(Completion::Determinate {
                completed: 1,
                total: 2,
            })
            .unwrap();

        let parent_report = reporter.report();

        assert_eq!(parent_report.progress_id, parent.id());
        assert_eq!(parent_report.label.unwrap(), "parent");
        assert_eq!(parent_report.completed, 1);
        assert_eq!(parent_report.total, 2);
        assert_eq!(parent_report.fraction, Some(0.5));
        assert_eq!(parent_report.subreports.len(), 1);

        let child_report = parent_report.subreports[0].clone();

        assert_eq!(child_report.progress_id, child.id());
        assert_eq!(child_report.label.unwrap(), "child");
        assert_eq!(child_report.completed, 1);
        assert_eq!(child_report.total, 2);
        assert_eq!(child_report.fraction, Some(0.5));
        assert_eq!(child_report.subreports.len(), 1);

        let grandchild_report = child_report.subreports[0].clone();

        assert_eq!(grandchild_report.progress_id, grandchild.id());
        assert_eq!(grandchild_report.label.unwrap(), "grandchild");
        assert_eq!(grandchild_report.completed, 1);
        assert_eq!(grandchild_report.total, 2);
        assert_eq!(grandchild_report.fraction, Some(0.5));
        assert_eq!(grandchild_report.subreports.len(), 0);
    }
}

mod overflow {
    use super::*;

    #[test]
    fn progress_id_wrapping() {
        // ProgressId uses an atomic counter that can wrap around.
        // This test verifies the monotonic increment behavior documented in the tests.
        // While we cannot easily test the actual wrapping at usize::MAX in a unit test,
        // we can at least verify that IDs continue to increment normally.

        let ids: Vec<_> = (0..100).map(|_| ProgressId::new_unique()).collect();

        for window in ids.windows(2) {
            let [prev, next] = window else {
                panic!("expected window of size 2");
            };

            // Each ID should be greater than the previous one
            assert!(prev.0 < next.0);
        }
    }
}

mod concurrent {
    use super::*;

    #[test]
    fn concurrent_updates() {
        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        // Spawn multiple threads that update the progress concurrently
        let handles: Vec<_> = (0..10)
            .map(|i| {
                let progress = progress.clone();
                std::thread::spawn(move || {
                    for j in 0..100 {
                        progress.set_completed(i * 100 + j).unwrap();
                    }
                })
            })
            .collect();

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap();
        }

        // Verify that the progress is still in a valid state
        let report = reporter.report();
        assert_eq!(report.progress_id, progress.id());
    }
}

