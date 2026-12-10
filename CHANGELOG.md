# Changelog

## 0.3.0

This release breaks the public API. See "Migrating" below.

### Fixed

- `Pool` was `Send` even when its allocator was not, which allowed data races
  in safe code. `Pool` now has the auto traits of its allocator and objects.
- Dropping a `LocalPool` guard held an exclusive borrow of the storage while
  `PoolAllocator::is_valid` ran. An allocator or object destructor that used
  the pool again caused undefined behavior. Allocator hooks and destructors
  may now use the pool again.
- `Pool::new(0, ..)` panicked. A capacity of zero now disables pooling.
- The crate did not build on `no_std` targets because `crossbeam-queue` was
  used with its `std` feature.
- `LocalPool` could store more objects than its capacity, because it used the
  capacity of its internal queue, which may be larger than requested.

### Added

- `static_pool!` declares pools reachable from anywhere by name. Their guards
  store no pointer to the pool. A `Pool` declaration creates one lock-free
  pool for the process; a `LocalPool` declaration creates one pool per thread.
- `#[thread_cache(N)]` on a static `Pool` adds a per-thread cache in front of
  the shared queue, which removes most contention between threads.
- `ShardedPool`, a lock-free pool split into per-thread shards, for pools
  that many threads use at the same time. With 8 threads it is about 40
  times faster than `Pool`. Needs the `std` feature.
- `Guard`, a single generic guard type, and the `Recycle` trait for custom
  pools.
- Closures, function pointers, and `DefaultAllocator` implement
  `PoolAllocator`.
- `LocalPool::new_const`, for `const` contexts such as `const` thread locals.
- `Pool::allocator`, `Pool::clear`, `LocalPool::allocator`, and
  `LocalPool::clear`.
- `AsMut` and `BorrowMut` for guards.
- A `std` feature, enabled by default.

### Changed

- `PoolAllocator` takes the item type as the associated type `Item`, so pools
  are `Pool<P>` and `LocalPool<P>` instead of `Pool<P, T>` and
  `LocalPool<P, T>`.
- `PoolAllocator::reset` runs when an object is returned to the pool, not
  when it is taken out. Stored objects are always clean, and invalid or
  excess objects are not reset.
- `RefGuard`, `RcGuard`, `RefLocalGuard`, and `RcLocalGuard` are aliases of
  `Guard`.
- `into_inner` is an associated function, `Guard::into_inner(guard)`, so it
  does not shadow methods of the pooled object.
- `get_rc` and `try_get_rc` take `&Arc<Self>` or `&Rc<Self>` instead of
  consuming the pointer.
- `LocalPool` is `Send` when its allocator and objects are. It is still not
  `Sync`.
- `LocalPool` hands out the most recently returned object first.
- `fmt::Pointer` for guards formats the pooled object, such as the address a
  `Box` points to, instead of the address of the guard's contents.
- The minimum supported Rust version is 1.85, and the crate uses the 2024
  edition.

### Migrating

- Replace `impl PoolAllocator<T> for A` with `impl PoolAllocator for A` and
  add `type Item = T;`.
- Replace `Pool<A, T>` and `LocalPool<A, T>` with `Pool<A>` and
  `LocalPool<A>`.
- Replace `guard.into_inner()` with `Guard::into_inner(guard)`.
- Replace `pool.clone().get_rc()` with `pool.get_rc()`.
- Code that relied on `reset` running before an object is handed out now gets
  objects that were reset when they were returned.
- `no_std` users set `default-features = false`.
