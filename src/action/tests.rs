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
        r: crate::Progress,
        x: crate::Progress,
        y: crate::Progress,
        x_cancel: ActionId,
        y_pause: ActionId,
        y_resume: ActionId,
        y_retry: ActionId,
        tags: mpsc::Receiver<&'static str>,
    }

    fn fixture() -> Fixture {
        let (observer, erased_observer) = HintCounter::new();
        let (r, reporter, requester) = crate::Progress::new(Task::group(), erased_observer);

        let x = r.add_child(work(), 1.0).unwrap();
        let y = r.add_child(work(), 1.0).unwrap();

        let (sender, tags) = mpsc::channel();

        let x_cancel = x.register_action(ActionKind::Cancel, tagged(&sender, "x-cancel"));
        let y_pause = y.register_action(ActionKind::Pause, tagged(&sender, "y-pause"));
        let y_resume = y.register_action(ActionKind::Resume, tagged(&sender, "y-resume"));
        let y_retry = y.register_action(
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
            r,
            x,
            y,
            x_cancel,
            y_pause,
            y_resume,
            y_retry,
            tags,
        }
    }

    #[test]
    fn actions_route_to_their_handler_without_side_effects() {
        let fixture = fixture();
        let hints = fixture.observer.count();

        assert_eq!(
            fixture.requester.request(fixture.x.id(), fixture.x_cancel),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(fixture.y.id(), fixture.y_pause),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(fixture.y.id(), fixture.y_resume),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(fixture.y.id(), fixture.y_retry),
            Ok(())
        );

        let tags: Vec<_> = fixture.tags.try_iter().collect();

        assert_eq!(tags, vec!["x-cancel", "y-pause", "y-resume", "y-retry"]);
        assert_eq!(fixture.tags.try_recv(), Err(TryRecvError::Empty));

        let report = fixture.reporter.report();

        for id in [fixture.r.id(), fixture.x.id(), fixture.y.id()] {
            assert_eq!(report.get(id).unwrap().state, State::Running);
        }

        assert_eq!(fixture.observer.count(), hints);

        fixture.x.set_state(State::Canceled);

        assert_eq!(
            fixture.reporter.report().get(fixture.x.id()).unwrap().state,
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
                .request(fixture.x.id(), ActionKind::Cancel),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(fixture.y.id(), ActionKind::Pause),
            Ok(())
        );
        assert_eq!(
            fixture.requester.request(
                fixture.y.id(),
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

        for id in [fixture.r.id(), fixture.x.id(), fixture.y.id()] {
            assert_eq!(report.get(id).unwrap().state, State::Running);
        }

        assert_eq!(fixture.observer.count(), hints);
    }

    #[test]
    fn kind_request_uses_the_current_registration() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (r, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let x = r.add_child(work(), 1.0).unwrap();

        x.register_action(ActionKind::Cancel, tagged(&sender, "old"));
        let new_id = x.register_action(ActionKind::Cancel, tagged(&sender, "new"));

        assert_eq!(requester.request(x.id(), ActionKind::Cancel), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        assert_eq!(requester.request(x.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn missing_kind_is_rejected() {
        let fixture = fixture();

        let error = fixture
            .requester
            .request(fixture.x.id(), ActionKind::Pause)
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
            .request(fixture.y.id(), fixture.x_cancel)
            .unwrap_err();

        assert_eq!(error, RequestError::ActionUnavailable);
        assert_eq!(
            error.to_string(),
            "the action is not registered on the task"
        );

        let error = fixture
            .requester
            .request(fixture.x.id(), foreign_action)
            .unwrap_err();

        assert_eq!(error, RequestError::ActionUnavailable);

        let error = fixture
            .requester
            .request(foreign_root.id(), fixture.x_cancel)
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
        let (r, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let x = r.add_child(work(), 1.0).unwrap();

        let old_id = x.register_action(ActionKind::Cancel, tagged(&sender, "old"));
        let new_id = x.register_action(ActionKind::Cancel, tagged(&sender, "new"));

        assert_eq!(
            requester.request(x.id(), old_id),
            Err(RequestError::ActionUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        assert_eq!(requester.request(x.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn unreachable_task_rejects_until_relinked() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (r, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let x = r.add_child(work(), 1.0).unwrap();
        let id = x.register_action(ActionKind::Cancel, tagged(&sender, "x"));

        r.unlink(x.id()).unwrap();

        assert_eq!(
            requester.request(x.id(), id),
            Err(RequestError::TaskUnavailable)
        );
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));

        r.link(&x, 1.0).unwrap();

        assert_eq!(requester.request(x.id(), id), Ok(()));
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

mod admission {
    use super::*;

    #[test]
    fn replacement_after_admission_lets_old_handler_finish() {
        let (sender, tags) = mpsc::channel();
        let (_observer, erased_observer) = HintCounter::new();
        let (root, _reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let x = root.add_child(work(), 1.0).unwrap();
        let old_id = x.register_action(ActionKind::Cancel, tagged(&sender, "old"));

        let new_id = Rc::new(RefCell::new(None));
        let new_id_in_hook = Rc::clone(&new_id);
        let x_in_hook = x.clone();
        let sender_in_hook = sender.clone();

        let hook = sync_point::set_hook(move |point| {
            if point != SyncPoint::HandlerClaimed(old_id) {
                return;
            }

            let id = x_in_hook.register_action(ActionKind::Cancel, tagged(&sender_in_hook, "new"));

            *new_id_in_hook.borrow_mut() = Some(id);
        });

        assert_eq!(requester.request(x.id(), old_id), Ok(()));

        drop(hook);

        let new_id = *new_id.borrow();
        let new_id = new_id.expect("the hook registers a replacement");

        assert_eq!(tags.try_recv(), Ok("old"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            requester.request(x.id(), old_id),
            Err(RequestError::ActionUnavailable)
        );

        assert_eq!(requester.request(x.id(), new_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("new"));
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
    fn handler_reentry_and_panic() {
        let (sender, tags) = mpsc::channel();
        let (nested_sender, nested_receiver) = mpsc::channel();

        let (_observer, erased_observer) = HintCounter::new();
        let (root, reporter, requester) = crate::Progress::new(Task::group(), erased_observer);
        let x = root.add_child(work(), 1.0).unwrap();
        let x_id = x.id();

        let pause_id = x.register_action(ActionKind::Pause, tagged(&sender, "pause"));

        let chain_reporter = reporter.clone();
        let chain_requester = requester.clone();
        let chain_nested_sender = nested_sender.clone();
        let chain_id = x.register_action(
            ActionKind::Custom {
                key: "chain".into(),
                label: "Chain".into(),
            },
            move || {
                let _ = chain_reporter.report();

                let nested = chain_requester.request(x_id, pause_id);

                chain_nested_sender.send(nested).unwrap();
            },
        );

        let cancel_id = x.register_action(ActionKind::Cancel, || panic!("boom"));

        assert_eq!(requester.request(x_id, chain_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("pause"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(nested_receiver.try_recv(), Ok(Ok(())));

        let panic = catch_unwind(AssertUnwindSafe(|| requester.request(x_id, cancel_id)))
            .expect_err("the handler panic propagates");
        let message = panic
            .downcast_ref::<&str>()
            .expect("the panic payload is a string");

        assert_eq!(*message, "boom");

        assert_eq!(requester.request(x_id, pause_id), Ok(()));
        assert_eq!(tags.try_recv(), Ok("pause"));
        assert_eq!(tags.try_recv(), Err(TryRecvError::Empty));
    }
}
