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
                *self.observed_label.lock() = Some(reporter.report().root().label.clone());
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

        let (root, _reporter, _requester) = Progress::new(Task::group(), Arc::new(observer));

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
        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), Arc::new(NopObserver));
        let root_id = progress.id();

        progress.set_label(Some("done".into()));

        drop(progress);

        let report = reporter.report();

        assert_eq!(report.root().label, Some(Cow::Borrowed("done")));
        assert_eq!(report.root, root_id);
    }

    #[test]
    fn observer_reentry_sees_committed_data() {
        let observer = Arc::new(ReentryObserver::default());

        let (progress, reporter, _requester) = Progress::new(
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

        assert_eq!(report.root().state, State::Paused);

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

        let (progress, _reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress.set_label(Some("a".into()));

        assert_eq!(observer.count(), 1);
    }

    #[test]
    fn hierarchy() {
        let (observer, erased_observer) = HintCounter::new();

        let (parent, _reporter, _requester) = Progress::new(Task::group(), erased_observer);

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
        let (progress, _reporter, _requester) =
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

        let (progress, reporter, _requester) =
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

        let root = report.root();

        assert_eq!(report.root, progress.id());
        assert_eq!(root.label.as_deref().unwrap(), "label");
        assert_eq!(root.completed, 5);
        assert_eq!(root.total, 10);
        assert_eq!(root.fraction, Some(0.5));
        assert_eq!(report.nodes.len(), 1);
    }

    #[test]
    fn hierarchy() {
        let (_observer, erased_observer) = HintCounter::new();

        let (parent, reporter, _requester) = Progress::new(Task::group(), erased_observer);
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

        let report = reporter.report();
        let parent_report = report.root();

        assert_eq!(parent_report.id, parent.id());
        assert_eq!(parent_report.label.as_deref().unwrap(), "parent");
        assert_eq!(parent_report.completed, 1);
        assert_eq!(parent_report.total, 2);
        assert_eq!(parent_report.fraction, Some(0.5));
        assert_eq!(parent_report.links.len(), 1);

        let child_report = report.get(child.id()).expect("expected the child's record");

        assert_eq!(child_report.id, child.id());
        assert_eq!(child_report.label.as_deref().unwrap(), "child");
        assert_eq!(child_report.completed, 1);
        assert_eq!(child_report.total, 2);
        assert_eq!(child_report.fraction, Some(0.5));
        assert_eq!(child_report.links.len(), 1);

        let grandchild_report = report
            .get(grandchild.id())
            .expect("expected the grandchild's record");

        assert_eq!(grandchild_report.id, grandchild.id());
        assert_eq!(grandchild_report.label.as_deref().unwrap(), "grandchild");
        assert_eq!(grandchild_report.completed, 1);
        assert_eq!(grandchild_report.total, 2);
        assert_eq!(grandchild_report.fraction, Some(0.5));
        assert!(grandchild_report.links.is_empty());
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

        let (progress, reporter, _requester) =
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
        assert_eq!(report.root, progress.id());
    }
}

mod typed_updates {
    use super::*;

    fn assert_fraction(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("expected a fraction");

        assert!(
            (actual - expected).abs() <= 1e-12,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn update_applies_all_fields_with_one_hint() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress
            .update(
                TaskUpdate::new()
                    .label(Some("a".into()))
                    .completion(Completion::Determinate {
                        completed: 2,
                        total: 4,
                    })
                    .state(State::Paused),
            )
            .unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(report.label, Some(Cow::Borrowed("a")));
        assert_eq!(
            report.kind,
            TaskKind::Work(Completion::Determinate {
                completed: 2,
                total: 4,
            })
        );
        assert_eq!((report.completed, report.total), (2, 4));
        assert_fraction(report.fraction, 0.5);
        assert_eq!(report.state, State::Paused);
        assert_eq!(observer.count(), 1);
    }

    #[test]
    fn completion_batch_on_group_is_rejected_whole() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::group().label("g"), erased_observer);

        let error =
            progress
                .update(TaskUpdate::new().label(Some("x".into())).completion(
                    Completion::Determinate {
                        completed: 1,
                        total: 1,
                    },
                ))
                .unwrap_err();

        assert_eq!(error, UpdateError::NotWork);
        assert_eq!(error.to_string(), "only work tasks have a completion");
        assert_eq!(reporter.report().root().label, Some(Cow::Borrowed("g")));
        assert_eq!(observer.count(), 0);
    }

    #[test]
    fn unchanged_updates_send_no_hint() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, _reporter, _requester) = Progress::new(
            Task::work(Completion::Indeterminate).label("a"),
            erased_observer,
        );

        progress.update(TaskUpdate::new()).unwrap();
        progress
            .update(
                TaskUpdate::new()
                    .label(Some("a".into()))
                    .state(State::Running),
            )
            .unwrap();
        progress.set_label(Some("a".into()));
        progress.set_state(State::Running);

        assert_eq!(observer.count(), 0);
    }

    #[test]
    fn label_none_clears_label() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) = Progress::new(
            Task::work(Completion::Indeterminate).label("a"),
            erased_observer,
        );

        progress.update(TaskUpdate::new().label(None)).unwrap();

        assert_eq!(reporter.report().root().label, None);
        assert_eq!(observer.count(), 1);
    }

    #[test]
    fn set_completed_promotes_and_preserves_total() {
        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress.set_completed(4).unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(
            report.kind,
            TaskKind::Work(Completion::Discovering { completed: 4 })
        );
        assert_eq!((report.completed, report.total), (4, 0));
        assert_eq!(report.fraction, None);

        progress
            .set_completion(Completion::Determinate {
                completed: 1,
                total: 10,
            })
            .unwrap();
        progress.set_completed(3).unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(
            report.kind,
            TaskKind::Work(Completion::Determinate {
                completed: 3,
                total: 10,
            })
        );
        assert_fraction(report.fraction, 0.3);
    }

    #[test]
    fn set_total_makes_determinate() {
        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) = Progress::new(
            Task::work(Completion::Discovering { completed: 4 }),
            erased_observer,
        );

        progress.set_total(0).unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(
            report.kind,
            TaskKind::Work(Completion::Determinate {
                completed: 4,
                total: 0,
            })
        );
        assert_eq!((report.completed, report.total), (4, 0));
        assert_eq!(report.fraction, None);

        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress.set_total(5).unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(
            report.kind,
            TaskKind::Work(Completion::Determinate {
                completed: 0,
                total: 5,
            })
        );
        assert_fraction(report.fraction, 0.0);
    }

    #[test]
    fn increments_saturate_and_promote() {
        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) = Progress::new(
            Task::work(Completion::Determinate {
                completed: usize::MAX - 1,
                total: usize::MAX,
            }),
            erased_observer,
        );

        progress.increment_completed_by(5).unwrap();

        assert_eq!(
            reporter.report().root().kind,
            TaskKind::Work(Completion::Determinate {
                completed: usize::MAX,
                total: usize::MAX,
            })
        );

        let (_observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        progress.increment_completed().unwrap();

        assert_eq!(
            reporter.report().root().kind,
            TaskKind::Work(Completion::Discovering { completed: 1 })
        );

        progress.set_completion(Completion::Indeterminate).unwrap();

        let report = reporter.report();
        let report = report.root();

        assert_eq!(report.kind, TaskKind::Work(Completion::Indeterminate));
        assert_eq!((report.completed, report.total), (0, 0));
    }

    #[test]
    fn completion_setters_reject_group() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        assert_eq!(
            progress.set_completion(Completion::Determinate {
                completed: 1,
                total: 1,
            }),
            Err(UpdateError::NotWork)
        );
        assert_eq!(progress.set_completed(1), Err(UpdateError::NotWork));
        assert_eq!(progress.set_total(1), Err(UpdateError::NotWork));
        assert_eq!(progress.increment_completed(), Err(UpdateError::NotWork));
        assert_eq!(
            progress.increment_completed_by(1),
            Err(UpdateError::NotWork)
        );

        let report = reporter.report();
        let report = report.root();

        assert_eq!(report.kind, TaskKind::Group);
        assert_eq!((report.completed, report.total), (0, 0));
        assert_eq!(observer.count(), 0);
    }

    #[test]
    fn state_is_not_inferred() {
        let (_observer, erased_observer) = HintCounter::new();

        let (root, reporter, _requester) = Progress::new(Task::group(), erased_observer);
        let child = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        child
            .set_completion(Completion::Determinate {
                completed: 10,
                total: 10,
            })
            .unwrap();

        let report = reporter.report();
        let child_report = report.get(child.id()).expect("expected the child's record");

        assert_eq!(child_report.state, State::Running);
        assert_eq!(report.root().state, State::Running);

        child.set_state(State::Finished);

        assert_eq!(reporter.report().root().state, State::Running);

        child.set_state(State::Running);

        let report = reporter.report();
        let child_report = report.get(child.id()).expect("expected the child's record");

        assert_eq!(child_report.state, State::Running);
    }

    #[test]
    fn add_child_rejects_work_parent_and_invalid_weight() {
        let (observer, erased_observer) = HintCounter::new();

        let (work_parent, work_reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        let error = work_parent
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);
        assert_eq!(error.to_string(), "only group tasks can have children");
        assert!(work_reporter.report().root().links.is_empty());

        let error = work_parent
            .add_child(Task::work(Completion::Indeterminate), 0.0)
            .unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);

        let (group_observer, erased_observer) = HintCounter::new();

        let (group, group_reporter, _requester) = Progress::new(Task::group(), erased_observer);

        for weight in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let error = group
                .add_child(Task::work(Completion::Indeterminate), weight)
                .unwrap_err();

            assert_eq!(error, GraphError::InvalidWeight);
            assert_eq!(
                error.to_string(),
                "link weight must be finite and strictly positive"
            );
            assert!(group_reporter.report().root().links.is_empty());
        }

        assert_eq!(observer.count(), 0);
        assert_eq!(group_observer.count(), 0);
    }
}

