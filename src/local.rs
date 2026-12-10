use alloc::{rc::Rc, vec::Vec};
use core::{cell::UnsafeCell, fmt, mem};

use crate::{Guard, PoolAllocator, Recycle};

/// A guard borrowing its [`LocalPool`].
pub type RefLocalGuard<'a, P> =
    Guard<<P as PoolAllocator>::Item, &'a LocalPool<P>>;

/// A guard holding an [`Rc`] to its [`LocalPool`].
pub type RcLocalGuard<P> = Guard<<P as PoolAllocator>::Item, Rc<LocalPool<P>>>;

/// A single threaded object pool.
///
/// The pool can be moved to another thread but not shared between threads,
/// so it needs no synchronization at all. The most recently returned object
/// is handed out first, which keeps hot objects in cache. Allocator hooks and
/// object destructors may use the pool again while they run.
pub struct LocalPool<P: PoolAllocator> {
    allocator: P,
    // Only accessed through `with_storage`.
    storage: UnsafeCell<Vec<P::Item>>,
    capacity: usize,
}

impl<P: PoolAllocator> LocalPool<P> {
    /// Creates an empty pool that stores up to `capacity` objects, reserving
    /// the storage up front.
    #[must_use]
    pub fn new(capacity: usize, allocator: P) -> Self {
        Self {
            allocator,
            storage: UnsafeCell::new(Vec::with_capacity(capacity)),
            capacity,
        }
    }

    /// Creates an empty pool in a const context, for example as the
    /// initializer of a `const` thread local.
    ///
    /// Unlike [`Self::new`], storage grows on demand up to `capacity`
    /// objects.
    #[must_use]
    pub const fn new_const(capacity: usize, allocator: P) -> Self {
        Self {
            allocator,
            storage: UnsafeCell::new(Vec::new()),
            capacity,
        }
    }

    /// Creates a pool filled with `capacity` freshly allocated objects.
    #[must_use]
    pub fn new_prefilled(capacity: usize, allocator: P) -> Self {
        let mut storage = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            storage.push(allocator.allocate());
        }
        Self {
            allocator,
            storage: UnsafeCell::new(storage),
            capacity,
        }
    }

    /// Wraps the pool in an [`Rc`] to use [`Self::get_rc`].
    #[must_use]
    pub fn to_rc(self) -> Rc<Self> {
        Rc::new(self)
    }

    /// Gets a stored object, or allocates one if the pool is empty.
    #[inline]
    pub fn get(&self) -> RefLocalGuard<'_, P> {
        Guard::new(self.take(), self)
    }

    /// Gets a stored object, or `None` if the pool is empty.
    #[inline]
    pub fn try_get(&self) -> Option<RefLocalGuard<'_, P>> {
        self.try_take().map(|obj| Guard::new(obj, self))
    }

    /// Like [`Self::get`], but the guard keeps the pool alive through an
    /// [`Rc`] instead of borrowing it.
    #[inline]
    pub fn get_rc(self: &Rc<Self>) -> RcLocalGuard<P> {
        Guard::new(self.take(), Rc::clone(self))
    }

    /// Like [`Self::try_get`], but the guard keeps the pool alive through an
    /// [`Rc`] instead of borrowing it.
    #[inline]
    pub fn try_get_rc(self: &Rc<Self>) -> Option<RcLocalGuard<P>> {
        self.try_take().map(|obj| Guard::new(obj, Rc::clone(self)))
    }

    /// Returns the allocator of the pool.
    #[inline]
    pub fn allocator(&self) -> &P {
        &self.allocator
    }

    /// Returns the number of stored objects ready to be reused.
    #[inline]
    pub fn len(&self) -> usize {
        self.with_storage(|storage| storage.len())
    }

    /// Returns `true` if no stored object is ready to be reused.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the maximum number of objects the pool stores.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Drops every stored object.
    pub fn clear(&self) {
        // Destructors run after the storage borrow ends, so they may use
        // the pool.
        drop(self.with_storage(mem::take));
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
        self.with_storage(Vec::pop)
    }

    /// Validates, resets, and stores `obj`, or drops it.
    #[inline(always)]
    pub(crate) fn put(&self, mut obj: P::Item) {
        // Skip the reset when the object cannot be stored anyway.
        if self.len() >= self.capacity || !self.allocator.is_valid(&obj) {
            return;
        }
        self.allocator.reset(&mut obj);
        // `reset` may have used the pool, so check for room again. A
        // rejected object is dropped after the storage borrow ends.
        let capacity = self.capacity;
        let rejected = self.with_storage(|storage| {
            if storage.len() < capacity {
                storage.push(obj);
                None
            } else {
                Some(obj)
            }
        });
        drop(rejected);
    }

    /// Runs `f` with exclusive access to the storage.
    ///
    /// `f` must not run allocator hooks or object destructors, which could
    /// use the pool again while the exclusive borrow is alive.
    #[inline(always)]
    fn with_storage<R>(&self, f: impl FnOnce(&mut Vec<P::Item>) -> R) -> R {
        // SAFETY: `LocalPool` is not `Sync`, so only the current thread can
        // reach the storage, and every caller passes an `f` that runs no
        // code able to reach this pool, so this borrow is never aliased.
        f(unsafe { &mut *self.storage.get() })
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for &LocalPool<P> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> Recycle<P::Item> for Rc<LocalPool<P>> {
    #[inline(always)]
    fn recycle(&self, obj: P::Item) {
        self.put(obj);
    }
}

impl<P: PoolAllocator> fmt::Debug for LocalPool<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalPool")
            .field("len", &self.len())
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}
