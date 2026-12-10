#![cfg(feature = "std")]

use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use opool::{DefaultAllocator, Guard, PoolAllocator, ShardedPool};

/// Counts resets and rejects boxes holding zero.
#[derive(Default)]
struct Counting {
    resets: AtomicUsize,
}

impl PoolAllocator for Counting {
    type Item = Box<usize>;

    fn allocate(&self) -> Box<usize> {
        Box::new(10)
    }

    fn reset(&self, obj: &mut Box<usize>) {
        self.resets.fetch_add(1, Ordering::SeqCst);
        **obj = 10;
    }

    fn is_valid(&self, obj: &Box<usize>) -> bool {
        **obj != 0
    }
}

fn resets(pool: &ShardedPool<Counting>) -> usize {
    pool.allocator().resets.load(Ordering::SeqCst)
}

#[test]
fn shard_count_is_a_power_of_two_that_fits_the_capacity() {
    let cases = [
        (1, 8, 1),
        (3, 8, 4),
        (4, 8, 4),
        (5, 64, 8),
        (8, 3, 2),
        (8, 1, 1),
        (0, 8, 1),
        (usize::MAX, 8, 8),
        (4, 0, 0),
    ];
    for (requested, capacity, expected) in cases {
        let pool =
            ShardedPool::with_shards(requested, capacity, Counting::default());
        assert_eq!(pool.shard_count(), expected, "{requested} {capacity}");
    }
}

#[test]
fn capacity_is_split_evenly_and_never_exceeds_the_request() {
    let pool = ShardedPool::with_shards(4, 10, Counting::default());
    assert_eq!(pool.shard_count(), 4);
    assert_eq!(pool.capacity(), 8);
    let pool = ShardedPool::with_shards(4, 12, Counting::default());
    assert_eq!(pool.capacity(), 12);
}

#[test]
fn default_shards_fit_the_capacity() {
    let pool = ShardedPool::new(1024, Counting::default());
    assert!(pool.shard_count().is_power_of_two());
    assert!(pool.capacity() <= 1024);
    assert!(pool.capacity() > 1024 - pool.shard_count());
}

#[test]
fn get_allocates_when_empty_and_reuses_returned_objects() {
    let pool = ShardedPool::with_shards(4, 8, Counting::default());
    assert!(pool.is_empty());
    let mut guard = pool.get();
    **guard = 5;
    drop(guard);
    assert_eq!(pool.len(), 1);
    assert_eq!(resets(&pool), 1);
    assert_eq!(**pool.get(), 10);
}

#[test]
fn try_get_only_returns_stored_objects() {
    let pool = ShardedPool::with_shards(2, 2, Counting::default());
    assert!(pool.try_get().is_none());
    drop(pool.get());
    let guard = pool.try_get();
    assert!(guard.is_some());
    assert!(pool.try_get().is_none());
}

#[test]
fn objects_returned_by_one_thread_are_found_by_another() {
    let pool = ShardedPool::with_shards(8, 64, Counting::default());
    drop(pool.get());
    assert_eq!(pool.len(), 1);
    // A new thread has a different home shard, so it must search the others.
    thread::scope(|scope| {
        scope.spawn(|| assert!(pool.try_get().is_some()));
    });
}

#[test]
fn a_full_home_shard_drops_returned_objects_without_reset() {
    let pool = ShardedPool::with_shards(2, 2, Counting::default());
    let guards = [pool.get(), pool.get()];
    drop(guards);
    // One object fits in this thread's shard; the other is dropped unreset.
    assert_eq!(pool.len(), 1);
    assert_eq!(resets(&pool), 1);
}

#[test]
fn invalid_objects_are_dropped_without_reset() {
    let pool = ShardedPool::with_shards(2, 4, Counting::default());
    let mut guard = pool.get();
    **guard = 0;
    drop(guard);
    assert!(pool.is_empty());
    assert_eq!(resets(&pool), 0);
}

#[test]
fn zero_capacity_disables_pooling() {
    let pool = ShardedPool::new(0, Counting::default());
    assert_eq!(pool.shard_count(), 0);
    assert_eq!(pool.capacity(), 0);
    assert!(pool.try_get().is_none());
    drop(pool.get());
    assert!(pool.is_empty());
    assert_eq!(resets(&pool), 0);
}

#[test]
fn prefilled_pool_is_full_and_clear_empties_it() {
    let pool = ShardedPool::new_prefilled(16, Counting::default());
    assert_eq!(pool.len(), pool.capacity());
    let taken: Vec<_> = (0..pool.capacity()).map(|_| pool.try_get()).collect();
    assert!(taken.iter().all(Option::is_some));
    assert!(pool.try_get().is_none());
    drop(taken);
    assert!(!pool.is_empty());
    pool.clear();
    assert!(pool.is_empty());
}

#[test]
fn into_inner_detaches_the_object() {
    let pool = ShardedPool::with_shards(2, 4, Counting::default());
    let obj = Guard::into_inner(pool.get());
    assert_eq!(*obj, 10);
    assert!(pool.is_empty());
}

#[test]
fn rc_guards_keep_the_pool_alive() {
    let pool = ShardedPool::with_shards(2, 4, Counting::default()).to_rc();
    let guard = pool.get_rc();
    let weak = Arc::downgrade(&pool);
    drop(pool);
    assert!(weak.upgrade().is_some());
    drop(guard);
    assert!(weak.upgrade().is_none());
}

#[test]
fn try_get_rc_returns_stored_objects() {
    let pool = ShardedPool::with_shards(2, 4, Counting::default()).to_rc();
    assert!(pool.try_get_rc().is_none());
    drop(pool.get_rc());
    assert!(pool.try_get_rc().is_some());
}

#[test]
fn concurrent_use_never_exceeds_capacity() {
    const THREADS: usize = 8;
    let pool = Arc::new(ShardedPool::with_shards(
        4,
        16,
        DefaultAllocator::<Vec<u8>>::new(),
    ));
    let barrier = Arc::new(Barrier::new(THREADS));
    let workers: Vec<_> = (0..THREADS)
        .map(|_| {
            let pool = Arc::clone(&pool);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                for round in 0..100 {
                    let mut first = pool.get();
                    let second = pool.get_rc();
                    first.push(u8::try_from(round % 256).unwrap_or(0));
                    drop((first, second));
                }
            })
        })
        .collect();
    for worker in workers {
        assert!(worker.join().is_ok());
    }
    assert!(pool.len() <= pool.capacity());
    assert!(pool.try_get().is_some());
}

#[test]
fn debug_reports_counts() {
    let pool = ShardedPool::with_shards(2, 4, Counting::default());
    let text = format!("{pool:?}");
    assert!(text.contains("ShardedPool"));
    assert!(text.contains("shard_count: 2"));
}
