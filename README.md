# `sitrep`

[![Crates.io](https://img.shields.io/crates/v/sitrep)](https://crates.io/crates/sitrep)
[![Crates.io](https://img.shields.io/crates/d/sitrep)](https://crates.io/crates/sitrep)
[![Crates.io](https://img.shields.io/crates/l/sitrep)](https://crates.io/crates/sitrep)
[![docs.rs](https://docs.rs/sitrep/badge.svg)](https://docs.rs/sitrep/)

Frontend-agnostic progress reporting.

Tasks nest into groups, and a task can appear under more than one group through
`Progress::link`. A download shared by two build targets is reported once and
counted from both.

----

## Usage

```rust
use std::{sync::Arc, thread, time::Duration};

use sitrep::{Completion, Progress, StdMpscObserver, Task};

fn main() {
    let (observer, receiver) = StdMpscObserver::channel();

    let (root, reporter, _requester) = Progress::new(Task::group(), Arc::new(observer));

    let child = root
        .add_child(
            Task::work(Completion::Determinate {
                completed: 0,
                total: 100,
            }),
            1.0,
        )
        .unwrap();

    // Only the worker's handle remains. When the worker drops it, the session
    // closes and the hint channel disconnects, which ends the reader loop.
    drop(root);

    let worker = thread::spawn(move || {
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(10));

            child.increment_completed().unwrap();
        }
    });

    // Read, render, then wait for the next hint.
    let mut report = reporter.report();
    loop {
        println!(
            "{fraction}%",
            fraction = 100.0 * report.root().fraction.unwrap_or(0.0)
        );

        if receiver.recv().is_err() {
            break;
        }

        report = reporter.report();
    }

    worker.join().unwrap();
}
```

The [examples](examples/) directory contains complete programs:

- [`report_flat.rs`](examples/report_flat.rs): one work task updated from a
  worker thread.
- [`report_nested.rs`](examples/report_nested.rs): a group of sequential work
  tasks.
- [`shared_download.rs`](examples/shared_download.rs): one work node linked
  under two weighted groups.
- [`cancel_action.rs`](examples/cancel_action.rs): a cancel action signalled
  through an atomic flag.

## Documentation

Please refer to the documentation on [docs.rs](https://docs.rs/sitrep).

## Minimum supported Rust version

The minimum supported Rust version is Rust 1.77.

The committed `Cargo.lock` is checked with `cargo +1.77.0 check --lib --locked`.
That resolution uses `parking_lot` 0.12.5 and `tracing` 0.1.44.

## Contributing

Please read [CONTRIBUTING.md](CONTRIBUTING.md) for details on our [code of conduct](https://www.rust-lang.org/conduct.html),  
and the process for submitting pull requests to us.

## Versioning

We use [SemVer](http://semver.org/) for versioning. For the versions available, see the [tags on this repository](https://github.com/regexident/sitrep/tags).

## License

This project is licensed under the [**MPL-2.0**](https://www.tldrlegal.com/l/mpl-2.0) - see the [LICENSE.md](LICENSE.md) file for details.
