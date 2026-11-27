use crate::{test_support::HintCounter, Completion, Link, Progress, Reporter, Task, TaskKind};

fn new_work(completion: Completion) -> (Progress, Reporter) {
    let (_observer, observer) = HintCounter::new();

    Progress::new(Task::work(completion), observer)
}

fn new_group() -> (Progress, Reporter) {
    let (_observer, observer) = HintCounter::new();

    Progress::new(Task::group(), observer)
}

fn assert_fraction(actual: Option<f64>, expected: f64) {
    let actual = actual.expect("expected a fraction");

    assert!(
        (actual - expected).abs() <= 1e-12,
        "expected {expected}, got {actual}"
    );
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

    fn sorted_links(links: &[Link]) -> Vec<Link> {
        let mut links = links.to_vec();

        links.sort_by_key(|link| link.child);

        links
    }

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

        let (_progress, reporter) = Progress::new(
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