mod links {
    use std::{
        collections::HashSet,
        sync::{Arc, Barrier},
        thread,
    };

    use crate::Link;

    use super::*;

    struct Fixture {
        observer: Arc<HintCounter>,
        reporter: Reporter,
        r: Progress,
        a: Progress,
        b: Progress,
        x: Progress,
        y: Progress,
    }

    fn determinate(completed: usize, total: usize) -> Completion {
        Completion::Determinate { completed, total }
    }

    fn fixture() -> Fixture {
        let (observer, erased_observer) = HintCounter::new();
        let (r, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let a = r.add_child(Task::group(), 1.0).unwrap();
        let b = r.add_child(Task::group(), 3.0).unwrap();

        let x = a.add_child(Task::work(determinate(3, 10)), 1.0).unwrap();

        b.link(&x, 1.0).unwrap();

        let y = b.add_child(Task::work(determinate(1, 1)), 3.0).unwrap();

        Fixture {
            observer,
            reporter,
            r,
            a,
            b,
            x,
            y,
        }
    }

    fn assert_fraction(actual: Option<f64>, expected: f64) {
        let actual = actual.expect("expected a fraction");

        assert!(
            (actual - expected).abs() <= 1e-12,
            "expected {expected}, got {actual}"
        );
    }

    fn sorted_links(links: &[Link]) -> Vec<Link> {
        let mut links = links.to_vec();

        links.sort_by_key(|link| link.child);

        links
    }

    #[test]
    fn shared_work_matches_weighted_example() {
        let fixture = fixture();
        let report = fixture.reporter.report();

        let ids: HashSet<_> = report.nodes.keys().copied().collect();
        let expected: HashSet<_> = [
            fixture.r.id(),
            fixture.a.id(),
            fixture.b.id(),
            fixture.x.id(),
            fixture.y.id(),
        ]
        .into_iter()
        .collect();

        assert_eq!(ids, expected);

        let a = report.get(fixture.a.id()).expect("expected A's record");

        assert_eq!((a.completed, a.total), (3, 10));
        assert_fraction(a.fraction, 0.3);
        assert_eq!(
            a.links,
            vec![Link {
                child: fixture.x.id(),
                weight: 1.0,
            }]
        );

        let b = report.get(fixture.b.id()).expect("expected B's record");

        assert_eq!((b.completed, b.total), (4, 11));
        assert_fraction(b.fraction, 0.825);
        assert_eq!(
            sorted_links(&b.links),
            vec![
                Link {
                    child: fixture.x.id(),
                    weight: 1.0,
                },
                Link {
                    child: fixture.y.id(),
                    weight: 3.0,
                },
            ]
        );

        let root = report.root();

        assert_eq!((root.completed, root.total), (7, 21));
        assert_fraction(root.fraction, 0.69375);
        assert_eq!(
            sorted_links(&root.links),
            vec![
                Link {
                    child: fixture.a.id(),
                    weight: 1.0,
                },
                Link {
                    child: fixture.b.id(),
                    weight: 3.0,
                },
            ]
        );
    }

    #[test]
    fn invalid_links_leave_graph_unchanged() {
        let fixture = fixture();
        let c = fixture.a.add_child(Task::group(), 1.0).unwrap();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let o = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        let error = fixture.x.link(&fixture.y, 1.0).unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);
        assert_eq!(error.to_string(), "only group tasks can have children");

        for weight in [0.0, f64::NAN, f64::INFINITY] {
            let error = fixture.a.link(&fixture.y, weight).unwrap_err();

            assert_eq!(error, GraphError::InvalidWeight);
            assert_eq!(
                error.to_string(),
                "link weight must be finite and strictly positive"
            );
        }

        let error = fixture.a.link(&o, 1.0).unwrap_err();

        assert_eq!(error, GraphError::ForeignNode);
        assert_eq!(
            error.to_string(),
            "the task belongs to another progress session"
        );

        let error = fixture.a.link(&fixture.a, 1.0).unwrap_err();

        assert_eq!(error, GraphError::SelfLink);
        assert_eq!(error.to_string(), "a task cannot link to itself");

        let error = fixture.a.link(&fixture.r, 1.0).unwrap_err();

        assert_eq!(error, GraphError::RootLink);
        assert_eq!(
            error.to_string(),
            "the root task cannot be linked as a child"
        );

        let error = fixture.b.link(&fixture.x, 1.0).unwrap_err();

        assert_eq!(error, GraphError::DuplicateLink);
        assert_eq!(error.to_string(), "the link already exists");

        let error = c.link(&fixture.a, 1.0).unwrap_err();

        assert_eq!(error, GraphError::Cycle);
        assert_eq!(error.to_string(), "the link would create a cycle");

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn opposing_links_commit_exactly_one() {
        let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
        let g1 = root.add_child(Task::group(), 1.0).unwrap();
        let g2 = root.add_child(Task::group(), 1.0).unwrap();

        let barrier = Arc::new(Barrier::new(2));

        let first = {
            let barrier = Arc::clone(&barrier);
            let (g1, g2) = (g1.clone(), g2.clone());

            thread::spawn(move || {
                barrier.wait();

                g1.link(&g2, 1.0)
            })
        };

        let second = {
            let barrier = Arc::clone(&barrier);
            let (g1, g2) = (g1.clone(), g2.clone());

            thread::spawn(move || {
                barrier.wait();

                g2.link(&g1, 1.0)
            })
        };

        let results = [first.join().unwrap(), second.join().unwrap()];

        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == Err(GraphError::Cycle))
                .count(),
            1
        );

