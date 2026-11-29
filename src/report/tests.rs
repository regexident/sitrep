use crate::{
    test_support::{assert_fraction, determinate, shared_graph, sorted_links, HintCounter},
    ActionKind, Completion, Link, Progress, Reporter, Task, TaskKind,
};

fn new_work(completion: Completion) -> (Progress, Reporter) {
    let (_observer, observer) = HintCounter::new();
    let (progress, reporter, _requester) = Progress::new(Task::work(completion), observer);

    (progress, reporter)
}

fn new_group() -> (Progress, Reporter) {
    let (_observer, observer) = HintCounter::new();
    let (progress, reporter, _requester) = Progress::new(Task::group(), observer);

    (progress, reporter)
}

mod aggregation {
    use super::*;

    #[test]
    fn work_counts_are_literal() {
        let (_progress, reporter) = new_work(Completion::Determinate {
            completed: 15,
            total: 10,
        });

        let report = reporter.report();

        assert_eq!((report.root().completed, report.root().total), (15, 10));
        assert_fraction(report.root().fraction, 1.0);
    }

    #[test]
    fn ineligible_children_count_but_do_not_weigh() {
        let (root, reporter) = new_group();

        let _first = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 1,
                    total: 4,
                }),
                1.0,
            )
            .unwrap();
        let zero_completed = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 0,
                    total: 0,
                }),
                5.0,
            )
            .unwrap();
        let zero_total = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 5,
                    total: 0,
                }),
                5.0,
            )
            .unwrap();
        let discovering = root
            .add_child(Task::work(Completion::Discovering { completed: 2 }), 1000.0)
            .unwrap();
        let indeterminate = root
            .add_child(Task::work(Completion::Indeterminate), 1000.0)
            .unwrap();

        let report = reporter.report();

        let find = |id| report.get(id).expect("expected a record");

        let zero_completed_report = find(zero_completed.id());

        assert_eq!(
            (zero_completed_report.completed, zero_completed_report.total),
            (0, 0)
        );
        assert_eq!(zero_completed_report.fraction, None);

        let zero_total_report = find(zero_total.id());

        assert_eq!(
            (zero_total_report.completed, zero_total_report.total),
            (5, 0)
        );
        assert_eq!(zero_total_report.fraction, None);

        let discovering_report = find(discovering.id());

        assert_eq!(
            (discovering_report.completed, discovering_report.total),
            (2, 0)
        );
        assert_eq!(discovering_report.fraction, None);

        let indeterminate_report = find(indeterminate.id());

        assert_eq!(
            (indeterminate_report.completed, indeterminate_report.total),
            (0, 0)
        );
        assert_eq!(indeterminate_report.fraction, None);

        assert_eq!((report.root().completed, report.root().total), (8, 4));
        assert_fraction(report.root().fraction, 0.25);
    }

    #[test]
    fn empty_group_has_no_fraction() {
        let (_root, reporter) = new_group();

        let report = reporter.report();

        assert_eq!((report.root().completed, report.root().total), (0, 0));
        assert_eq!(report.root().fraction, None);
        assert_eq!(report.root().kind, TaskKind::Group);
    }

    #[test]
    fn nested_weighted_mean() {
        let (root, reporter) = new_group();

        let group = root.add_child(Task::group(), 1.0).unwrap();
        let _third = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 3,
                    total: 4,
                }),
                3.0,
            )
            .unwrap();
        let _first = group
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 1,
                    total: 4,
                }),
                2.0,
            )
            .unwrap();

        let report = reporter.report();

        let group_report = report
            .get(group.id())
            .expect("expected the child group's record");

        assert_eq!((group_report.completed, group_report.total), (1, 4));
        assert_fraction(group_report.fraction, 0.25);

        assert_eq!((report.root().completed, report.root().total), (4, 8));
        assert_fraction(report.root().fraction, 0.625);
    }

    #[test]
    fn max_weights_stay_in_range() {
        let (root, reporter) = new_group();

        let _left = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 1,
                    total: 4,
                }),
                f64::MAX,
            )
            .unwrap();
        let _right = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 3,
                    total: 4,
                }),
                f64::MAX,
            )
            .unwrap();

        assert_fraction(reporter.report().root().fraction, 0.5);
    }

    #[test]
    fn path_sums_saturate() {
        let (root, reporter) = new_group();

        let _left = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: usize::MAX,
                    total: usize::MAX,
                }),
                1.0,
            )
            .unwrap();
        let _right = root
            .add_child(
                Task::work(Completion::Determinate {
                    completed: usize::MAX,
                    total: usize::MAX,
                }),
                1.0,
            )
            .unwrap();

        let report = reporter.report();

        assert_eq!(
            (report.root().completed, report.root().total),
            (usize::MAX, usize::MAX)
        );
        assert_fraction(report.root().fraction, 1.0);
    }
}

