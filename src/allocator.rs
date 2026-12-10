use core::{fmt, marker::PhantomData};

/// Creates, resets, and validates the objects of a pool.
///
/// Closures and function pointers returning an object implement this trait,
/// so `Pool::new(64, || Vec::<u8>::with_capacity(4096))` works without a
/// dedicated type. Implement the trait directly to customize [`Self::reset`]
/// or [`Self::is_valid`].
pub trait PoolAllocator {
    /// The type of the pooled objects.
    type Item;

    /// Creates a new object.
    fn allocate(&self) -> Self::Item;

    /// Restores a returned object to its initial state before it is stored
    /// back in the pool.
    ///
    /// Runs when a guard is dropped, only for objects that passed
    /// [`Self::is_valid`] and fit in the pool. Objects handed out by the pool
    /// are therefore always fresh or reset. By default this does nothing.
    #[inline(always)]
    fn reset(&self, _obj: &mut Self::Item) {}

    /// Checks whether a returned object may be stored back in the pool.
    ///
    /// Objects that fail validation are dropped instead. By default every
    /// object is valid.
    #[inline(always)]
    fn is_valid(&self, _obj: &Self::Item) -> bool {
        true
    }
}

impl<T, F: Fn() -> T> PoolAllocator for F {
    type Item = T;

    #[inline(always)]
    fn allocate(&self) -> T {
        self()
    }
}

/// An allocator that creates objects with [`Default::default`].
///
/// Returned objects are not reset; implement [`PoolAllocator`] directly when
/// objects need cleanup between uses.
pub struct DefaultAllocator<T>(PhantomData<fn() -> T>);

impl<T> DefaultAllocator<T> {
    /// Creates the allocator.
    #[must_use]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T: Default> PoolAllocator for DefaultAllocator<T> {
    type Item = T;

    #[inline(always)]
    fn allocate(&self) -> T {
        T::default()
    }
}

impl<T> Default for DefaultAllocator<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for DefaultAllocator<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for DefaultAllocator<T> {}

impl<T> fmt::Debug for DefaultAllocator<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DefaultAllocator")
    }
}
