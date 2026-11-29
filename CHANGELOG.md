# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Please make sure to add your changes to the appropriate categories:

- `Added`: for new functionality
- `Changed`: for changes in existing functionality
- `Deprecated`: for soon-to-be removed functionality
- `Removed`: for removed functionality
- `Fixed`: for fixed bugs
- `Performance`: for performance-relevant changes
- `Security`: for security-relevant changes
- `Other`: for everything else

## [Unreleased]

### Added

- Added `StdMpscObserver::channel()`, returning the observer and a `std::sync::mpsc::Receiver<()>`. Notifications coalesce, so producers never block on a slow or absent receiver.
- Added `Clone` for `Progress`; each clone registers another writer in the shared session.
- Added `Completion` (`Indeterminate`, `Discovering` & `Determinate`), `TaskKind` (`Work` & `Group`), `Task::work()` and `Task::group()`.
- Added `Completion::counts()` and `Completion::fraction()`.
- Added `TaskUpdate` for batched task edits and `Progress::set_completion()`.
- Added `Progress::add_child(task, weight)` for weighted child links on group tasks.
- Added `UpdateError` (`NotWork`) and `GraphError` (`NotAGroup` & `InvalidWeight`).
- Added the `NodeReport::kind` field, exposing the reported task's `TaskKind`.
- Added `NodeReport`, the record of a single node, and `Link`, a weighted edge from a node to one of its children.
- Added `Report::nodes`, `Report::root()` and `Report::get()`, exposing a report's flat records keyed by `ProgressId`.
- Added `Progress::link(&Progress, weight)` for linking an existing task under an additional group in the same session, enabling shared tasks. Invalid parents, weights, sessions, self-links, root links, duplicate links and cycles are rejected with the new `GraphError` variants `ForeignNode`, `SelfLink`, `RootLink`, `DuplicateLink` & `Cycle`. Rejected calls change nothing and send no hint.
- Added `Progress::set_link_weight(child, weight)` for reweighting an existing link; `GraphError::UnknownNode` and `GraphError::MissingLink` report invalid targets, and an unchanged weight sends no hint.
- Added `Progress::unlink(child)` for removing a group's link to a child. A task left with no incoming link and no live handle is removed along with any descendants the removal no longer retains, while a task kept alive by a handle can be linked again by the same `ProgressId`. `GraphError::NotAGroup` and `GraphError::UnknownNode` report invalid calls, and an absent link is a no-op.
- Added `ActionId`, `ActionKind` (`Cancel`, `Pause`, `Resume` & `Custom { key, label }`) and `ActionDescriptor` for advertising actions on tasks.
- Added `Progress::register_action(kind, handler)` and `Progress::remove_action(id)` for registering action handlers; registering a kind that the task already advertises replaces the earlier registration.
- Added the `NodeReport::actions` field, exposing the actions a task advertises.
- Added `NodeReport::get_action(kind)` for finding an advertised action by kind.
- Added `ActionRequester`, returned by `Progress::new()`, with `request(task, action)` for dispatching a registered action.
- Added `ActionSelector` (`Id` & `Kind`) and made `ActionRequester::request` accept an `ActionId` or `ActionKind`; a kind is resolved against the task when the request is admitted.
- Added `RequestError` (`SessionClosed`, `TaskUnavailable` & `ActionUnavailable`) for rejected action requests.

### Changed