mod records {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn one_record_per_task_with_weighted_links() {
        let (root, reporter) = new_group();

        let group = root.add_child(Task::group(), 2.5).unwrap();
        let work = root
            .add_child(Task::work(Completion::Indeterminate), 1.0)
            .unwrap();
        let leaf = group
            .add_child(
                Task::work(Completion::Determinate {
                    completed: 1,
                    total: 2,
                }),
                1.0,
            )
            .unwrap();

        let report = reporter.report();

        assert_eq!(report.root, root.id());
        assert_eq!(report.root().id, root.id());

        let ids: HashSet<_> = report.nodes.keys().copied().collect();
        let expected: HashSet<_> = [root.id(), group.id(), leaf.id(), work.id()]
            .into_iter()
            .collect();

        assert_eq!(ids, expected);
        assert_eq!(
            sorted_links(&report.root().links),
            vec![
                Link {
                    child: group.id(),
                    weight: 2.5,
                },
                Link {
                    child: work.id(),
                    weight: 1.0,
                },
            ]
        );
        assert_eq!(
            report.get(group.id()).unwrap().links,
            vec![Link {
                child: leaf.id(),
                weight: 1.0,
            }]
        );
        assert!(report.get(leaf.id()).unwrap().links.is_empty());
        assert!(report.get(work.id()).unwrap().links.is_empty());
        assert_eq!(
            report.get(leaf.id()).unwrap().kind,
            TaskKind::Work(Completion::Determinate {
                completed: 1,
                total: 2,
            })
        );
    }

    #[test]
    fn work_root_and_unknown_id() {
        let (_observer, observer) = HintCounter::new();

        let (_progress, reporter, _requester) = Progress::new(
            Task::work(Completion::Discovering { completed: 3 }),
            observer,
        );

        let (foreign, _foreign_reporter) = new_work(Completion::Indeterminate);

        let report = reporter.report();
        let root = report.root();

        assert_eq!(report.nodes.len(), 1);
        assert_eq!((root.completed, root.total), (3, 0));
        assert_eq!(root.fraction, None);
        assert!(root.links.is_empty());
        assert_eq!(report.get(foreign.id()), None);
    }
}

mod actions {
    use super::*;

    #[test]
    fn get_action_matches_kind_and_custom_key() {
        let (root, reporter) = new_group();

        let cancel = root.register_action(ActionKind::Cancel, || {});
        let retry = root.register_action(
            ActionKind::Custom {
                key: "retry".into(),
                label: "Retry".into(),
            },
            || {},
        );

        let report = reporter.report();

        assert_eq!(
            report.root().get_action(ActionKind::Cancel).unwrap().id,
            cancel
        );
        assert_eq!(
            report
                .root()
                .get_action(&ActionKind::Custom {
                    key: "retry".into(),
                    label: "A different label".into(),
                })
                .unwrap()
                .id,
            retry
        );
        assert!(report.root().get_action(ActionKind::Pause).is_none());
    }
}

