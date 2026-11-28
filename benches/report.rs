use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use sitrep::test_utils::{make_hierarchy, make_shared_hierarchy, make_stand_alone};

const ITERATIONS: usize = 10_000;

pub fn unchanged(c: &mut Criterion) {
    let mut group = c.benchmark_group("report(): unchanged");

    group.bench_function("stand-alone", |b| {
        let (progress, reporter, _) = make_stand_alone();

        b.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(progress);
    });

    group.bench_function("hierarchy", |b| {
        let (leaves, reporter, _) = make_hierarchy();

        b.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.bench_function("shared hierarchy", |b| {
        let (leaves, reporter, _) = make_shared_hierarchy();

        b.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.finish();
}

pub fn changed(c: &mut Criterion) {
    let mut group = c.benchmark_group("report(): changed");

    group.bench_function("stand-alone", |b| {
        let (progress, reporter, _) = make_stand_alone();

        b.iter(|| {
            for _ in 0..ITERATIONS {
                progress.increment_completed().unwrap();

                black_box(reporter.report());
            }
        });

        drop(progress);
    });

    group.bench_function("hierarchy", |b| {
        let (leaves, reporter, _) = make_hierarchy();

        b.iter(|| {
            for index in 0..ITERATIONS {
                let leaf = (index * 13) % leaves.len();

                leaves[leaf].increment_completed().unwrap();

                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.bench_function("shared hierarchy", |b| {
        let (leaves, reporter, _) = make_shared_hierarchy();

        b.iter(|| {
            for index in 0..ITERATIONS {
                let leaf = (index * 13) % leaves.len();

                leaves[leaf].increment_completed().unwrap();

                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.finish();
}

criterion_group!(benches, unchanged, changed);
criterion_main!(benches);