        let report = reporter.report();
        let g1_links = &report.get(g1.id()).unwrap().links;
        let g2_links = &report.get(g2.id()).unwrap().links;

        let g1_to_g2 = g1_links.iter().any(|link| link.child == g2.id());
        let g2_to_g1 = g2_links.iter().any(|link| link.child == g1.id());

        assert!(g1_to_g2 ^ g2_to_g1);
    }

    #[test]
    fn set_link_weight_updates_fraction() {
        let fixture = fixture();
        let hints = fixture.observer.count();

        fixture.b.set_link_weight(fixture.y.id(), 1.0).unwrap();

        let report = fixture.reporter.report();

        assert_fraction(report.get(fixture.b.id()).unwrap().fraction, 0.65);
        assert_fraction(report.root().fraction, 0.5625);
        assert_eq!(fixture.observer.count(), hints + 1);

        assert_eq!(fixture.b.set_link_weight(fixture.y.id(), 1.0), Ok(()));
        assert_eq!(fixture.observer.count(), hints + 1);
    }

    #[test]
    fn set_link_weight_errors() {
        let fixture = fixture();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let o = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        let error = fixture.x.set_link_weight(fixture.y.id(), 1.0).unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);
        assert_eq!(error.to_string(), "only group tasks can have children");

        let error = fixture.b.set_link_weight(fixture.y.id(), -2.0).unwrap_err();

        assert_eq!(error, GraphError::InvalidWeight);
        assert_eq!(
            error.to_string(),
            "link weight must be finite and strictly positive"
        );

        let error = fixture.a.set_link_weight(o.id(), 1.0).unwrap_err();

        assert_eq!(error, GraphError::UnknownNode);
        assert_eq!(error.to_string(), "no such task in this progress session");

        let error = fixture.a.set_link_weight(fixture.y.id(), 1.0).unwrap_err();

        assert_eq!(error, GraphError::MissingLink);
        assert_eq!(error.to_string(), "no such link");

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }
}

