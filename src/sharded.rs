use alloc::{boxed::Box, sync::Arc};
use core::{
    cell::Cell,
    fmt,
    num::NonZero,
    sync::atomic::{AtomicUsize, Ordering},
};
use std::thread;

use crossbeam_queue::ArrayQueue;

use crate::{Guard, PoolAllocator, Recycle};

/// A guard borrowing its [`ShardedPool`].
pub type ShardedRefGuard<'a, P> =
    Guard<<P as PoolAllocator>::Item, &'a ShardedPool<P>>;

/// A guard holding an [`Arc`] to its [`ShardedPool`].
pub type ShardedRcGuard<P> =
    Guard<<P as PoolAllocator>::Item, Arc<ShardedPool<P>>>;

/// A lock-free object pool split into shards to scale with many threads.
///
/// Unlike [`Pool`](crate::Pool), which keeps all objects in one contended
/// queue, every thread has a home shard. Getting an object searches the home
/// shard first, then the others; returning one stores it in the home shard,
/// or drops it if that shard is full, so one thread keeps at most
/// `capacity / shard_count` objects stored.
///
/// ```compile_fail
/// use std::rc::Rc;
///
/// let shared = Rc::new(0u32);
/// let pool = opool::ShardedPool::new(4, move || *shared);
/// std::thread::spawn(move || drop(pool.get()));
/// ```
pub struct ShardedPool<P: PoolAllocator> {
    allocator: P,
    // Empty for a zero capacity pool, otherwise a power of two in length.
    shards: Box<[ArrayQueue<P::Item>]>,
}

impl<P: PoolAllocator> ShardedPool<P> {
    /// Creates an empty pool that stores up to `capacity` objects, with one
    /// shard per available CPU.
    ///
    /// A `capacity` of zero disables pooling: every request allocates and
    /// every returned object is dropped.
    #[must_use]
    pub fn new(capacity: usize, allocator: P) -> Self {
        let cpus = thread::available_parallelism().map_or(1, NonZero::get);
        Self::with_shards(cpus, capacity, allocator)
    }

    /// Creates an empty pool that stores up to `capacity` objects in
    /// `shards` shards.
    ///
    /// The shard count is rounded up to a power of two, then lowered so each
    /// shard stores at least one object. [`Self::capacity`] may be lower than
    /// `capacity` by less than the shard count.
    #[must_use]
    pub fn with_shards(shards: usize, capacity: usize, allocator: P) -> Self {
        let count = shard_count(shards, capacity);
        let per_shard = capacity.checked_div(count).unwrap_or(0);
        let shards: Box<[_]> =
            (0..count).map(|_| ArrayQueue::new(per_shard)).collect();
        Self { allocator, shards }
    }

    /// Creates a pool with one shard per available CPU, filled with freshly
    /// allocated objects up to its capacity.
    #[must_use]
    pub fn new_prefilled(capacity: usize, allocator: P) -> Self {
        let pool = Self::new(capacity, allocator);
        for shard in &pool.shards {
            for _ in 0..shard.capacity() {
                if shard.push(pool.allocator.allocate()).is_err() {
                    break;
                }
            }
        }
        pool
    }

    /// Wraps the pool in an [`Arc`] to use [`Self::get_rc`].
    #[must_use]
    pub fn to_rc(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Gets a stored object, or allocates one if the pool is empty.
    #[inline]
    pub fn get(&self) -> ShardedRefGuard<'_, P> {
        Guard::new(self.take(), self)
    }

