use super::*;

use crate::observer::NopObserver;
use crate::task::TaskKind;
use crate::test_support::{assert_fraction, determinate, shared_graph, sorted_links, HintCounter};

#[test]
fn id_monotonically_increments() {
    let ids: Vec<_> = (0..1000).map(|_| ProgressId::new_unique()).collect();

    for window in ids.windows(2) {
        let [previous, next] = window else {
            panic!("expected window of size 2");
        };

        assert!(previous.0 < next.0);
    }
}

#[test]
fn allocate_id_refuses_to_wrap() {
    let counter = AtomicUsize::new(usize::MAX - 1);

    assert_eq!(allocate_id(&counter), usize::MAX - 1);

    let panic = std::panic::catch_unwind(|| allocate_id(&counter))
        .expect_err("allocating past usize::MAX panics");

    assert_eq!(
        *panic
            .downcast_ref::<&str>()
            .expect("the panic payload is a string"),
        "identifier space exhausted"
    );
    assert_eq!(counter.load(Ordering::Relaxed), usize::MAX);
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

mod concurrent {
    use super::*;

    #[test]
    fn concurrent_updates() {
        let (observer, erased_observer) = HintCounter::new();

        let (progress, reporter, _requester) =
            Progress::new(Task::work(Completion::Indeterminate), erased_observer);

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

        for handle in handles {
            handle.join().unwrap();
        }

        let report = reporter.report();
        let completed = report.root().completed;

        assert!(
            (0..10).any(|thread| completed == thread * 100 + 99),
            "expected one thread's last write, got {completed}"
        );
        assert_eq!(
            report.root().kind,
            TaskKind::Work(Completion::Discovering { completed })
        );
        assert_eq!(observer.count(), 1000);
    }
}

mod typed_updates {
    use super::*;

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

    #[test]
    fn shared_work_matches_weighted_example() {
        let fixture = shared_graph();
        let report = fixture.reporter.report();

        let ids: HashSet<_> = report.nodes.keys().copied().collect();
        let expected: HashSet<_> = [
            fixture.root.id(),
            fixture.left.id(),
            fixture.right.id(),
            fixture.shared.id(),
            fixture.cover.id(),
        ]
        .into_iter()
        .collect();

        assert_eq!(ids, expected);

        let left_record = report
            .get(fixture.left.id())
            .expect("expected the left group's record");

        assert_eq!((left_record.completed, left_record.total), (3, 10));
        assert_fraction(left_record.fraction, 0.3);
        assert_eq!(
            left_record.links,
            vec![Link {
                child: fixture.shared.id(),
                weight: 1.0,
            }]
        );

        let right_record = report
            .get(fixture.right.id())
            .expect("expected the right group's record");

        assert_eq!((right_record.completed, right_record.total), (4, 11));
        assert_fraction(right_record.fraction, 0.825);
        assert_eq!(
            sorted_links(&right_record.links),
            vec![
                Link {
                    child: fixture.shared.id(),
                    weight: 1.0,
                },
                Link {
                    child: fixture.cover.id(),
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
                    child: fixture.left.id(),
                    weight: 1.0,
                },
                Link {
                    child: fixture.right.id(),
                    weight: 3.0,
                },
            ]
        );
    }

    #[test]
    fn work_task_with_invalid_weight_is_not_a_group() {
        let fixture = shared_graph();
        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        assert_eq!(
            fixture.shared.link(&fixture.cover, 0.0),
            Err(GraphError::NotAGroup)
        );
        assert_eq!(
            fixture.shared.set_link_weight(fixture.cover.id(), f64::NAN),
            Err(GraphError::NotAGroup)
        );

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn invalid_links_leave_graph_unchanged() {
        let fixture = shared_graph();
        let nested = fixture.left.add_child(Task::group(), 1.0).unwrap();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let foreign = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        let error = fixture.shared.link(&fixture.cover, 1.0).unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);
        assert_eq!(error.to_string(), "only group tasks can have children");

        for weight in [0.0, f64::NAN, f64::INFINITY] {
            let error = fixture.left.link(&fixture.cover, weight).unwrap_err();

            assert_eq!(error, GraphError::InvalidWeight);
            assert_eq!(
                error.to_string(),
                "link weight must be finite and strictly positive"
            );
        }

        let error = fixture.left.link(&foreign, 1.0).unwrap_err();

        assert_eq!(error, GraphError::ForeignNode);
        assert_eq!(
            error.to_string(),
            "the task belongs to another progress session"
        );

        let error = fixture.left.link(&fixture.left, 1.0).unwrap_err();

        assert_eq!(error, GraphError::SelfLink);
        assert_eq!(error.to_string(), "a task cannot link to itself");

        let error = fixture.left.link(&fixture.root, 1.0).unwrap_err();

        assert_eq!(error, GraphError::RootLink);
        assert_eq!(
            error.to_string(),
            "the root task cannot be linked as a child"
        );

        let error = fixture.right.link(&fixture.shared, 1.0).unwrap_err();

        assert_eq!(error, GraphError::DuplicateLink);
        assert_eq!(error.to_string(), "the link already exists");

        let error = nested.link(&fixture.left, 1.0).unwrap_err();

        assert_eq!(error, GraphError::Cycle);
        assert_eq!(error.to_string(), "the link would create a cycle");

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn opposing_links_commit_exactly_one() {
        let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(NopObserver));
        let first = root.add_child(Task::group(), 1.0).unwrap();
        let second = root.add_child(Task::group(), 1.0).unwrap();

        let barrier = Arc::new(Barrier::new(2));

        let first_thread = {
            let barrier = Arc::clone(&barrier);
            let (first, second) = (first.clone(), second.clone());

            thread::spawn(move || {
                barrier.wait();

                first.link(&second, 1.0)
            })
        };

        let second_thread = {
            let barrier = Arc::clone(&barrier);
            let (first, second) = (first.clone(), second.clone());

            thread::spawn(move || {
                barrier.wait();

                second.link(&first, 1.0)
            })
        };

        let results = [first_thread.join().unwrap(), second_thread.join().unwrap()];

        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == Err(GraphError::Cycle))
                .count(),
            1
        );

        let report = reporter.report();
        let first_links = &report.get(first.id()).unwrap().links;
        let second_links = &report.get(second.id()).unwrap().links;

        let first_to_second = first_links.iter().any(|link| link.child == second.id());
        let second_to_first = second_links.iter().any(|link| link.child == first.id());

        assert!(first_to_second ^ second_to_first);
    }

    #[test]
    fn set_link_weight_updates_fraction() {
        let fixture = shared_graph();
        let hints = fixture.observer.count();

        fixture
            .right
            .set_link_weight(fixture.cover.id(), 1.0)
            .unwrap();

        let report = fixture.reporter.report();

        assert_fraction(report.get(fixture.right.id()).unwrap().fraction, 0.65);
        assert_fraction(report.root().fraction, 0.5625);
        assert_eq!(fixture.observer.count(), hints + 1);

        assert_eq!(
            fixture.right.set_link_weight(fixture.cover.id(), 1.0),
            Ok(())
        );
        assert_eq!(fixture.observer.count(), hints + 1);
    }

    #[test]
    fn set_link_weight_errors() {
        let fixture = shared_graph();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let foreign = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        let error = fixture
            .shared
            .set_link_weight(fixture.cover.id(), 1.0)
            .unwrap_err();

        assert_eq!(error, GraphError::NotAGroup);
        assert_eq!(error.to_string(), "only group tasks can have children");

        let error = fixture
            .right
            .set_link_weight(fixture.cover.id(), -2.0)
            .unwrap_err();

        assert_eq!(error, GraphError::InvalidWeight);
        assert_eq!(
            error.to_string(),
            "link weight must be finite and strictly positive"
        );

        let error = fixture.left.set_link_weight(foreign.id(), 1.0).unwrap_err();

        assert_eq!(error, GraphError::UnknownNode);
        assert_eq!(error.to_string(), "no such task in this progress session");

        let error = fixture
            .left
            .set_link_weight(fixture.cover.id(), 1.0)
            .unwrap_err();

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
        let (root, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let first = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let second = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        let first_id = first.register_action(ActionKind::Cancel, move || {
            let _ = Arc::strong_count(&captured);
        });
        let second_id = second.register_action(ActionKind::Pause, || {});

        let hints = observer.count();

        first.remove_action(first_id);

        let report = reporter.report();

        assert!(report.get(first.id()).unwrap().actions.is_empty());
        assert_eq!(Arc::strong_count(&token), 1);
        assert_eq!(observer.count(), hints + 1);

        first.remove_action(first_id);
        first.remove_action(second_id);

        let report = reporter.report();

        assert_eq!(observer.count(), hints + 1);
        assert_eq!(
            report.get(second.id()).unwrap().actions,
            vec![ActionDescriptor {
                id: second_id,
                kind: ActionKind::Pause,
            }]
        );
    }

    #[test]
    fn pruning_releases_handlers() {
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, _requester) = Progress::new(Task::group(), erased_observer);
        let child = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let token = Arc::new(());
        let captured = Arc::clone(&token);

        child.register_action(ActionKind::Cancel, move || {
            let _ = Arc::strong_count(&captured);
        });

        root.unlink(child.id()).unwrap();
        drop(child);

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

    #[test]
    fn unlink_one_of_two_parents_keeps_task() {
        let fixture = shared_graph();
        let hints = fixture.observer.count();

        assert_eq!(fixture.left.unlink(fixture.shared.id()), Ok(()));

        let report = fixture.reporter.report();

        assert!(report.get(fixture.shared.id()).is_some());
        assert!(report.get(fixture.left.id()).unwrap().links.is_empty());
        assert!(report
            .get(fixture.right.id())
            .unwrap()
            .links
            .contains(&Link {
                child: fixture.shared.id(),
                weight: 1.0,
            }));
        assert_eq!(fixture.observer.count(), hints + 1);
    }

    #[test]
    fn held_unreachable_task_updates_and_relinks() {
        let fixture = shared_graph();

        assert_eq!(fixture.left.unlink(fixture.shared.id()), Ok(()));
        assert_eq!(fixture.right.unlink(fixture.shared.id()), Ok(()));

        assert_eq!(fixture.reporter.report().get(fixture.shared.id()), None);

        assert_eq!(fixture.shared.set_completion(determinate(9, 10)), Ok(()));

        fixture.left.link(&fixture.shared, 2.0).unwrap();

        let report = fixture.reporter.report();
        let record = report
            .get(fixture.shared.id())
            .expect("expected the shared task's record");

        assert_eq!(record.id, fixture.shared.id());
        assert_eq!(record.kind, TaskKind::Work(determinate(9, 10)));
        assert_eq!(
            report.get(fixture.left.id()).unwrap().links,
            vec![Link {
                child: fixture.shared.id(),
                weight: 2.0,
            }]
        );
    }

    #[test]
    fn dropping_last_handle_prunes_unlinked_task() {
        let fixture = shared_graph();

        fixture.left.unlink(fixture.shared.id()).unwrap();
        fixture.right.unlink(fixture.shared.id()).unwrap();

        let probe = Arc::downgrade(&fixture.shared.node);
        let shared_id = fixture.shared.id();

        drop(fixture.shared);

        assert!(probe.upgrade().is_none());
        assert_eq!(fixture.left.unlink(shared_id), Err(GraphError::UnknownNode));

        let new_child = fixture.left.add_child(Task::group(), 1.0).unwrap();

        assert_ne!(new_child.id(), shared_id);
    }

    #[test]
    fn clone_keeps_unlinked_task_alive_after_original_drops() {
        let fixture = shared_graph();

        fixture.left.unlink(fixture.shared.id()).unwrap();
        fixture.right.unlink(fixture.shared.id()).unwrap();

        let clone = fixture.shared.clone();
        let probe = Arc::downgrade(&fixture.shared.node);
        let shared_id = fixture.shared.id();

        drop(fixture.shared);

        assert!(probe.upgrade().is_some());
        assert_eq!(clone.set_completion(determinate(7, 10)), Ok(()));
        assert_eq!(fixture.left.link(&clone, 2.0), Ok(()));

        let report = fixture.reporter.report();

        assert_eq!(
            report
                .get(shared_id)
                .expect("expected the shared task's record")
                .kind,
            TaskKind::Work(determinate(7, 10))
        );
        assert_eq!(
            report.get(fixture.left.id()).unwrap().links,
            vec![Link {
                child: shared_id,
                weight: 2.0,
            }]
        );

        assert_eq!(fixture.left.unlink(shared_id), Ok(()));

        drop(clone);

        assert!(probe.upgrade().is_none());
        assert_eq!(fixture.left.unlink(shared_id), Err(GraphError::UnknownNode));
    }

    #[test]
    fn pruning_cascades_and_respects_retention() {
        let (_observer, erased_observer) = HintCounter::new();
        let (root, reporter, _requester) = Progress::new(Task::group(), erased_observer);

        let group = root.add_child(Task::group(), 1.0).unwrap();
        let work = group.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();
        let shared = group.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();
        let held = group.add_child(Task::work(determinate(1, 1)), 1.0).unwrap();

        root.link(&shared, 1.0).unwrap();

        let group_probe = Arc::downgrade(&group.node);
        let work_probe = Arc::downgrade(&work.node);
        let shared_probe = Arc::downgrade(&shared.node);
        let group_id = group.id();
        let shared_id = shared.id();

        drop(group);
        drop(work);
        drop(shared);

        assert_eq!(root.unlink(group_id), Ok(()));

        assert!(group_probe.upgrade().is_none());
        assert!(work_probe.upgrade().is_none());
        assert!(shared_probe.upgrade().is_some());

        let report = reporter.report();

        assert_eq!(
            report
                .get(shared_id)
                .expect("expected the shared task under the root")
                .id,
            shared_id
        );
        assert_eq!(report.get(held.id()), None);
        assert_eq!(held.set_completed(1), Ok(()));
        assert_eq!(root.link(&held, 1.0), Ok(()));
        assert!(reporter.report().get(held.id()).is_some());
    }

    #[test]
    fn unlink_noop_and_errors() {
        let fixture = shared_graph();

        let (other, _other_reporter, _requester) =
            Progress::new(Task::group(), Arc::new(NopObserver));
        let foreign = other
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();

        let before = fixture.reporter.report();
        let hints = fixture.observer.count();

        assert_eq!(fixture.left.unlink(fixture.cover.id()), Ok(()));
        assert_eq!(
            fixture.shared.unlink(fixture.cover.id()),
            Err(GraphError::NotAGroup)
        );
        assert_eq!(
            fixture.left.unlink(foreign.id()),
            Err(GraphError::UnknownNode)
        );

        assert_eq!(fixture.reporter.report(), before);
        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn root_retained_without_handles() {
        let (_observer, erased_observer) = HintCounter::new();
        let (root, reporter, _requester) = Progress::new(Task::group(), erased_observer);
        let root_id = root.id();
        let child = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let child_id = child.id();

        drop(root);

        let report = reporter.report();
        let ids: HashSet<_> = report.nodes.keys().copied().collect();

        assert_eq!(report.root, root_id);
        assert_eq!(ids, [root_id, child_id].into_iter().collect());
    }
}
