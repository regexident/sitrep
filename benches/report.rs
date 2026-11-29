use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};

use sitrep::test_utils::{make_hierarchy, make_shared_hierarchy, make_stand_alone};

const ITERATIONS: usize = 10_000;

// Coprime with the fixture leaf count, so successive iterations touch every leaf before any repeats.
const LEAF_STRIDE: usize = 13;

pub fn unchanged(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("report(): unchanged");

    group.bench_function("stand-alone", |bencher| {
        let (progress, reporter, _) = make_stand_alone();

        bencher.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(progress);
    });

    group.bench_function("hierarchy", |bencher| {
        let (leaves, reporter, _) = make_hierarchy();

        bencher.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.bench_function("shared hierarchy", |bencher| {
        let (leaves, reporter, _) = make_shared_hierarchy();

        bencher.iter(|| {
            for _ in 0..ITERATIONS {
                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.finish();
}

pub fn changed(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("report(): changed");

    group.bench_function("stand-alone", |bencher| {
        let (progress, reporter, _) = make_stand_alone();

        bencher.iter(|| {
            for _ in 0..ITERATIONS {
                progress.increment_completed().unwrap();

                black_box(reporter.report());
            }
        });

        drop(progress);
    });

    group.bench_function("hierarchy", |bencher| {
        let (leaves, reporter, _) = make_hierarchy();

        bencher.iter(|| {
            for index in 0..ITERATIONS {
                let leaf = (index * LEAF_STRIDE) % leaves.len();

                leaves[leaf].increment_completed().unwrap();

                black_box(reporter.report());
            }
        });

        drop(leaves);
    });

    group.bench_function("shared hierarchy", |bencher| {
        let (leaves, reporter, _) = make_shared_hierarchy();

        bencher.iter(|| {
            for index in 0..ITERATIONS {
                let leaf = (index * LEAF_STRIDE) % leaves.len();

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