    /// Gets a stored object, or `None` if the pool is empty.
    #[inline]
    pub fn try_get(&self) -> Option<ShardedRefGuard<'_, P>> {
        self.try_take().map(|obj| Guard::new(obj, self))
    }

    /// Like [`Self::get`], but the guard keeps the pool alive through an
    /// [`Arc`] instead of borrowing it.
    #[inline]
    pub fn get_rc(self: &Arc<Self>) -> ShardedRcGuard<P> {
        Guard::new(self.take(), Arc::clone(self))
    }

    /// Like [`Self::try_get`], but the guard keeps the pool alive through an
    /// [`Arc`] instead of borrowing it.
    #[inline]
    pub fn try_get_rc(self: &Arc<Self>) -> Option<ShardedRcGuard<P>> {
        self.try_take().map(|obj| Guard::new(obj, Arc::clone(self)))
    }

    /// Returns the allocator of the pool.
    #[inline]
    pub fn allocator(&self) -> &P {
        &self.allocator
    }

    /// Returns the number of stored objects ready to be reused.
    ///
    /// Shards are counted one by one, so the result is approximate while
    /// other threads use the pool.
    pub fn len(&self) -> usize {
        self.shards.iter().map(ArrayQueue::len).sum()
    }

    /// Returns `true` if no stored object is ready to be reused.
    pub fn is_empty(&self) -> bool {
        self.shards.iter().all(ArrayQueue::is_empty)
    }

    /// Returns the maximum number of objects the pool stores.
    pub fn capacity(&self) -> usize {
        self.shards.iter().map(ArrayQueue::capacity).sum()
    }

    /// Returns the number of shards, zero for a zero capacity pool.
    #[inline]
    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    /// Drops every stored object.
    ///
    /// Objects returned concurrently while clearing may remain stored.
    pub fn clear(&self) {
        for shard in &self.shards {
            for _ in 0..shard.capacity() {
                if shard.pop().is_none() {
                    break;
                }
            }
        }
    }

    #[inline(always)]
    fn take(&self) -> P::Item {
        match self.try_take() {
            Some(obj) => obj,
            None => self.allocator.allocate(),
        }
    }

    /// Pops from the home shard, then from the others in order.
    #[inline(always)]
    fn try_take(&self) -> Option<P::Item> {
        let len = self.shards.len();
        if len == 0 {
            return None;
        }
        let home_idx = thread_index() & (len - 1);
        let home = &self.shards[home_idx];
        if !home.is_empty() {
            if let Some(obj) = home.pop() {
                return Some(obj);
            }
        }
        if len == 1 {
            return None;
        }
        self.try_take_other(home_idx)
    }

    #[cold]
    #[inline(never)]
    fn try_take_other(&self, home_idx: usize) -> Option<P::Item> {
        let (before, from_home) = self.shards.split_at(home_idx);
        for shard in from_home[1..].iter().chain(before) {
            if !shard.is_empty() {
                if let Some(obj) = shard.pop() {
                    return Some(obj);
                }
            }
        }
        None
    }

    /// Validates, resets, and stores `obj` in the home shard, or drops it.
    #[inline(always)]
    fn put(&self, mut obj: P::Item) {
        let len = self.shards.len();
        if len == 0 {
            return;
        }
        let home = &self.shards[thread_index() & (len - 1)];
        // Skip the reset when the object cannot be stored anyway.
        if home.is_full() || !self.allocator.is_valid(&obj) {
            return;
        }
        self.allocator.reset(&mut obj);
        // A shard filled meanwhile rejects the object, which is dropped.
        if let Err(rejected) = home.push(obj) {
            drop(rejected);
        }
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for &ShardedPool<P> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for Arc<ShardedPool<P>> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> fmt::Debug for ShardedPool<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShardedPool")
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .field("shard_count", &self.shard_count())
            .finish_non_exhaustive()
    }
}

/// Returns the largest power of two not above `capacity`, `requested`
/// rounded up to a power of two, or zero for a zero capacity.
fn shard_count(requested: usize, capacity: usize) -> usize {
    let wanted = requested.max(1).checked_next_power_of_two();
    let fitting = capacity.checked_ilog2().map_or(0, |bit| 1 << bit);
    wanted.map_or(fitting, |wanted| wanted.min(fitting))
}

/// Hands out home shard indices to threads in turn (1-based; 0 means unset).
static NEXT_INDEX: AtomicUsize = AtomicUsize::new(1);

std::thread_local! {
    static INDEX: Cell<usize> = const { Cell::new(0) };
}

#[cold]
#[inline(never)]
fn init_thread_index() -> usize {
    let mut fresh = NEXT_INDEX.fetch_add(1, Ordering::Relaxed);
    if fresh == 0 {
        fresh = NEXT_INDEX.fetch_add(1, Ordering::Relaxed);
    }
    INDEX.set(fresh);
    fresh.wrapping_sub(1)
}

/// Returns the calling thread's index, the same for every sharded pool.
#[inline(always)]
fn thread_index() -> usize {
    let stored = INDEX.get();
    if stored != 0 {
        stored.wrapping_sub(1)
    } else {
        init_thread_index()
    }
}
