use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use sitrep::{
    test_utils::{make_hierarchy, make_stand_alone},
    Completion,
};

const ITERATIONS: usize = 10_000;

pub fn stand_alone(c: &mut Criterion) {
    c.bench_function("report(): stand-alone", |b| {
        let (progress, reporter, _) = make_stand_alone(None);

        // Make sure we actually have stuff to compute for the report:
        progress.set_label(Some("label".into()));
        progress
            .set_completion(Completion::Determinate {
                completed: 1,
                total: 10,
            })
            .unwrap();

        b.iter(|| {
            for _ in 0..ITERATIONS {
                progress.increment_completed().unwrap();

                let report = reporter.report();

                black_box(report);
            }
        });

        drop(progress);
    });
}

pub fn hierarchical(c: &mut Criterion) {
    c.bench_function("report(): hierarchical", |b| {
        let (progresses, reporter, _) = make_hierarchy();

        // Make sure we actually have stuff to compute for the report:
        for progress in progresses.iter() {
            progress.set_label(Some("label".into()));
            progress
                .set_completion(Completion::Determinate {
                    completed: 1,
                    total: 10,
                })
                .unwrap();
        }

        b.iter(|| {
            for i in 0..ITERATIONS {
                // Poor man's deterministic pseudo-random sample using a prime-number:
                let idx = (i * 13) % progresses.len();

                progresses[idx].increment_completed().unwrap();

                let report = reporter.report();

                black_box(report);
            }
        });

        drop(progresses);
    });
}

criterion_group!(benches, stand_alone, hierarchical);
criterion_main!(benches);
