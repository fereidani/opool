use core::{
    borrow::{Borrow, BorrowMut},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
    ptr,
};

/// Takes back objects whose [`Guard`] was dropped.
///
/// The pools of this crate implement it for every way a guard can refer to
/// its pool: a reference, a reference counted pointer, or a zero-sized handle
/// naming a static pool. Implement it to build a guard over a custom pool.
pub trait Recycle<T> {
    /// Receives an object whose guard was dropped.
    fn recycle(&self, obj: T);
}

/// A smart pointer to a pooled object that returns it to its pool on drop.
///
/// `H` is the handle the guard uses to reach its pool, so the guard is
/// `Send` or `Sync` exactly when `T` and the handle are. Like `Box`, the
/// guard's own operations are associated functions, such as
/// [`Guard::into_inner`], so they never shadow methods of `T`.
pub struct Guard<T, H: Recycle<T>> {
    obj: ManuallyDrop<T>,
    handle: H,
}

impl<T, H: Recycle<T>> Guard<T, H> {
    /// Wraps `obj` so that it is passed to `handle` when the guard is dropped.
    #[inline(always)]
    pub fn new(obj: T, handle: H) -> Self {
        Self {
            obj: ManuallyDrop::new(obj),
            handle,
        }
    }

    /// Consumes the guard and returns the object without returning it to
    /// the pool.
    #[inline]
    pub fn into_inner(this: Self) -> T {
        let this = ManuallyDrop::new(this);
        // SAFETY: `this` is never dropped, so `obj` and `handle` are each
        // moved out exactly once.
        let (obj, handle) = unsafe {
            (
                ManuallyDrop::into_inner(ptr::read(&raw const this.obj)),
                ptr::read(&raw const this.handle),
            )
        };
        drop(handle);
        obj
    }

    /// Returns the handle the guard uses to reach its pool.
    #[inline(always)]
    pub fn handle(this: &Self) -> &H {
        &this.handle
    }
}

impl<T, H: Recycle<T>> Drop for Guard<T, H> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `drop` runs at most once and `obj` is not used afterwards.
        let obj = unsafe { ManuallyDrop::take(&mut self.obj) };
        self.handle.recycle(obj);
    }
}

impl<T, H: Recycle<T>> Deref for Guard<T, H> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        &self.obj
    }
}

impl<T, H: Recycle<T>> DerefMut for Guard<T, H> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.obj
    }
}

impl<T, H: Recycle<T>> AsRef<T> for Guard<T, H> {
    #[inline(always)]
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T, H: Recycle<T>> AsMut<T> for Guard<T, H> {
    #[inline(always)]
    fn as_mut(&mut self) -> &mut T {
        self
    }
}

impl<T, H: Recycle<T>> Borrow<T> for Guard<T, H> {
    #[inline(always)]
    fn borrow(&self) -> &T {
        self
    }
}

impl<T, H: Recycle<T>> BorrowMut<T> for Guard<T, H> {
    #[inline(always)]
    fn borrow_mut(&mut self) -> &mut T {
        self
    }
}

impl<T: Hash, H: Recycle<T>> Hash for Guard<T, H> {
    #[inline]
    fn hash<S: Hasher>(&self, state: &mut S) {
        (**self).hash(state);
    }
}

impl<T: fmt::Display, H: Recycle<T>> fmt::Display for Guard<T, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl<T: fmt::Debug, H: Recycle<T>> fmt::Debug for Guard<T, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: fmt::Pointer, H: Recycle<T>> fmt::Pointer for Guard<T, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Pointer::fmt(&**self, f)
    }
}

impl<T: PartialEq, H: Recycle<T>> PartialEq for Guard<T, H> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq, H: Recycle<T>> Eq for Guard<T, H> {}

impl<T: PartialOrd, H: Recycle<T>> PartialOrd for Guard<T, H> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl<T: Ord, H: Recycle<T>> Ord for Guard<T, H> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}
