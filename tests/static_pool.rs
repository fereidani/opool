use std::{
    cell::RefCell,
    mem::size_of,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use opool::{
    Guard, LocalPool, Pool, PoolAllocator, StaticGuard, StaticPool,
    ThreadCache, ThreadLocalGuard, ThreadLocalPool, static_pool,
};

struct BoxAllocator;

impl PoolAllocator for BoxAllocator {
    type Item = Box<usize>;

    fn allocate(&self) -> Box<usize> {
        Box::new(10)
    }

    fn reset(&self, obj: &mut Box<usize>) {
        **obj = 10;
    }
}

struct BufAllocator;

const BUF_CAPACITY: usize = 64;

impl PoolAllocator for BufAllocator {
    type Item = Vec<u8>;

    fn allocate(&self) -> Vec<u8> {
        Vec::with_capacity(BUF_CAPACITY)
    }

    fn reset(&self, obj: &mut Vec<u8>) {
        obj.clear();
    }

    fn is_valid(&self, obj: &Vec<u8>) -> bool {
        obj.capacity() == BUF_CAPACITY
    }
}

static INIT_CALLS: AtomicUsize = AtomicUsize::new(0);

fn counted_pool() -> Pool<BoxAllocator> {
    INIT_CALLS.fetch_add(1, Ordering::SeqCst);
    Pool::new(4, BoxAllocator)
}

// Every test uses its own pools: process-wide pools are shared by tests
// running in parallel, and with `--test-threads=1` all tests share one
// thread and therefore one set of thread local pools.
static_pool! {
    static SHARED: Pool<BoxAllocator> = Pool::new(4, BoxAllocator);
    static SHARED_PREFILLED: Pool<BoxAllocator> =
        Pool::new_prefilled(1, BoxAllocator);
    static SHARED_VALIDATE: Pool<BufAllocator> = Pool::new(4, BufAllocator);
    static SHARED_THREADS: Pool<BufAllocator> = Pool::new(16, BufAllocator);
    static SHARED_LAZY: Pool<BoxAllocator> = counted_pool();
    static SHARED_ZERO: Pool<BoxAllocator> = Pool::new(0, BoxAllocator);
    static SHARED_FN: Pool<fn() -> Vec<u32>> = Pool::new(2, Vec::new);

    #[thread_cache(2)]
    static CACHED: Pool<BoxAllocator> = Pool::new(4, BoxAllocator);
    /// Doc comments may come before the cache attribute.
    #[thread_cache(2)]
    static CACHED_OVERFLOW: Pool<BoxAllocator> = Pool::new(4, BoxAllocator);
    #[thread_cache(4)]
    static CACHED_EXIT: Pool<BoxAllocator> = Pool::new(8, BoxAllocator);
    #[thread_cache(4)]
    static CACHED_MOVE: Pool<BoxAllocator> = Pool::new(8, BoxAllocator);
    #[thread_cache(4)]
    static CACHED_VALIDATE: Pool<BufAllocator> = Pool::new(4, BufAllocator);

    static LOCAL: LocalPool<BoxAllocator> =
        const { LocalPool::new_const(4, BoxAllocator) };
    static LOCAL_LAZY: LocalPool<BoxAllocator> =
        LocalPool::new_prefilled(2, BoxAllocator);
    static LOCAL_THREADS: LocalPool<BufAllocator> =
        const { LocalPool::new_const(4, BufAllocator) };
    static LOCAL_TEARDOWN: LocalPool<BoxAllocator> =
        const { LocalPool::new_const(4, BoxAllocator) };
    static LOCAL_DIRECT: LocalPool<BoxAllocator> =
        const { LocalPool::new_const(4, BoxAllocator) };
}

#[test]
fn guards_have_no_pool_pointer() {
    assert_eq!(size_of::<SHARED>(), 0);
    assert_eq!(size_of::<StaticGuard<SHARED>>(), size_of::<Box<usize>>());
    assert_eq!(
        size_of::<Option<ThreadLocalGuard<LOCAL>>>(),
        size_of::<Box<usize>>()
    );
}

#[test]
fn shared_pool_recycles_and_resets() {
    assert!(SHARED.is_empty());
    let mut guard = SHARED.get();
    **guard = 42;
    let addr = &raw const **guard;
    drop(guard);
    assert_eq!(SHARED.len(), 1);

    let guard = SHARED.get();
    assert_eq!(&raw const **guard, addr);
    assert_eq!(**guard, 10);
    assert_eq!(SHARED.capacity(), 4);
}

#[test]
fn shared_try_get_uses_prefilled_objects() {
    let guard = SHARED_PREFILLED.try_get();
    assert!(guard.is_some());
    assert!(SHARED_PREFILLED.try_get().is_none());
}

#[test]
fn shared_invalid_objects_are_not_recycled() {
    let mut guard = SHARED_VALIDATE.get();
    guard.reserve(BUF_CAPACITY * 4);
    drop(guard);
    assert!(SHARED_VALIDATE.is_empty());
}

#[test]
fn shared_pool_is_built_once() {
    let first = <SHARED_LAZY as StaticPool>::pool();
    let second = <SHARED_LAZY as StaticPool>::pool();
    assert!(std::ptr::eq(first, second));
    assert_eq!(INIT_CALLS.load(Ordering::SeqCst), 1);
}

#[test]
fn shared_zero_capacity_disables_pooling() {
    drop(SHARED_ZERO.get());
    assert_eq!(SHARED_ZERO.capacity(), 0);
    assert!(SHARED_ZERO.is_empty());
}

#[test]
fn shared_pool_accepts_function_allocators() {
    let obj = Guard::into_inner(SHARED_FN.get());
    assert_eq!(obj, Vec::<u32>::new());
}

#[test]
fn shared_guards_move_between_threads() {
    let guards: Vec<_> = (0..8u8)
        .map(|i| {
            let mut guard = SHARED_THREADS.get();
            guard.push(i);
            guard
        })
        .collect();
    let handles: Vec<_> = guards
        .into_iter()
        .map(|guard| thread::spawn(move || guard[0]))
        .collect();
    let sum: u32 = handles
        .into_iter()
        .filter_map(|handle| handle.join().ok())
        .map(u32::from)
        .sum();
    assert_eq!(sum, (0..8).sum::<u32>());
    assert_eq!(SHARED_THREADS.len(), 8);
}

#[test]
fn local_pool_recycles_and_resets() {
    let mut guard = LOCAL.get();
    **guard = 42;
    drop(guard);
    assert_eq!(LOCAL.len(), 1);
    assert_eq!(**LOCAL.get(), 10);
    assert_eq!(LOCAL.capacity(), 4);
}

#[test]
fn local_lazy_pool_is_prefilled_per_thread() {
    let first = LOCAL_LAZY.try_get();
    let second = LOCAL_LAZY.try_get();
    assert!(first.is_some() && second.is_some());
    assert!(LOCAL_LAZY.try_get().is_none());

    let other = thread::spawn(|| LOCAL_LAZY.len()).join();
    assert_eq!(other.ok(), Some(2));
}

#[test]
fn local_pools_are_per_thread() {
    drop(LOCAL_THREADS.get());
    let other = thread::spawn(|| {
        let before = LOCAL_THREADS.len();
        drop(LOCAL_THREADS.get());
        (before, LOCAL_THREADS.len())
    })
    .join();
    assert_eq!(other.ok(), Some((0, 1)));
    assert_eq!(LOCAL_THREADS.len(), 1);
}

#[test]
fn local_trait_gives_direct_pool_access() {
    let len = <LOCAL_DIRECT as ThreadLocalPool>::with(|pool| {
        drop(pool.get());
        pool.len()
    });
    assert_eq!(len, Some(1));
}

struct GetOnDrop(Option<ThreadLocalGuard<LOCAL_TEARDOWN>>);

impl Drop for GetOnDrop {
    fn drop(&mut self) {
        // Runs during thread teardown, possibly after the pool is gone.
        let fresh = LOCAL_TEARDOWN.get();
        assert_eq!(**fresh, 10);
        drop(self.0.take());
    }
}

thread_local! {
    static HOLDER: RefCell<Option<GetOnDrop>> = const { RefCell::new(None) };
}

#[test]
fn local_pool_use_during_thread_teardown_does_not_panic() {
    let joined = thread::spawn(|| {
        HOLDER.with(|holder| {
            *holder.borrow_mut() = Some(GetOnDrop(Some(LOCAL_TEARDOWN.get())));
        });
        drop(LOCAL_TEARDOWN.get());
    })
    .join();
    assert!(joined.is_ok());
}

fn cached<S: StaticPool>() -> Option<usize> {
    S::with_cache(ThreadCache::len)
}

#[test]
fn cached_pool_keeps_returned_objects_in_the_thread() {
    let mut guard = CACHED.get();
    **guard = 42;
    let addr = &raw const **guard;
    drop(guard);
    assert_eq!(cached::<CACHED>(), Some(1));
    assert!(CACHED.is_empty());

    let guard = CACHED.try_get();
    assert!(
        guard
            .as_ref()
            .is_some_and(|guard| &raw const ***guard == addr)
    );
    assert!(guard.is_some_and(|guard| **guard == 10));
}

#[test]
fn cached_pool_overflows_into_the_shared_pool() {
    let guards = [
        CACHED_OVERFLOW.get(),
        CACHED_OVERFLOW.get(),
        CACHED_OVERFLOW.get(),
    ];
    drop(guards);
    assert_eq!(cached::<CACHED_OVERFLOW>(), Some(2));
    assert_eq!(CACHED_OVERFLOW.len(), 1);
}

#[test]
fn cached_objects_return_to_the_shared_pool_on_thread_exit() {
    let cached_in_thread = thread::spawn(|| {
        drop([CACHED_EXIT.get(), CACHED_EXIT.get()]);
        cached::<CACHED_EXIT>()
    })
    .join();
    assert_eq!(cached_in_thread.ok().flatten(), Some(2));
    assert_eq!(CACHED_EXIT.len(), 2);
}

#[test]
fn cached_guard_returns_to_the_dropping_thread() {
    let guard = CACHED_MOVE.get();
    let in_other = thread::spawn(move || {
        drop(guard);
        cached::<CACHED_MOVE>()
    })
    .join();
    assert_eq!(in_other.ok().flatten(), Some(1));
    assert_eq!(cached::<CACHED_MOVE>(), Some(0));
    assert_eq!(CACHED_MOVE.len(), 1);
}

#[test]
fn cached_pool_drops_invalid_objects() {
    let mut guard = CACHED_VALIDATE.get();
    guard.reserve(BUF_CAPACITY * 4);
    drop(guard);
    assert_eq!(cached::<CACHED_VALIDATE>(), Some(0));
    assert!(CACHED_VALIDATE.is_empty());
}
