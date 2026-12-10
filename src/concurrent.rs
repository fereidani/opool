use alloc::sync::Arc;
use core::fmt;

use crossbeam_queue::ArrayQueue;

use crate::{Guard, PoolAllocator, Recycle};

/// A guard borrowing its [`Pool`].
pub type RefGuard<'a, P> = Guard<<P as PoolAllocator>::Item, &'a Pool<P>>;

/// A guard holding an [`Arc`] to its [`Pool`].
pub type RcGuard<P> = Guard<<P as PoolAllocator>::Item, Arc<Pool<P>>>;

/// A lock-free object pool that can be shared between threads.
///
/// Objects are stored in a bounded lock-free queue. Getting an object pops a
/// stored one or allocates a new one; dropping its guard validates, resets,
/// and stores it again, or drops it when the pool is full. All threads use
/// the same queue; with the `std` feature, prefer `ShardedPool` when many
/// threads use the pool at the same time.
///
/// The pool is `Send` and `Sync` only when its allocator and objects allow
/// it:
///
/// ```compile_fail
/// use std::rc::Rc;
///
/// let shared = Rc::new(0u32);
/// let pool = opool::Pool::new(4, move || *shared);
/// std::thread::spawn(move || drop(pool.get()));
/// ```
pub struct Pool<P: PoolAllocator> {
    allocator: P,
    // `None` for a zero capacity pool, which never stores objects.
    storage: Option<ArrayQueue<P::Item>>,
}

impl<P: PoolAllocator> Pool<P> {
    /// Creates an empty pool that stores up to `capacity` objects.
    ///
    /// A `capacity` of zero disables pooling: every request allocates and
    /// every returned object is dropped.
    #[must_use]
    pub fn new(capacity: usize, allocator: P) -> Self {
        let storage = (capacity > 0).then(|| ArrayQueue::new(capacity));
        Self { allocator, storage }
    }

    /// Creates a pool filled with `capacity` freshly allocated objects.
    #[must_use]
    pub fn new_prefilled(capacity: usize, allocator: P) -> Self {
        let pool = Self::new(capacity, allocator);
        if let Some(storage) = &pool.storage {
            for _ in 0..capacity {
                if storage.push(pool.allocator.allocate()).is_err() {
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
    pub fn get(&self) -> RefGuard<'_, P> {
        Guard::new(self.take(), self)
    }

    /// Gets a stored object, or `None` if the pool is empty.
    #[inline]
    pub fn try_get(&self) -> Option<RefGuard<'_, P>> {
        self.try_take().map(|obj| Guard::new(obj, self))
    }

    /// Like [`Self::get`], but the guard keeps the pool alive through an
    /// [`Arc`] instead of borrowing it.
    #[inline]
    pub fn get_rc(self: &Arc<Self>) -> RcGuard<P> {
        Guard::new(self.take(), Arc::clone(self))
    }

    /// Like [`Self::try_get`], but the guard keeps the pool alive through an
    /// [`Arc`] instead of borrowing it.
    #[inline]
    pub fn try_get_rc(self: &Arc<Self>) -> Option<RcGuard<P>> {
        self.try_take().map(|obj| Guard::new(obj, Arc::clone(self)))
    }

    /// Returns the allocator of the pool.
    #[inline]
    pub fn allocator(&self) -> &P {
        &self.allocator
    }

    /// Returns the number of stored objects ready to be reused.
    #[inline]
    pub fn len(&self) -> usize {
        self.storage.as_ref().map_or(0, ArrayQueue::len)
    }

    /// Returns `true` if no stored object is ready to be reused.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the maximum number of objects the pool stores.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.storage.as_ref().map_or(0, ArrayQueue::capacity)
    }

    /// Drops every stored object.
    ///
    /// Objects returned concurrently while clearing may remain stored.
    pub fn clear(&self) {
        let Some(storage) = &self.storage else {
            return;
        };
        for _ in 0..storage.capacity() {
            if storage.pop().is_none() {
                break;
            }
        }
    }

    #[inline(always)]
    pub(crate) fn take(&self) -> P::Item {
        match self.try_take() {
            Some(obj) => obj,
            None => self.allocator.allocate(),
        }
    }

    #[inline(always)]
    pub(crate) fn try_take(&self) -> Option<P::Item> {
        self.storage.as_ref()?.pop()
    }

    /// Validates, resets, and stores `obj`, or drops it.
    #[inline(always)]
    pub(crate) fn put(&self, obj: P::Item) {
        // Skip the reset when the object cannot be stored anyway.
        if self.storage.as_ref().is_none_or(ArrayQueue::is_full) {
            return;
        }
        if let Some(obj) = self.prepare(obj) {
            self.store(obj);
        }
    }

    /// Validates and resets a returned object, or drops it and returns
    /// `None` if it is invalid.
    #[inline(always)]
    pub(crate) fn prepare(&self, mut obj: P::Item) -> Option<P::Item> {
        if !self.allocator.is_valid(&obj) {
            return None;
        }
        self.allocator.reset(&mut obj);
        Some(obj)
    }

    /// Stores an already prepared object, or drops it if the pool is full.
    #[inline(always)]
    pub(crate) fn store(&self, obj: P::Item) {
        // A full pool rejects the object; dropping it is the intended
        // overflow behavior.
        if let Some(Err(rejected)) =
            self.storage.as_ref().map(|storage| storage.push(obj))
        {
            drop(rejected);
        }
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for &Pool<P> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for Arc<Pool<P>> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> fmt::Debug for Pool<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pool")
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .finish_non_exhaustive()
    }
}