- Replaced `Observer::observe(&self, Event)` with payload-free `Observer::notify(&self)`. A notification only signals that a fresh report may differ from one obtained earlier.
- Turned `Reporter` from a trait into a concrete, cloneable struct that remains usable after the last `Progress` handle drops.
- Changed return type of `Progress::new()` from `(Arc<Progress>, Weak<impl Reporter>)` to `(Progress, Reporter, ActionRequester)`.
- Replaced `Progress::new_with_parent()` with `Progress::add_child()`, which requires a group task as parent and a finite, strictly positive weight. Rejected additions change nothing and send no hint.
- Changed `Progress` setters and `update()` to take `&self` instead of `&Arc<Self>`.
- Changed `Progress::update()` to take a `TaskUpdate` instead of a closure and to return `Result<(), UpdateError>`. Rejected updates leave the task unchanged.
- Changed the completion setters (`set_completion`, `set_completed`, `set_total`, `increment_completed` & `increment_completed_by`) to return `Result<(), UpdateError>` and to reject completion edits on group tasks.
- Changed `Progress` setters and `update()` to notify the observer only when a value actually changes.
- Changed `Progress`'s `Debug` output to only include `id`.
- Changed the observer lifecycle: the observer is released when the last `Progress` handle drops, and notifications are delivered after internal locks are released, so observers may re-enter the progress tree.
- Changed the per-node `fraction`, exposed as `NodeReport::fraction`, from `f64` to `Option<f64>`; it is `None` when the total is unknown.
- Changed group reports to aggregate their children's fractions as a weighted mean, using the weights passed to `Progress::add_child()`.
- Changed `Report` from a tree of nested `subreports` to a flat map of `NodeReport` records; children are now referenced through each record's `links`.
- Changed `Reporter::report()` to capture the node topology once, so children added while a report is built appear only in the next report.
- Changed report sampling to read each task under a single lock, so a batched edit is either fully included in a record or fully excluded.
- Changed reports to support shared tasks: each task is sampled once per report and appears once in `Report::nodes`, while every parent aggregates it through its own `Link` weight.
- Changed action requests to run their handler synchronously on the calling thread after every library lock is released, so handlers may re-enter the library; dispatch never changes task state and never sends a hint.
- Changed action lifetimes: handlers are released when their task leaves the graph or when the last `Progress` handle drops.
- Bumped MSRV from `1.72.0` to `1.77.0`.

### Deprecated

- n/a

### Removed

- Removed `Event` and `UpdateEvent`; observer notifications are now payload-free.
- Removed the `Reporter` implementation for `Progress`; obtain reports from the `Reporter` returned by `Progress::new()`.
- Removed `StdMpscObserver`'s public `sender` field and its `From` conversions to and from `Sender<Event>`; use `StdMpscObserver::channel()`.
- Removed the `Controller` trait and `ControlError` type, including `get()`, `pause()`, `resume()`, `cancel()`, `is_cancelable()`, `is_pausable()`, `is_canceled()` & `is_paused()`.
- Removed pausing and cancellation support:
  - `Task` fields `is_cancelable` & `is_pausable` and corresponding `cancelable()` & `pausable()` builder methods.
  - `Progress::set_cancelable()` & `Progress::set_pausable()`.
- Removed message reporting and priority filtering:
  - `Event::Message`, `MessageEvent` & `PriorityLevel`.
  - `Progress::message()`, `error()`, `warn()`, `debug()`, `info()` & `trace()`.
  - `Progress::set_min_priority_level()` & `min_priority_level()`.
  - The `SITREP_PRIO` environment variable.
- Removed generation-based incremental reporting:
  - `Generation`, `Event::GenerationOverflow` & `Reporter::partial_report()`.
  - `Report::last_change()`, `Report::to_pruned()` & `Report::into_pruned()`.
- Removed progress tree attachment and detachment:
  - `Event::Detachment`, `DetachmentEvent` & `DetachedObserver`.
  - `Progress::attach_child()`, `Progress::detach_child()` & `Progress::detach_from_parent()`.
- Removed progress tree introspection through `Progress::parent()`, `Progress::children()` & `Progress::child()`.
- Removed `Progress` getters `label()`, `completed()`, `total()` & `state()`; read these values from `Report` instead.
- Removed the `Task` fields `completed` and `total`, the `Task::completed()` and `Task::total()` builder methods, and `Task`'s `Default` implementation; use `Task::work()` with a `Completion` instead.
- Removed the `Report::is_indeterminate` field; check `NodeReport::fraction` for `None` instead.
- Removed the per-node fields `progress_id`, `label`, `state`, `completed`, `total`, `fraction` & `subreports` from `Report`; read them from a `NodeReport` obtained through `Report::root()` or `Report::get()`.

### Fixed

- Fixed identifier allocation for `ProgressId` and `ActionId` to panic once the identifier space is exhausted instead of wrapping and reissuing an identifier that may still be in use.

### Performance

- Removed the session-wide observer lock from the notification path, so writers of unrelated tasks no longer contend on every change.

### Security

- n/a

### Other

- Removed the `clap_builder` dev-dependency pin, which no longer constrained dependency resolution.

## [0.4.0] - 2026-02-03

