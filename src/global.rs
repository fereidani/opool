use alloc::boxed::Box;
use core::{
    fmt,
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

use crate::{Guard, LocalPool, Pool, PoolAllocator, Recycle};

/// The item type of the pool named by a [`StaticPool`].
type StaticItem<S> = <<S as StaticPool>::Allocator as PoolAllocator>::Item;

/// The item type of the pool named by a [`ThreadLocalPool`].
type LocalItem<S> = <<S as ThreadLocalPool>::Allocator as PoolAllocator>::Item;

/// A pointer-free guard over an object of the process-wide pool `S`.
pub type StaticGuard<S> = Guard<StaticItem<S>, StaticHandle<S>>;

/// A pointer-free guard, neither `Send` nor `Sync`, over an object of the
/// per-thread pool `S`.
pub type ThreadLocalGuard<S> = Guard<LocalItem<S>, LocalHandle<S>>;

/// A type, usually declared with [`static_pool!`](crate::static_pool), that
/// names a process-wide [`Pool`].
pub trait StaticPool: 'static {
    /// The allocator of the pool.
    type Allocator: PoolAllocator;

    /// Returns the pool, initializing it on first use.
    fn pool() -> &'static Pool<Self::Allocator>;
}

/// A type, usually declared with [`static_pool!`](crate::static_pool), that
/// names a per-thread [`LocalPool`].
pub trait ThreadLocalPool: 'static {
    /// The allocator of the pool.
    type Allocator: PoolAllocator;

    /// Runs `f` with the pool of the current thread.
    ///
    /// Returns `None` if the pool is no longer reachable, which happens when
    /// it was already destroyed during thread exit.
    fn with<R, F>(f: F) -> Option<R>
    where
        F: FnOnce(&LocalPool<Self::Allocator>) -> R;

    /// Builds a pool from the declared initializer, to allocate an object
    /// when [`Self::with`] cannot reach the pool.
    fn new_pool() -> LocalPool<Self::Allocator>;
}

/// The zero-sized handle of a [`StaticGuard`].
pub struct StaticHandle<S>(PhantomData<fn() -> S>);

impl<S: StaticPool> StaticHandle<S> {
    /// Gets a stored object, or allocates one if the pool is empty.
    #[inline]
    #[must_use]
    pub fn get() -> StaticGuard<S> {
        Guard::new(S::pool().take(), Self(PhantomData))
    }

    /// Gets a stored object, or `None` if the pool is empty.
    #[inline]
    #[must_use]
    pub fn try_get() -> Option<StaticGuard<S>> {
        S::pool()
            .try_take()
            .map(|obj| Guard::new(obj, Self(PhantomData)))
    }

    /// Returns the number of stored objects ready to be reused.
    #[inline]
    #[must_use]
    pub fn len() -> usize {
        S::pool().len()
    }

    /// Returns the maximum number of objects the pool stores.
    #[inline]
    #[must_use]
    pub fn capacity() -> usize {
        S::pool().capacity()
    }
}

impl<S: StaticPool> Recycle<StaticItem<S>> for StaticHandle<S> {
    #[inline(always)]
    fn recycle(&self, obj: StaticItem<S>) {
        S::pool().put(obj);
    }
}

impl<S> fmt::Debug for StaticHandle<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StaticHandle")
    }
}

/// The zero-sized handle of a [`ThreadLocalGuard`].
pub struct LocalHandle<S>(ThreadBound<S>);

// `*const ()` pins the handle, and so the guard, to the pool's thread.
type ThreadBound<S> = PhantomData<(fn() -> S, *const ())>;

impl<S: ThreadLocalPool> LocalHandle<S> {
    /// Gets a stored object, or allocates one if the pool is empty or no
    /// longer reachable.
    #[inline]
    #[must_use]
    pub fn get() -> ThreadLocalGuard<S> {
        let obj =
            S::with(LocalPool::take).unwrap_or_else(|| S::new_pool().take());
        Guard::new(obj, Self(PhantomData))
    }

    /// Gets a stored object, or `None` if the pool is empty or no longer
    /// reachable.
    #[inline]
    #[must_use]
    pub fn try_get() -> Option<ThreadLocalGuard<S>> {
        S::with(LocalPool::try_take)
            .flatten()
            .map(|obj| Guard::new(obj, Self(PhantomData)))
    }

    /// Returns the number of stored objects ready to be reused, or 0 if the
    /// pool is no longer reachable.
    #[inline]
    #[must_use]
    pub fn len() -> usize {
        S::with(LocalPool::len).unwrap_or(0)
    }

    /// Returns the maximum number of objects the pool stores, or 0 if the
    /// pool is no longer reachable.
    #[inline]
    #[must_use]
    pub fn capacity() -> usize {
        S::with(LocalPool::capacity).unwrap_or(0)
    }
}

