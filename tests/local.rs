use std::{cell::Cell, rc::Rc, thread};

use opool::{Guard, LocalPool, PoolAllocator};

/// Counts resets and rejects boxes holding zero.
#[derive(Default)]
struct Counting {
    resets: Cell<usize>,
}

impl PoolAllocator for Counting {
    type Item = Box<usize>;

    fn allocate(&self) -> Box<usize> {
        Box::new(10)
    }

    fn reset(&self, obj: &mut Box<usize>) {
        self.resets.set(self.resets.get() + 1);
        **obj = 10;
    }

    fn is_valid(&self, obj: &Box<usize>) -> bool {
        **obj != 0
    }
}

#[test]
fn get_allocates_when_empty() {
    let pool = LocalPool::new(4, Counting::default());
    assert_eq!(**pool.get(), 10);
    assert_eq!(pool.len(), 1);
    assert_eq!(pool.capacity(), 4);
}

#[test]
fn try_get_only_returns_stored_objects() {
    let pool = LocalPool::new_prefilled(1, Counting::default());
    let guard = pool.try_get();
    assert!(guard.is_some());
    assert!(pool.try_get().is_none());
}

#[test]
fn most_recently_returned_object_is_reused_first() {
    let pool = LocalPool::new(4, Counting::default());
    let first = pool.get();
    let second = pool.get();
    let second_addr = &raw const **second;
    drop(first);
    drop(second);

    assert_eq!(&raw const **pool.get(), second_addr);
}

#[test]
fn objects_are_reset_on_return() {
    let pool = LocalPool::new(4, Counting::default());
    let mut guard = pool.get();
    **guard = 42;
    drop(guard);
    assert_eq!(pool.allocator().resets.get(), 1);

    let guard = pool.get();
    assert_eq!(**guard, 10);
    assert_eq!(pool.allocator().resets.get(), 1);
}

#[test]
fn invalid_and_excess_objects_are_dropped_without_reset() {
    let pool = LocalPool::new(2, Counting::default());
    let mut invalid = pool.get();
    **invalid = 0;
    drop(invalid);
    assert!(pool.is_empty());

    let guards = [pool.get(), pool.get(), pool.get()];
    drop(guards);
    assert_eq!(pool.len(), 2);
    assert_eq!(pool.allocator().resets.get(), 2);
}

#[test]
fn const_pool_grows_up_to_capacity() {
    let pool = const {
        LocalPool::new_const(
            2,
            Counting {
                resets: Cell::new(0),
            },
        )
    };
    let guards = [pool.get(), pool.get(), pool.get()];
    drop(guards);
    assert_eq!(pool.len(), 2);
}

#[test]
fn zero_capacity_disables_pooling() {
    let pool = LocalPool::new(0, Counting::default());
    drop(pool.get());
    assert!(pool.is_empty());
}

#[test]
fn clear_drops_stored_objects() {
    let pool = LocalPool::new_prefilled(3, Counting::default());
    pool.clear();
    assert!(pool.is_empty());
}

#[test]
fn rc_guards_keep_the_pool_alive() {
    let pool = LocalPool::new(4, Counting::default()).to_rc();
    let guard = pool.get_rc();
    assert!(pool.try_get_rc().is_none());
    let weak = Rc::downgrade(&pool);
    drop(pool);
    assert!(weak.upgrade().is_some());
    drop(guard);
    assert!(weak.upgrade().is_none());
}

#[test]
fn rc_into_inner_releases_the_pool() {
    let pool = Rc::new(LocalPool::new(4, Counting::default()));
    let obj = Guard::into_inner(pool.get_rc());
    assert_eq!(*obj, 10);
    assert_eq!(Rc::strong_count(&pool), 1);
}

#[test]
fn pool_can_move_to_another_thread() {
    let pool = LocalPool::new_prefilled(2, || vec![0u8; 8]);
    let len = thread::spawn(move || {
        drop(pool.get());
        pool.len()
    })
    .join();
    assert_eq!(len.ok(), Some(2));
}

/// Calls back into its own pool from every allocator hook.
struct Reentrant;

impl PoolAllocator for Reentrant {
    type Item = Tracked;

    fn allocate(&self) -> Tracked {
        Tracked(REENTRANT.with(LocalPool::len))
    }

    fn reset(&self, obj: &mut Tracked) {
        obj.0 = REENTRANT.with(LocalPool::len);
    }

    fn is_valid(&self, _obj: &Tracked) -> bool {
        REENTRANT.with(|pool| pool.len() < pool.capacity())
    }
}

/// An item whose destructor inspects the pool that owns it.
struct Tracked(usize);

impl Drop for Tracked {
    fn drop(&mut self) {
        // `try_with` because the pool itself drops items during teardown.
        let _ = REENTRANT.try_with(LocalPool::len);
    }
}

thread_local! {
    static REENTRANT: LocalPool<Reentrant> =
        const { LocalPool::new_const(2, Reentrant) };
}

#[test]
fn allocator_hooks_and_destructors_may_reenter_the_pool() {
    REENTRANT.with(|pool| {
        let guards = [pool.get(), pool.get(), pool.get()];
        assert!(guards.iter().all(|guard| guard.0 == 0));
        drop(guards);
        assert_eq!(pool.len(), 2);

        assert_eq!(pool.get().0, 1);
        pool.clear();
        assert!(pool.is_empty());
    });
}
