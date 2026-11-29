use std::{
    hint::black_box,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Barrier,
    },
    thread,
};

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

use sitrep::test_utils::make_hierarchy;

const WRITER_STEPS: [usize; 3] = [1, 4, 8];
const UPDATES_PER_ROUND: usize = 1_000;

pub fn concurrent_reads(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("report(): concurrent writes");

    for writers in WRITER_STEPS {
        group.throughput(Throughput::Elements(writers as u64));
        group.bench_with_input(
            BenchmarkId::from_parameter(format!("{writers} writers")),
            &writers,
            |bencher, &writers| {
                let (leaves, reporter, _) = make_hierarchy();
                let barrier = Arc::new(Barrier::new(writers + 1));
                let stop = Arc::new(AtomicBool::new(false));
                let mut handles = Vec::with_capacity(writers);

                for writer in 0..writers {
                    let leaf = leaves[writer].clone();
                    let barrier = Arc::clone(&barrier);
                    let stop = Arc::clone(&stop);

                    handles.push(thread::spawn(move || loop {
                        barrier.wait();

                        if stop.load(Ordering::Acquire) {
                            break;
                        }

                        for _ in 0..UPDATES_PER_ROUND {
                            leaf.increment_completed().unwrap();
                        }

                        barrier.wait();
                    }));
                }

                bencher.iter(|| {
                    barrier.wait();

                    black_box(reporter.report());

                    barrier.wait();
                });

                stop.store(true, Ordering::Release);
                barrier.wait();

                for handle in handles {
                    handle.join().unwrap();
                }

                drop(leaves);
            },
        );
    }

    group.finish();
}

criterion_group!(benches, concurrent_reads);
criterion_main!(benches);