impl<S: ThreadLocalPool> Recycle<LocalItem<S>> for LocalHandle<S> {
    #[inline(always)]
    fn recycle(&self, obj: LocalItem<S>) {
        // When the pool is unreachable the closure, and `obj` with it, is
        // dropped without being called.
        let _ = S::with(move |pool| pool.put(obj));
    }
}

impl<S> fmt::Debug for LocalHandle<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalHandle")
    }
}

/// A lazily initialized, lock-free slot for a [`Pool`] stored in a `static`.
///
/// [`Pool`] cannot be built in a const context because its storage is heap
/// allocated, so this cell builds the pool on first access and keeps it for
/// the rest of the program. Initialization never blocks: if several threads
/// race, each builds a pool, one wins, and the others drop theirs, so the
/// initializer may run more than once.
pub struct LazyPool<P: PoolAllocator> {
    ptr: AtomicPtr<Pool<P>>,
    // Gives the cell the auto traits of the pool it owns.
    _owns: PhantomData<Pool<P>>,
}

impl<P: PoolAllocator> LazyPool<P> {
    /// Creates an empty cell.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ptr: AtomicPtr::new(ptr::null_mut()),
            _owns: PhantomData,
        }
    }

    /// Returns the pool, building it with `init` if it does not exist yet.
    ///
    /// Every call on the same cell should pass an equivalent `init`; only
    /// the first published pool is ever used.
    #[inline(always)]
    pub fn get_or_init<F>(&'static self, init: F) -> &'static Pool<P>
    where
        F: FnOnce() -> Pool<P>,
    {
        let current = self.ptr.load(Ordering::Acquire);
        if current.is_null() {
            return self.init_slow(init);
        }
        // SAFETY: a non-null pointer was published by `init_slow` from a
        // leaked `Box`, is never freed, and the acquire load synchronizes
        // with its release store.
        unsafe { &*current }
    }

    #[cold]
    #[inline(never)]
    fn init_slow<F>(&'static self, init: F) -> &'static Pool<P>
    where
        F: FnOnce() -> Pool<P>,
    {
        let fresh = Box::into_raw(Box::new(init()));
        match self.ptr.compare_exchange(
            ptr::null_mut(),
            fresh,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            // SAFETY: `fresh` is now published and is never freed.
            Ok(_) => unsafe { &*fresh },
            Err(winner) => {
                // SAFETY: `fresh` lost the race and was never shared, so this
                // thread still owns it. `winner` was published by another
                // thread and is never freed.
                unsafe {
                    drop(Box::from_raw(fresh));
                    &*winner
                }
            }
        }
    }
}

impl<P: PoolAllocator> Default for LazyPool<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: PoolAllocator> fmt::Debug for LazyPool<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let initialized = !self.ptr.load(Ordering::Acquire).is_null();
        f.debug_struct("LazyPool")
            .field("initialized", &initialized)
            .finish()
    }
}

