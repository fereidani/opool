use std::{
    collections::HashSet,
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use opool::{DefaultAllocator, Guard, Pool, PoolAllocator, RefGuard};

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

fn resets(pool: &Pool<Counting>) -> usize {
    pool.allocator().resets.load(Ordering::SeqCst)
}

#[test]
fn get_allocates_when_empty() {
    let pool = Pool::new(4, Counting::default());
    assert!(pool.is_empty());
    assert_eq!(**pool.get(), 10);
    assert_eq!(pool.len(), 1);
    assert_eq!(pool.capacity(), 4);
}

#[test]
fn try_get_only_returns_stored_objects() {
    let pool = Pool::new_prefilled(1, Counting::default());
    let guard = pool.try_get();
    assert!(guard.is_some());
    assert!(pool.try_get().is_none());
    drop(guard);
    assert_eq!(pool.len(), 1);
}

#[test]
fn objects_are_reset_on_return() {
    let pool = Pool::new(4, Counting::default());
    let mut guard = pool.get();
    **guard = 42;
    drop(guard);
    assert_eq!(resets(&pool), 1);

    let guard = pool.get();
    assert_eq!(**guard, 10);
    assert_eq!(resets(&pool), 1);
}

#[test]
fn invalid_objects_are_dropped_without_reset() {
    let pool = Pool::new(4, Counting::default());
    let mut guard = pool.get();
    **guard = 0;
    drop(guard);
    assert!(pool.is_empty());
    assert_eq!(resets(&pool), 0);
}

#[test]
fn objects_beyond_capacity_are_dropped_without_reset() {
    let pool = Pool::new(2, Counting::default());
    let guards = [pool.get(), pool.get(), pool.get()];
    drop(guards);
    assert_eq!(pool.len(), 2);
    assert_eq!(resets(&pool), 2);
}

#[test]
fn zero_capacity_disables_pooling() {
    let pool = Pool::new(0, Counting::default());
    assert_eq!(pool.capacity(), 0);
    drop(pool.get());
    assert!(pool.is_empty());
    assert!(pool.try_get().is_none());
    pool.clear();

    let prefilled = Pool::new_prefilled(0, Counting::default());
    assert!(prefilled.is_empty());
}

#[test]
fn clear_drops_stored_objects() {
    let pool = Pool::new_prefilled(3, Counting::default());
    pool.clear();
    assert!(pool.is_empty());
}

#[test]
fn into_inner_detaches_object() {
    let pool = Pool::new(4, Counting::default());
    let obj = Guard::into_inner(pool.get());
    assert_eq!(*obj, 10);
    assert!(pool.is_empty());
}

struct Named(&'static str);

#[allow(
    clippy::wrong_self_convention,
    reason = "mirrors item methods that share a name with guard functions"
)]
impl Named {
    fn into_inner(&self) -> &'static str {
        self.0
    }

    fn handle(&self) -> &'static str {
        self.0
    }
}

#[test]
fn guard_functions_do_not_shadow_item_methods() {
    let pool = Pool::new(1, || Named("item"));
    let guard = pool.get();
    assert_eq!(guard.into_inner(), "item");
    assert_eq!(guard.handle(), "item");
}

#[test]
fn rc_guards_keep_the_pool_alive() {
    let pool = Pool::new(4, Counting::default()).to_rc();
    let guard = pool.get_rc();
    assert!(pool.try_get_rc().is_none());

    let weak = Arc::downgrade(&pool);
    drop(pool);
    assert!(weak.upgrade().is_some());
    drop(guard);
    assert!(weak.upgrade().is_none());
}

#[test]
fn rc_into_inner_releases_the_pool() {
    let pool = Arc::new(Pool::new(4, Counting::default()));
    let obj = Guard::into_inner(pool.get_rc());
    assert_eq!(*obj, 10);
    assert_eq!(Arc::strong_count(&pool), 1);
}

#[test]
fn closures_and_default_are_allocators() {
    let buffers = Pool::new(2, || Vec::<u8>::with_capacity(16));
    assert_eq!(buffers.get().capacity(), 16);

    let numbers = Pool::new(2, DefaultAllocator::<u64>::new());
    assert_eq!(*numbers.get(), 0);
}

#[test]
#[allow(
    clippy::mutable_key_type,
    reason = "a guard hashes and compares only its item, never the pool"
)]
fn guards_work_as_borrowed_keys() {
    let pool = Pool::new(2, DefaultAllocator::<u64>::new());
    let mut set = HashSet::new();
    set.insert(pool.get());
    assert!(set.contains(&0));
}

#[test]
fn guard_size_is_object_plus_reference() {
    assert_eq!(
        size_of::<RefGuard<'_, Counting>>(),
        size_of::<Box<usize>>() + size_of::<&Pool<Counting>>()
    );
}

#[test]
fn guards_move_between_threads() {
    let pool = Pool::new(16, Counting::default());
    let guards = [pool.get(), pool.get(), pool.get(), pool.get()];
    thread::scope(|scope| {
        for guard in guards {
            scope.spawn(move || assert_eq!(**guard, 10));
        }
    });
    assert_eq!(pool.len(), 4);
}