### Added

- Added optional tracing support for structured error logging.

### Changed

- Bumped MSRV from `1.70.0` to `1.72.0`.
- Replaced panics with `Result` returns in control methods.
- Replaced panic with warning on invalid env variable in "src/priority.rs".
- Wrapped `attach_child()` return value in `DetachedObserver` newtype for clarity.
- Added `#[must_use]` attributes to getter methods in `Reporter` and `Controller`.

### Removed

- Removed `Default` impl from `ProgressId` to prevent surprising side effects.

### Fixed

- Fixed potential deadlocks on recursive calls in `Progress`'s `.pause()`, `.resume()`, and `.cancel()` methods.

## [0.3.1] - 2024-05-07

### Added

- Made `Progress` implement `Debug`.

### Changed

- Updated dependencies:
  - `parking_lot` from `0.12.1` to `0.12.2`
  - `criterion` from `0.5` to `0.5.1`
  - `bumpalo` from `3.15.0` to `3.16.0`
- Demoted 'clap_builder' from dependency to dev-dependency.

## [0.3.0] - 2024-02-25

### Added

- Added enum `State` and corresponding field `state` to `Task` and `Report`.
- Added `NopObserver` implementation for ignoring events.
- Added `as_raw()` getter method to `ProgressId`.
- Added `label()`, `completed()`, `total()` & `state()` getter methods to `Progress`.
- Added `child()` accessor method to `Progress`.
- Added trait `Controller`.
- Added `is_cancelable()` & `is_pausable()` to `Controller`.
- Added `set_cancelable()` & `set_pausable()` to `Progress`.
- Made methods `pause()`, `resume()` & `cancel()` of `Progress` check if task is cancelable/pausable.
- Added `is_canceled()` & `is_paused()` getters to `Controller`.
- Added `partial_report()` method to `Reporter` trait.

### Changed

- Renamed `Event::Removed` to `Event::Detachment`.
- Renamed `RemovalEvent` to `DetachmentEvent`.
- Made `Progress` emit `Event::Removed` only when being detached from a parent.
- Changed signature of method `report()` of `Reporter`, changing `&self` to `self: &Arc<Self>`.
- Made `Progress` impl `Controller`.
- Moved `get()` method from `Progress` into `Controller`.
- Relaxed memory ordering from `Ordering::SeqCst` to `Ordering::Relaxed`.
- Moved `last_change` from `Task` into `atomic_state` field of `Progress`.
- Simplified logic behind `last_change` generations, removing need for shared `last_tree_change`.
- Refactored `report()` method of `Progress`.

### Fixed

- Fixed bug in `last_change` bumping logic.

## [0.2.0] - 2024-02-19

### Added

- Made `StdMpscObserver` impl `Send` + `Sync`.
- Added `get()` method to `Progress` for accessing a specific (sub)progress (within the progress subtree) by its identifier.
- Made `ProgressId` impl `Default`.
- Made `Report` impl `Default`.
- Added `to_pruned()`/`into_pruned()` methods to `Report` for obtaining a pruned report containing only those sub-reports that were updated since a certain generation and thus need updating of their corresponding user-facing UI.
- Added `as_raw()` method to `Generation` for accessing the raw internal generational counter value.
- Added `last_change()` getter method to `Report` for accessing its last change's generation.
- Added `parent()` getter to `Progress`.
- Added `children()` getter to `Progress`.
- Added method `detach_from_parent()` to `Progress` as a counter-part for `detach_child()`.
- Add `child()` accessor method to `Progress`.

### Changed

- Renamed field `generation` of `Task` to `last_change`.
- Renamed field `generation` of `Report` to `last_change`.
- Rename field `max_generation` of `Progress` to `last_tree_change`.
- Changed type of field `label` of `Task` from `Option<String>` to `Option<Cow<'static, str>>`.
- Changed type of field `label` of `Report` from `Option<String>` to `Option<Cow<'static, str>>`.
- Changed type of field `message` of `MessageEvent` from `String` to `Cow<'static, str>`.

### Performance

- Improved performance of `Reporter.report()` for `&'static str` task labels (instead of `String`).
- Improved performance of `Progress.message()` for `&'static str` messages (instead of `String`).

## [0.1.0] - 2024-02-15

Initial release.
