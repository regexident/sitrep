use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

use sitrep::test_utils::{make_hierarchy, make_stand_alone};

const THREAD_STEPS: [usize; 5] = [1, 2, 4, 8, 16];
const ITERATIONS: usize = 10_000;

pub fn stand_alone(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("update(): stand-alone");

    for threads in THREAD_STEPS {
        group.throughput(Throughput::Elements(threads as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(format!("{threads} threads")),
            &threads,
            |bencher, &threads| {
                let (progress, _, _) = make_stand_alone();

                bencher.iter(|| {
                    let mut handles = Vec::with_capacity(threads);

                    for _ in 0..threads {
                        let progress = progress.clone();

                        handles.push(std::thread::spawn(move || {
                            for _ in 0..(ITERATIONS / threads) {
                                progress.increment_completed().unwrap();
                            }
                        }));
                    }

                    for handle in handles {
                        handle.join().unwrap();
                    }
                });

                drop(progress);
            },
        );
    }

    group.finish();
}

pub fn independent_leaves(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("update(): independent leaves");

    for threads in THREAD_STEPS {
        group.throughput(Throughput::Elements(threads as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(format!("{threads} threads")),
            &threads,
            |bencher, &threads| {
                let (leaves, _, _) = make_hierarchy();

                bencher.iter(|| {
                    let mut handles = Vec::with_capacity(threads);

                    for thread in 0..threads {
                        let leaf = leaves[thread].clone();

                        handles.push(std::thread::spawn(move || {
                            for _ in 0..(ITERATIONS / threads) {
                                leaf.increment_completed().unwrap();
                            }
                        }));
                    }

                    for handle in handles {
                        handle.join().unwrap();
                    }
                });

                drop(leaves);
            },
        );
    }

    group.finish();
}

criterion_group!(benches, stand_alone, independent_leaves);
criterion_main!(benches);