mod capture {
    use std::{
        cell::{Cell, RefCell},
        collections::HashSet,
        rc::Rc,
        sync::mpsc,
        thread,
        time::Duration,
    };

    use super::*;
    use crate::{
        sync_point::{self, SyncPoint},
        ProgressId, TaskUpdate,
    };

    fn work_kind(completed: usize, total: usize) -> TaskKind {
        TaskKind::Work(determinate(completed, total))
    }

    fn link(child: ProgressId, weight: f64) -> Link {
        Link { child, weight }
    }

    #[test]
    fn edits_after_capture_are_excluded_until_next_read() {
        let (root, reporter) = new_group();
        let child = root.add_child(Task::group(), 1.0).unwrap();
        let leaf = child.add_child(Task::work(determinate(1, 2)), 1.0).unwrap();

        let root_id = root.id();
        let child_id = child.id();
        let leaf_id = leaf.id();

        let added = Rc::new(RefCell::new(Vec::new()));
        let added_in_hook = Rc::clone(&added);
        let mut edited = false;

        let hook = {
            let root = root.clone();
            let child = child.clone();

            sync_point::set_hook(move |point| {
                if point != SyncPoint::TopologyReadReleased || edited {
                    return;
                }

                edited = true;

                let new_work = child
                    .add_child(Task::work(Completion::Indeterminate), 1.0)
                    .expect("a group accepts children");
                let new_group = root
                    .add_child(Task::group(), 2.0)
                    .expect("a group accepts children");
                added_in_hook.borrow_mut().extend([new_work, new_group]);
            })
        };

        let first = reporter.report();

        drop(hook);

        let first_ids: HashSet<_> = first.nodes.keys().copied().collect();
        let expected: HashSet<_> = [root_id, child_id, leaf_id].into_iter().collect();

        assert_eq!(first_ids, expected);
        assert_eq!(first.root().links, vec![link(child_id, 1.0)]);
        assert_eq!(first.get(child_id).unwrap().links, vec![link(leaf_id, 1.0)]);

        let added = added.borrow();
        let new_work_id = added[0].id();
        let new_group_id = added[1].id();

        let second = reporter.report();
        let second_ids: HashSet<_> = second.nodes.keys().copied().collect();
        let expected: HashSet<_> = [root_id, child_id, leaf_id, new_work_id, new_group_id]
            .into_iter()
            .collect();

        assert_eq!(second_ids, expected);
        assert_eq!(
            sorted_links(&second.get(child_id).unwrap().links),
            vec![link(leaf_id, 1.0), link(new_work_id, 1.0)]
        );
    }

    #[test]
    fn edits_during_sampling_keep_records_and_aggregates_consistent() {
        let (root, reporter) = new_group();
        let first = root
            .add_child(Task::work(determinate(0, 2)).label("x1"), 1.0)
            .unwrap();
        let second = root
            .add_child(Task::work(determinate(0, 4)).label("y1"), 1.0)
            .unwrap();

        let first_id = first.id();
        let second_id = second.id();

        let mut hits = 0;
        let first_in_hook = first.clone();
        let second_in_hook = second.clone();

        let hook = sync_point::set_hook(move |point| {
            let SyncPoint::BeforeSample(id) = point else {
                return;
            };

            if id != first_id && id != second_id {
                return;
            }

            hits += 1;

            if hits == 2 {
                first_in_hook
                    .update(
                        TaskUpdate::new()
                            .label(Some("x2".into()))
                            .completion(determinate(2, 2)),
                    )
                    .unwrap();
                second_in_hook
                    .update(
                        TaskUpdate::new()
                            .label(Some("y2".into()))
                            .completion(determinate(1, 4)),
                    )
                    .unwrap();
            }
        });

        let report = reporter.report();

        drop(hook);

        let first_record = report
            .get(first_id)
            .expect("expected the first task's record");
        let second_record = report
            .get(second_id)
            .expect("expected the second task's record");

        let first_old =
            first_record.label.as_deref() == Some("x1") && first_record.kind == work_kind(0, 2);
        let first_new =
            first_record.label.as_deref() == Some("x2") && first_record.kind == work_kind(2, 2);
        let second_old =
            second_record.label.as_deref() == Some("y1") && second_record.kind == work_kind(0, 4);
        let second_new =
            second_record.label.as_deref() == Some("y2") && second_record.kind == work_kind(1, 4);

        assert!(
            (first_old && second_new) || (first_new && second_old),
            "expected one old and one new record, got X: {first_record:?}, Y: {second_record:?}"
        );

        assert_eq!(
            report.root().completed,
            first_record.completed + second_record.completed
        );
        assert_eq!(
            report.root().total,
            first_record.total + second_record.total
        );

        let expected_fraction =
            (first_record.fraction.unwrap() + second_record.fraction.unwrap()) / 2.0;

        assert_fraction(report.root().fraction, expected_fraction);
    }

