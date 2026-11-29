use std::{
    cell::RefCell,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::{
        mpsc::{self, TryRecvError},
        Arc,
    },
    thread,
    time::Duration,
};

use parking_lot::Mutex;

use crate::{
    observer::StdMpscObserver,
    sync_point::{self, SyncPoint},
    test_support::HintCounter,
    RequestError, State, Task,
};

use super::*;

type Tags = mpsc::Sender<&'static str>;

fn tagged(tags: &Tags, tag: &'static str) -> impl Fn() + Send + Sync + 'static {
    let tags = tags.clone();

    move || {
        tags.send(tag).unwrap();
    }
}

fn work() -> Task {
    Task::work(crate::Completion::Indeterminate)
}

mod routing {
    use super::*;

    struct Fixture {
        observer: Arc<HintCounter>,
        reporter: crate::Reporter,
        requester: ActionRequester,
        root: crate::Progress,
        first: crate::Progress,
        second: crate::Progress,
        first_cancel: ActionId,
        second_pause: ActionId,
        second_resume: ActionId,
        second_retry: ActionId,
        tags: mpsc::Receiver<&'static str>,
    }

    fn fixture() -> Fixture {
        let (observer, erased_observer) = HintCounter::new();
        let (root, reporter, requester) = crate::Progress::new(Task::group(), erased_observer);

        let first = root.add_child(work(), 1.0).unwrap();
        let second = root.add_child(work(), 1.0).unwrap();

        let (sender, tags) = mpsc::channel();

        let first_cancel = first.register_action(ActionKind::Cancel, tagged(&sender, "x-cancel"));
        let second_pause = second.register_action(ActionKind::Pause, tagged(&sender, "y-pause"));
        let second_resume = second.register_action(ActionKind::Resume, tagged(&sender, "y-resume"));
        let second_retry = second.register_action(
            ActionKind::Custom {
                key: "retry".into(),
                label: "Retry".into(),
            },
            tagged(&sender, "y-retry"),
        );

        Fixture {
            observer,
            reporter,
            requester,
            root,
            first,
            second,
            first_cancel,
            second_pause,
            second_resume,
            second_retry,
            tags,
        }
    }

    #[test]
    fn actions_route_to_their_handler_without_side_effects() {
        let fixture = fixture();
        let hints = fixture.observer.count();

        assert_eq!(
            fixture
                .requester
                .request(fixture.first.id(), fixture.first_cancel),
            Ok(())
        );
        assert_eq!(
            fixture
                .requester
                .request(fixture.second.id(), fixture.second_pause),
            Ok(())
        );
        assert_eq!(
            fixture
                .requester
                .request(fixture.second.id(), fixture.second_resume),
            Ok(())
        );
        assert_eq!(
            fixture
                .requester
                .request(fixture.second.id(), fixture.second_retry),
            Ok(())
        );

        let tags: Vec<_> = fixture.tags.try_iter().collect();

        assert_eq!(tags, vec!["x-cancel", "y-pause", "y-resume", "y-retry"]);
        assert_eq!(fixture.tags.try_recv(), Err(TryRecvError::Empty));

        let report = fixture.reporter.report();

        for id in [fixture.root.id(), fixture.first.id(), fixture.second.id()] {
            assert_eq!(report.get(id).unwrap().state, State::Running);
        }

        assert_eq!(fixture.observer.count(), hints);

        fixture.first.set_state(State::Canceled);

        assert_eq!(
            fixture
                .reporter
                .report()
                .get(fixture.first.id())
                .unwrap()
                .state,
            State::Canceled
        );
    }

    #[test]
    fn kind_requests_route_to_the_current_registration() {
        let fixture = fixture();
        let hints = fixture.observer.count();

        assert_eq!(
            fixture
                .requester
                .request(fixture.first.id(), ActionKind::Cancel),
            Ok(())
        );
        assert_eq!(
            fixture
                .requester
                .request(fixture.second.id(), ActionKind::Pause),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(
                fixture.second.id(),
                ActionKind::Custom {
                    key: "retry".into(),
                    label: "A different label".into(),
                },
            ),
            Ok(())
        );

        let tags: Vec<_> = fixture.tags.try_iter().collect();

        assert_eq!(tags, vec!["x-cancel", "y-pause", "y-retry"]);
        assert_eq!(fixture.tags.try_recv(), Err(TryRecvError::Empty));

        let report = fixture.reporter.report();

        for id in [fixture.root.id(), fixture.first.id(), fixture.second.id()] {
            assert_eq!(report.get(id).unwrap().state, State::Running);
        }

        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn kind_request_uses_the_current_registration() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();

        task.register_action(ActionKind::Cancel, tagged(&sender, "old"));
        let new_id = task.register_action(ActionKind::Cancel, tagged(&sender, "new"));

        assert_eq!(requester.request(task.id(), ActionKind::Cancel), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        assert_eq!(requester.request(task.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn missing_kind_is_rejected() {
        let fixture = fixture();

        let error = fixture
            .requester
            .request(fixture.first.id(), ActionKind::Pause)
            .unwrap_err();

        assert_eq!(error, RequestError::ActionUnavailable);
        assert_eq!(fixture.tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn mismatched_ids_are_rejected() {
        let fixture = fixture();

        let (foreign_sender, foreign_tags) = mpsc::channel();
        let (_foreign_observer, foreign_erased_observer) = HintCounter::new();
        let (foreign_root, _foreign_reporter, _foreign_requester) =
            crate::Progress::new(Task::group(), foreign_erased_observer);
        let foreign_action =
            foreign_root.register_action(ActionKind::Cancel, tagged(&foreign_sender, "foreign"));

        let error = fixture
            .requester
            .request(fixture.second.id(), fixture.first_cancel)
            .unwrap_err();

        assert_eq!(error, RequestError::ActionUnavailable);
        assert_eq!(
            error.to_string(),
            "the action is not registered on the task"
        );

        let error = fixture
            .requester
            .request(fixture.first.id(), foreign_action)
            .unwrap_err();

        assert_eq!(error, RequestError::ActionUnavailable);

        let error = fixture
            .requester
            .request(foreign_root.id(), fixture.first_cancel)
            .unwrap_err();

        assert_eq!(error, RequestError::TaskUnavailable);
        assert_eq!(error.to_string(), "the task is not reachable from the root");

        assert_eq!(fixture.tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(foreign_tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn replacement_retires_old_id() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();

        let old_id = task.register_action(ActionKind::Cancel, tagged(&sender, "old"));
        let new_id = task.register_action(ActionKind::Cancel, tagged(&sender, "new"));

        assert_eq!(
            requester.request(task.id(), old_id),
            Err(RequestError::ActionUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        assert_eq!(requester.request(task.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn unreachable_task_rejects_until_relinked() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "x"));

        root.unlink(task.id()).unwrap();

        assert_eq!(
            requester.request(task.id(), id),
            Err(RequestError::TaskUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        root.link(&task, 1.0).unwrap();

        assert_eq!(requester.request(task.id(), id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("x"));
    }

    #[test]
    fn closed_session_rejects_requests() {
        let (sender, tags) = mpsc::channel();
        let (root, _reporter, requester) =
            crate::Progress::new(Task::group(), Arc::new(crate::NopObserver));
        let root_id = root.id();
        let cancel_id = root.register_action(ActionKind::Cancel, tagged(&sender, "x"));

        drop(root);

        let error = requester.request(root_id, cancel_id).unwrap_err();

        assert_eq!(error, RequestError::SessionClosed);
        assert_eq!(error.to_string(), "the progress session is closed");
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }
}

mod reachability {
    use super::*;

    #[test]
    fn task_under_unlinked_group_rejects_until_relinked() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let group = root.add_child(Task::group(), 1.0).unwrap();
        let task = group.add_child(work(), 1.0).unwrap();
        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));

        root.unlink(group.id()).unwrap();

        assert_eq!(
            requester.request(task.id(), id),
            Err(RequestError::TaskUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        root.link(&group, 1.0).unwrap();

        assert_eq!(requester.request(task.id(), id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("task"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn diamond_task_stays_reachable_through_its_live_parent() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let cut = root.add_child(Task::group(), 1.0).unwrap();
        let live = root.add_child(Task::group(), 1.0).unwrap();
        let task = cut.add_child(work(), 1.0).unwrap();

        live.link(&task, 1.0).unwrap();

        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));

        root.unlink(cut.id()).unwrap();

        assert_eq!(requester.request(task.id(), id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("task"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        root.unlink(live.id()).unwrap();

        assert_eq!(
            requester.request(task.id(), id),
            Err(RequestError::TaskUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }
}

mod admission {
    use super::*;

    #[test]
    fn replacement_after_admission_lets_old_handler_finish() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let old_id = task.register_action(ActionKind::Cancel, tagged(&sender, "old"));

        let new_id = Rc::new(RefCell::new(None));
        let new_id_in_hook = Rc::clone(&new_id);
        let task_in_hook = task.clone();
        let sender_in_hook = sender.clone();

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::HandlerClaimed(old_id) {
                return;
            }

            let id =
                task_in_hook.register_action(ActionKind::Cancel, tagged(&sender_in_hook, "new"));

            *new_id_in_hook.borrow_mut() = Some(id);
        });

        assert_eq!(requester.request(task.id(), old_id), Ok(()));

        drop(hook);

        let new_id = *new_id.borrow();
        let new_id = new_id.expect("the hook registers a replacement");

        assert_eq!(tags.try_recv(), Ok("old"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            requester.request(task.id(), old_id),
            Err(RequestError::ActionUnavailable)
        );

        assert_eq!(requester.request(task.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn kind_request_claims_replacement_registered_after_admission() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();

        task.register_action(ActionKind::Cancel, tagged(&sender, "old"));

        let task_in_hook = task.clone();
        let sender_in_hook = sender.clone();
        let mut replaced = false;

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::TopologyReadReleased || replaced {
                return;
            }

            replaced = true;

            task_in_hook.register_action(ActionKind::Cancel, tagged(&sender_in_hook, "new"));
        });

        assert_eq!(requester.request(task.id(), ActionKind::Cancel), Ok(()));

        drop(hook);

        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn task_pruned_after_admission_rejects_action() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));
        let task_id = task.id();

        let root_in_hook = root.clone();
        let mut task_in_hook = Some(task);

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::TopologyReadReleased {
                return;
            }

            if let Some(task) = task_in_hook.take() {
                root_in_hook.unlink(task_id).unwrap();

                drop(task);
            }
        });

        assert_eq!(
            requester.request(task_id, id),
            Err(RequestError::ActionUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        drop(hook);

        assert_eq!(
            requester.request(task_id, id),
            Err(RequestError::TaskUnavailable)
        );
    }

    /// A request running on its own thread that pauses after admission.
    struct PausedRequest {
        worker: thread::JoinHandle<Result<(), RequestError>>,
        resume: mpsc::Sender<()>,
        claimed: mpsc::Receiver<()>,
    }

    /// Spawns `requester.request(task, action)` and returns once the request
    /// released its topology read and waits for `resume`.
    fn spawn_paused_request(
        requester: &ActionRequester,
        task: ProgressId,
        action: ActionId,
    ) -> PausedRequest {
        let (admitted_sender, admitted_receiver) = mpsc::channel();
        let (resume_sender, resume_receiver) = mpsc::channel::<()>();
        let (claimed_sender, claimed_receiver) = mpsc::channel();
        let requester = requester.clone();

        let worker = thread::spawn(move || {
            let mut paused = false;

            let _hook = sync_point::set_hook(move |point| {
                if point != SyncPoint::TopologyReadReleased || paused {
                    return;
                }

                paused = true;

                admitted_sender.send(()).unwrap();

                resume_receiver
                    .recv_timeout(Duration::from_secs(5))
                    .expect("the request was not resumed within the timeout");
            });

            let result = requester.request(task, action);

            claimed_sender.send(()).unwrap();

            result
        });

        admitted_receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the request was not admitted within the timeout");

        PausedRequest {
            worker,
            resume: resume_sender,
            claimed: claimed_receiver,
        }
    }

    /// Installs a hook that sends `resume` once pruned nodes left the topology
    /// and waits for `claimed` before their registrations are retired.
    fn claim_before_retire(
        resume: mpsc::Sender<()>,
        claimed: mpsc::Receiver<()>,
    ) -> sync_point::HookGuard {
        sync_point::set_hook(move |point| {
            if point != SyncPoint::NodesPruned {
                return;
            }

            resume.send(()).unwrap();

            claimed
                .recv_timeout(Duration::from_secs(5))
                .expect("the request did not finish its claim within the timeout");
        })
    }

    #[test]
    fn task_pruned_by_unlink_before_retire_rejects_action() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));
        let task_id = task.id();

        drop(task);

        let PausedRequest {
            worker,
            resume,
            claimed,
        } = spawn_paused_request(&requester, task_id, id);
        let hook = claim_before_retire(resume, claimed);

        root.unlink(task_id).unwrap();

        drop(hook);

        assert_eq!(worker.join().unwrap(), Err(RequestError::ActionUnavailable));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            requester.request(task_id, id),
            Err(RequestError::TaskUnavailable)
        );
    }

    #[test]
    fn task_pruned_by_last_handle_drop_before_retire_rejects_action() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let id = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));
        let task_id = task.id();

        let PausedRequest {
            worker,
            resume,
            claimed,
        } = spawn_paused_request(&requester, task_id, id);

        root.unlink(task_id).unwrap();

        let hook = claim_before_retire(resume, claimed);

        drop(task);
        drop(hook);

        assert_eq!(worker.join().unwrap(), Err(RequestError::ActionUnavailable));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            requester.request(task_id, id),
            Err(RequestError::TaskUnavailable)
        );
    }

    #[test]
    fn closed_session_outranks_missing_task_and_blocks_claim() {
        let (sender, tags) = mpsc::channel();
        let (root, _reporter, requester) =
            crate::Progress::new(Task::group(), Arc::new(crate::NopObserver));
        let root_id = root.id();
        let root_cancel = root.register_action(ActionKind::Cancel, tagged(&sender, "root"));
        let task = root.add_child(work(), 1.0).unwrap();
        let task_cancel = task.register_action(ActionKind::Cancel, tagged(&sender, "task"));
        let task_id = task.id();

        let nested = Rc::new(RefCell::new(None));
        let nested_in_hook = Rc::clone(&nested);
        let requester_in_hook = requester.clone();
        let mut handles = Some((root, task));

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::TopologyReadReleased {
                return;
            }

            let Some((root, task)) = handles.take() else {
                return;
            };

            root.unlink(task_id).unwrap();

            drop(task);
            drop(root);

            *nested_in_hook.borrow_mut() = Some(requester_in_hook.request(task_id, task_cancel));
        });

        assert_eq!(
            requester.request(root_id, root_cancel),
            Err(RequestError::SessionClosed)
        );

        drop(hook);

        assert_eq!(*nested.borrow(), Some(Err(RequestError::SessionClosed)));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn closing_during_in_flight_handler() {
        let (started_sender, started_receiver) = mpsc::channel();
        let (release_sender, release_receiver) = mpsc::channel();
        let release = Arc::new(Mutex::new(Some(release_receiver)));

        let (observer, hint_receiver) = StdMpscObserver::channel();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), Arc::new(observer));
        let root_id = root.id();

        let handler_release = Arc::clone(&release);
        let cancel_id = root.register_action(ActionKind::Cancel, move || {
            started_sender.send(()).unwrap();

            handler_release
                .lock()
                .take()
                .expect("the handler runs once")
                .recv()
                .unwrap();
        });

        let worker_requester = requester.clone();
        let worker = thread::spawn(move || worker_requester.request(root_id, cancel_id));

        started_receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the handler did not start within the timeout");

        drop(root);

        while hint_receiver.try_recv().is_ok() {}

        assert_eq!(
            hint_receiver.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );

        assert_eq!(
            requester.request(root_id, cancel_id),
            Err(RequestError::SessionClosed)
        );

        release_sender.send(()).unwrap();

        assert_eq!(worker.join().unwrap(), Ok(()));
    }

    #[test]
    fn last_handle_drop_during_admission_releases_observer() {
        let (observer, hints) = StdMpscObserver::channel();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), Arc::new(observer));
        let root_id = root.id();
        let cancel_id = root.register_action(ActionKind::Cancel, || {});

        let hint_state: Rc<RefCell<Option<Result<(), TryRecvError>>>> = Rc::new(RefCell::new(None));
        let hook_hint_state = Rc::clone(&hint_state);
        let mut root_in_hook = Some(root);

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::TopologyReadReleased {
                return;
            }

            if let Some(root) = root_in_hook.take() {
                drop(root);

                while hints.try_recv().is_ok() {}

                *hook_hint_state.borrow_mut() = Some(hints.try_recv());
            }
        });

        assert_eq!(
            requester.request(root_id, cancel_id),
            Err(RequestError::SessionClosed)
        );

        drop(hook);

        assert_eq!(*hint_state.borrow(), Some(Err(TryRecvError::Disconnected)));
    }

    #[test]
    fn handler_reentry_and_panic() {
        let (sender, tags) = mpsc::channel();
        let (nested_sender, nested_receiver) = mpsc::channel();

        let (_observer, erased_observer) = HintCounter::new();
        let (root, reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let task = root.add_child(work(), 1.0).unwrap();
        let task_id = task.id();

        let pause_id = task.register_action(ActionKind::Pause, tagged(&sender, "pause"));

        let chain_reporter = reporter.clone();
        let chain_requester = requester.clone();
        let chain_nested_sender = nested_sender.clone();
        let chain_id = task.register_action(
            ActionKind::Custom {
                key: "chain".into(),
                label: "Chain".into(),
            },
            move || {
                let _ = chain_reporter.report();

                let nested = chain_requester.request(task_id, pause_id);

                chain_nested_sender.send(nested).unwrap();
            },
        );

        let cancel_id = task.register_action(ActionKind::Cancel, || panic!("boom"));

        assert_eq!(requester.request(task_id, chain_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("pause"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(nested_receiver.try_recv(), Ok(Ok(())));

        let panic = catch_unwind(AssertUnwindSafe(|| requester.request(task_id, cancel_id)))
            .expect_err("the handler panic propagates");
        let message = panic
            .downcast_ref::<&str>()
            .expect("the panic payload is a string");

        assert_eq!(*message, "boom");

        assert_eq!(requester.request(task_id, pause_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("pause"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }
}