mod actions {
    use std::sync::Arc;

    use crate::{ActionDescriptor, ActionKind};

    use super::*;

    #[test]
    fn registration_is_advertised() {
        let (observer, erased_observer) = HintCounter::new();
        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        let hints = observer.count();
        let id = progress.register_action(ActionKind::Cancel, || {});

        assert_eq!(
            reporter.report().root().actions,
            vec![ActionDescriptor {
                id,
                kind: ActionKind::Cancel,
            }]
        );
        assert_eq!(observer.count(), hints + 1);
    }

    #[test]
    fn replacement_gets_fresh_id_and_drops_old_handler() {
        let (_observer, erased_observer) = HintCounter::new();
        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        let id1 = progress.register_action(ActionKind::Cancel, move || {
            let _ = Arc::strong_count(&captured);
        });
        let id2 = progress.register_action(ActionKind::Cancel, || {});

        assert_ne!(id1, id2);
        assert_eq!(
            reporter.report().root().actions,
            vec![ActionDescriptor {
                id: id2,
                kind: ActionKind::Cancel,
            }]
        );
        assert_eq!(Arc::strong_count(&token), 1);
    }

    #[test]
    fn kinds_and_custom_keys_are_unique_per_task() {
        let (_observer, erased_observer) = HintCounter::new();
        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        let cancel = progress.register_action(ActionKind::Cancel, || {});
        let pause = progress.register_action(ActionKind::Pause, || {});
        let resume = progress.register_action(ActionKind::Resume, || {});
        let retry = progress.register_action(
            ActionKind::Custom {
                key: "retry".into(),
                label: "Retry".into(),
            },
            || {},
        );
        let skip = progress.register_action(
            ActionKind::Custom {
                key: "skip".into(),
                label: "Skip".into(),
            },
            || {},
        );
        let retry_again = progress.register_action(
            ActionKind::Custom {
                key: "retry".into(),
                label: "Try again".into(),
            },
            || {},
        );

        assert_ne!(retry, retry_again);

        let mut actions = reporter.report().root().actions.clone();

        actions.sort_by_key(|action| action.id);

        assert_eq!(
            actions,
            vec![
                ActionDescriptor {
                    id: cancel,
                    kind: ActionKind::Cancel,
                },
                ActionDescriptor {
                    id: pause,
                    kind: ActionKind::Pause,
                },
                ActionDescriptor {
                    id: resume,
                    kind: ActionKind::Resume,
                },
                ActionDescriptor {
                    id: skip,
                    kind: ActionKind::Custom {
                        key: "skip".into(),
                        label: "Skip".into(),
                    },
                },
                ActionDescriptor {
                    id: retry_again,
                    kind: ActionKind::Custom {
                        key: "retry".into(),
                        label: "Try again".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn remove_action_by_id() {
        let (observer, erased_observer) = HintCounter::new();
        let (r, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let p = r
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let q = r
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        let p_id = p.register_action(ActionKind::Cancel, move || {
            let _ = Arc::strong_count(&captured);
        });
        let q_id = q.register_action(ActionKind::Pause, || {});

        let hints = observer.count();

        p.remove_action(p_id);

        let report = reporter.report();

        assert!(report.get(p.id()).unwrap().actions.is_empty());
        assert_eq!(Arc::strong_count(&token), 1);
        assert_eq!(observer.count(), hints + 1);

        p.remove_action(p_id);
        p.remove_action(q_id);

        let report = reporter.report();

        assert_eq!(observer.count(), hints + 1);
        assert_eq!(
            report.get(q.id()).unwrap().actions,
            vec![ActionDescriptor {
                id: q_id,
                kind: ActionKind::Pause,
            }]
        );
    }

    #[test]
    fn pruning_releases_handlers() {
        let (_observer, erased_observer) = HintCounter::new();
        let (r, _reporter, _requester) = Progress::new(Task::group(), erased_observer);
        let x = r
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        x.register_action(ActionKind::Cancel, move || {
            let _ = Arc::strong_count(&captured);
        });

        r.unlink(x.id()).unwrap();
        drop(x);

        assert_eq!(Arc::strong_count(&token), 1);
    }

    #[test]
    fn closure_releases_handlers_keeps_descriptors() {
        let (_observer, erased_observer) = HintCounter::new();
        let (root, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        let id = root.register_action(ActionKind::Resume, move || {
            let _ = Arc::strong_count(&captured);
        });

        drop(root);

        assert_eq!(Arc::strong_count(&token), 1);
        assert_eq!(
            reporter.report().root().actions,
            vec![ActionDescriptor {
                id,
                kind: ActionKind::Resume,
            }]
        );
    }
}

mod fixtures {
    use super::*;

    fn assert_children(report: &crate::Report, expected_links: usize) {
        for link in &report.root().links {
            let child = report.get(link.child).expect("expected the child's record");

            assert_eq!(child.links.len(), expected_links);
        }
    }

    #[test]
    fn hierarchy_shapes() {
        let (leaves, reporter, _requester) = test_utils::make_hierarchy();
        let report = reporter.report();

        assert_eq!(leaves.len(), 100);
        assert_eq!(report.nodes.len(), 111);
        assert_eq!(report.root().links.len(), 10);
        assert_eq!((report.root().completed, report.root().total), (0, 1000));

        assert_children(&report, 10);

        let (leaves, reporter, _requester) = test_utils::make_shared_hierarchy();
        let report = reporter.report();

        assert_eq!(leaves.len(), 100);
        assert_eq!(report.nodes.len(), 111);
        assert_eq!(report.root().links.len(), 10);
        assert_eq!((report.root().completed, report.root().total), (0, 2000));

        assert_children(&report, 20);
    }
}

mod retention {
    use std::{collections::HashSet, sync::Arc};

    use crate::Link;

    use super::*;

    struct Fixture {
        observer: Arc<HintCounter>,
        reporter: Reporter,
        a: Progress,
        b: Progress,
        x: Progress,
        y: Progress,
    }

    fn determinate(completed: usize, total: usize) -> Completion {
        Completion::Determinate { completed, total }
    }

    fn fixture() -> Fixture {
        let (observer, erased_observer) = HintCounter::new();
        let (r, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let a = r.add_child(Task::group(), 1.0).unwrap();
        let b = r.add_child(Task::group(), 3.0).unwrap();

        let x = a.add_child(Task::work(determinate(3, 10)), 1.0).unwrap();

        b.link(&x, 1.0).unwrap();

        let y = b.add_child(Task::work(determinate(1, 1)), 3.0).unwrap();

        Fixture {
            observer,
            reporter,
            a,
            b,
            x,
            y,
        }
    }

    #[test]
    fn unlink_one_of_two_parents_keeps_task() {
        let fixture = fixture();
        let hints = fixture.observer.count();

        assert_eq!(fixture.a.unlink(fixture.x.id()), Ok(()));

        let report = fixture.reporter.report();

        assert!(report.get(fixture.x.id()).is_some());
        assert!(report.get(fixture.a.id()).unwrap().links.is_empty());
        assert!(report.get(fixture.b.id()).unwrap().links.contains(&Link {
            child: fixture.x.id(),
            weight: 1.0,
        }));
        assert_eq!(fixture.observer.count(), hints + 1);
    }

    #[test]
    fn held_unreachable_task_updates_and_relinks() {
        let fixture = fixture();

        assert_eq!(fixture.a.unlink(fixture.x.id()), Ok(()));
        assert_eq!(fixture.b.unlink(fixture.x.id()), Ok(()));

        assert_eq!(fixture.reporter.report().get(fixture.x.id()), None);

        assert_eq!(fixture.x.set_completion(determinate(9, 10)), Ok(()));

        fixture.a.link(&fixture.x, 2.0).unwrap();

        let report = fixture.reporter.report();
        let record = report.get(fixture.x.id()).expect("expected X's record");

        assert_eq!(record.id, fixture.x.id());
        assert_eq!(record.kind, TaskKind::Work(determinate(9, 10)));
        assert_eq!(
            report.get(fixture.a.id()).unwrap().links,
            vec![Link {
                child: fixture.x.id(),
                weight: 2.0,
            }]
        );
    }

    #[test]
    fn dropping_last_handle_prunes_unlinked_task() {
        let fixture = fixture();

        fixture.a.unlink(fixture.x.id()).unwrap();
        fixture.b.unlink(fixture.x.id()).unwrap();

        let probe = Arc::downgrade(&fixture.x.node);
        let x_id = fixture.x.id();

        drop(fixture.x);

        assert!(probe.upgrade().is_none());
        assert_eq!(fixture.a.unlink(x_id), Err(GraphError::UnknownNode));

        let new_child = fixture.a.add_child(Task::group(), 1.0).unwrap();

        assert_ne!(new_child.id(), x_id);
    }

    #[test]
    fn pruning_cascades_and_respects_retention() {
        let (_observer, erased_observer) = HintCounter::new();
        let (r, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let g = r.add_child(Task::group(), 1.0).unwrap();
        let w = g.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();
        let s = g.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();
        let h = g.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();

        r.link(&s, 1.0).unwrap();

        let g_probe = Arc::downgrade(&g.node);
        let w_probe = Arc::downgrade(&w.node);
        let s_probe = Arc::downgrade(&s.node);
        let g_id = g.id();
        let s_id = s.id();

        drop(g);
        drop(w);
        drop(s);

        assert_eq!(r.unlink(g_id), Ok(()));

        assert!(g_probe.upgrade().is_none());
        assert!(w_probe.upgrade().is_none());
        assert!(s_probe.upgrade().is_some());

        let report = reporter.report();

        assert_eq!(report.get(s_id).expect("expected S under R").id, s_id);
        assert_eq!(report.get(h.id()), None);
        assert_eq!(h.set_completed(1), Ok(()));
        assert_eq!(r.link(&h, 1.0), Ok(()));
        assert!(reporter.report().get(h.id()).is_some());
    }

    #[test]
    fn unlink_noop_and_errors() {
        let fixture = fixture();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let o = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        assert_eq!(fixture.a.unlink(fixture.y.id()), Ok(()));
        assert_eq!(fixture.x.unlink(fixture.y.id()), Err(GraphError::NotAGroup));
        assert_eq!(fixture.a.unlink(o.id()), Err(GraphError::UnknownNode));

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn root_retained_without_handles() {
        let (_observer, erased_observer) = HintCounter::new();
        let (r, reporter, _requester) = Progress::new(Task::group(), erased_observer);
        let root_id = r.id();
        let c = r
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let c_id = c.id();

        drop(r);

        let report = reporter.report();
        let ids: HashSet<_> = report.nodes.keys().copied().collect();

        assert_eq!(report.root, root_id);
        assert_eq!(ids, [root_id, c_id].into_iter().collect());
    }
}