    #[test]
    fn batch_edit_is_sampled_whole() {
        let (task, reporter) = new_work(determinate(0, 5));

        task.set_label(Some("old".into()));

        let task_id = task.id();
        let (edited_sender, edited_receiver) = mpsc::channel();
        let (sampled_sender, sampled_receiver) = mpsc::channel();

        let writer = thread::spawn(move || {
            let _hook = sync_point::set_hook(move |point| {
                if point == SyncPoint::NodeEditReleased(task_id) {
                    edited_sender.send(()).unwrap();
                    sampled_receiver
                        .recv_timeout(Duration::from_secs(5))
                        .expect("the reader did not sample within the timeout");
                }
            });

            task.update(
                TaskUpdate::new()
                    .label(Some("new".into()))
                    .completion(determinate(5, 5)),
            )
            .unwrap();
        });

        edited_receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the edit did not finish within the timeout");

        let report = reporter.report();

        sampled_sender.send(()).unwrap();
        writer.join().unwrap();

        let record = report.root();

        assert_eq!(record.label.as_deref(), Some("new"));
        assert_eq!(record.kind, work_kind(5, 5));
    }

    #[test]
    fn earlier_report_is_immutable() {
        let (progress, reporter) = new_work(determinate(1, 4));

        let first = reporter.report();

        progress.set_completion(determinate(4, 4)).unwrap();
        drop(progress);

        assert_eq!(first.root().kind, work_kind(1, 4));
        assert_fraction(first.root().fraction, 0.25);

        let second = reporter.report();

        assert_fraction(second.root().fraction, 1.0);
    }

    #[test]
    fn shared_node_is_sampled_once() {
        let fixture = shared_graph();
        let shared_id = fixture.shared.id();
        let shared_samples = Rc::new(Cell::new(0));
        let shared_sampled = Rc::new(Cell::new(false));
        let shared_in_hook = fixture.shared.clone();
        let samples_in_hook = Rc::clone(&shared_samples);
        let sampled_in_hook = Rc::clone(&shared_sampled);

        let hook = sync_point::set_hook(move |point| {
            let SyncPoint::BeforeSample(id) = point else {
                return;
            };

            if id == shared_id {
                samples_in_hook.set(samples_in_hook.get() + 1);
                sampled_in_hook.set(true);

                return;
            }

            if sampled_in_hook.replace(false) {
                shared_in_hook.set_completion(determinate(9, 10)).unwrap();
            }
        });

        let report = fixture.reporter.report();

        drop(hook);

        let shared_record = report
            .get(shared_id)
            .expect("expected the shared task's record");
        let left_record = report
            .get(fixture.left.id())
            .expect("expected the left group's record");
        let right_record = report
            .get(fixture.right.id())
            .expect("expected the right group's record");

        assert_eq!(shared_samples.get(), 1);
        assert_eq!(left_record.completed, shared_record.completed);
        assert_eq!(right_record.completed, shared_record.completed + 1);
    }
}