/// Declares object pools reachable from anywhere by name.
///
/// Each declaration creates a zero-sized marker type with the given name.
/// Its methods `get`, `try_get`, `len`, `is_empty`, and `capacity` work like
/// those of the pool, and its guards store no pointer to the pool. The
/// declared type picks the storage:
///
/// - `Pool<A>`: one lock-free pool for the whole process, built on first use.
///   Guards are [`StaticGuard`]s and may move between threads.
/// - `LocalPool<A>`: one pool per thread in a `std::thread_local!`, so the
///   calling crate needs `std`. Guards are [`ThreadLocalGuard`]s and stay on
///   their thread. Write the initializer as `const { ... }` with
///   [`LocalPool::new_const`] for the cheapest access; any other expression is
///   evaluated on each thread's first use.
///
/// ```
/// use opool::{DefaultAllocator, LocalPool, Pool, static_pool};
///
/// type Buffers = DefaultAllocator<Vec<u8>>;
///
/// static_pool! {
///     /// Buffers shared by every thread.
///     pub static SHARED: Pool<Buffers> = Pool::new(64, Buffers::new());
///     /// Buffers private to each thread.
///     pub static LOCAL: LocalPool<Buffers> =
///         const { LocalPool::new_const(64, Buffers::new()) };
/// }
///
/// let mut buf = SHARED.get();
/// buf.extend_from_slice(b"hello");
/// assert_eq!(size_of_val(&buf), size_of::<Vec<u8>>());
/// drop(LOCAL.get());
/// assert_eq!(LOCAL.len(), 1);
/// ```
///
/// Guards of a `LocalPool` cannot leave their thread:
///
/// ```compile_fail
/// # use opool::{static_pool, DefaultAllocator as D, LocalPool};
/// static_pool! {
///     static N: LocalPool<D<u32>> = LocalPool::new(4, D::new());
/// }
/// let guard = N.get();
/// std::thread::spawn(move || drop(guard));
/// ```
#[macro_export]
macro_rules! static_pool {
    () => {};

    // Collect attributes before dispatching on the declared type.
    (@scan [$($attrs:tt)*] #[$attr:meta] $($rest:tt)*) => {
        $crate::static_pool!(@scan [$($attrs)* #[$attr]] $($rest)*);
    };
    (@scan [$($attrs:tt)*] $($rest:tt)*) => {
        $crate::static_pool!(@item [$($attrs)*] [] $($rest)*);
    };

    (
        @item [$($attrs:tt)*] []
        $vis:vis static $name:ident : Pool<$alloc:ty> = $init:expr;
        $($rest:tt)*
    ) => {
        $crate::__static_pool_marker!(
            $($attrs)* $vis $name, StaticHandle, StaticGuard
        );

        impl $crate::StaticPool for $name {
            type Allocator = $alloc;

            #[inline(always)]
            fn pool() -> &'static $crate::Pool<$alloc> {
                static POOL: $crate::LazyPool<$alloc> =
                    $crate::LazyPool::new();
                POOL.get_or_init(|| $init)
            }
        }

        $crate::static_pool!($($rest)*);
    };

    (
        @item [$($attrs:tt)*] []
        $vis:vis static $name:ident : LocalPool<$alloc:ty> =
            const $init:block;
        $($rest:tt)*
    ) => {
        $crate::__static_pool_marker!(
            $($attrs)* $vis $name, LocalHandle, ThreadLocalGuard
        );

        impl $crate::ThreadLocalPool for $name {
            type Allocator = $alloc;

            #[inline(always)]
            fn with<R, F>(f: F) -> ::core::option::Option<R>
            where
                F: ::core::ops::FnOnce(&$crate::LocalPool<$alloc>) -> R,
            {
                ::std::thread_local! {
                    static POOL: $crate::LocalPool<$alloc> = const $init;
                }
                POOL.try_with(f).ok()
            }

            fn new_pool() -> $crate::LocalPool<$alloc> {
                $init
            }
        }

        $crate::static_pool!($($rest)*);
    };

    (
        @item [$($attrs:tt)*] []
        $vis:vis static $name:ident : LocalPool<$alloc:ty> = $init:expr;
        $($rest:tt)*
    ) => {
        $crate::__static_pool_marker!(
            $($attrs)* $vis $name, LocalHandle, ThreadLocalGuard
        );

        impl $crate::ThreadLocalPool for $name {
            type Allocator = $alloc;

            #[inline(always)]
            fn with<R, F>(f: F) -> ::core::option::Option<R>
            where
                F: ::core::ops::FnOnce(&$crate::LocalPool<$alloc>) -> R,
            {
                ::std::thread_local! {
                    static POOL: $crate::LocalPool<$alloc> = $init;
                }
                POOL.try_with(f).ok()
            }

            fn new_pool() -> $crate::LocalPool<$alloc> {
                $init
            }
        }

        $crate::static_pool!($($rest)*);
    };

    (@item $($rest:tt)*) => {
        ::core::compile_error!(
            "expected `static NAME: Pool<A> = ...;` or \
             `static NAME: LocalPool<A> = ...;`"
        );
    };

    ($($items:tt)+) => {
        $crate::static_pool!(@scan [] $($items)+);
    };
}

/// Emits the marker type of a [`static_pool!`](crate::static_pool)
/// declaration and its convenience methods.
#[doc(hidden)]
#[macro_export]
macro_rules! __static_pool_marker {
    (
        $(#[$attr:meta])* $vis:vis $name:ident, $handle:ident, $guard:ident
    ) => {
        $(#[$attr])*
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        $vis struct $name;

        #[allow(dead_code)]
        impl $name {
            /// Gets a stored object, or allocates one if the pool is empty.
            #[inline(always)]
            #[must_use]
            $vis fn get(self) -> $crate::$guard<Self> {
                $crate::$handle::<Self>::get()
            }

            /// Gets a stored object, or `None` if the pool is empty.
            #[inline(always)]
            #[must_use]
            $vis fn try_get(
                self,
            ) -> ::core::option::Option<$crate::$guard<Self>> {
                $crate::$handle::<Self>::try_get()
            }

            /// Returns the number of stored objects ready to be reused.
            #[inline]
            #[must_use]
            $vis fn len(self) -> usize {
                $crate::$handle::<Self>::len()
            }

            /// Returns `true` if no stored object is ready to be reused.
            #[inline]
            #[must_use]
            $vis fn is_empty(self) -> bool {
                self.len() == 0
            }

            /// Returns the maximum number of objects the pool stores.
            #[inline]
            #[must_use]
            $vis fn capacity(self) -> usize {
                $crate::$handle::<Self>::capacity()
            }
        }
    };
}
