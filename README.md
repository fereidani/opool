# Opool: Fast lock-free concurrent and local object pool

[![Crates.io][crates-badge]][crates-url]
[![Documentation][doc-badge]][doc-url]
[![MIT licensed][mit-badge]][mit-url]

[crates-badge]: https://img.shields.io/crates/v/opool.svg?style=for-the-badge
[crates-url]: https://crates.io/crates/opool
[mit-badge]: https://img.shields.io/badge/license-MIT-blue.svg?style=for-the-badge
[mit-url]: https://github.com/fereidani/opool/blob/main/LICENSE
[doc-badge]: https://img.shields.io/docsrs/opool?style=for-the-badge
[doc-url]: https://docs.rs/opool

Opool is a high-performance Rust library that offers concurrent, local, and static object pools. It manages the lifecycle of your objects and reuses them to minimize allocation overhead. Opool supports `no_std` with `alloc` available.

## Why Use Opool

- Performance: the [`PoolAllocator`] trait is statically dispatched, so allocation, reset, and validation are inlined into the pool's fast paths.
- Lock-free design: [`Pool`] and [`ShardedPool`] use lock-free queues and [`LocalPool`] needs no synchronization at all. None of them takes a lock.
- `no_std` support: only `alloc` is required. Disable the default `std` feature to build on bare-metal targets.
- Automatic cleanup: guards return objects to their pool when dropped. The pool validates each returned object with [`PoolAllocator::is_valid`] and cleans it with [`PoolAllocator::reset`] before reusing it.
- Static pools: [`static_pool!`] declares pools reachable from anywhere by name. Their guards carry no pointer to the pool and have a `'static` lifetime.

## Structures

- **[`PoolAllocator`]**: creates, resets, and validates objects. Closures, function pointers, and [`DefaultAllocator`] implement it too.
- **[`Pool`]**: a lock-free pool that can be shared between threads.
- **[`ShardedPool`]**: a lock-free pool split into per-thread shards, for pools that many threads use at once. Needs the `std` feature.
- **[`LocalPool`]**: a single threaded pool without synchronization. It reuses the most recently returned object first, which keeps hot objects in cache.
- **[`static_pool!`]**: declares a process-wide [`Pool`] or a per-thread [`LocalPool`] behind a zero-sized name. Add `#[thread_cache(N)]` to a static [`Pool`] to give each thread a cache of `N` objects in front of the shared queue.
- **[`Guard`]**: the smart pointer returned by every pool. [`RefGuard`], [`RcGuard`], [`ShardedRefGuard`], [`ShardedRcGuard`], [`RefLocalGuard`], [`RcLocalGuard`], [`StaticGuard`], and [`ThreadLocalGuard`] are aliases for its variants.

## Usage

Implement [`PoolAllocator`] for your object type, or pass a closure:

```rust
use opool::{Guard, LocalPool, Pool, PoolAllocator, static_pool};

const BUF_SIZE: usize = 8 * 1024;

pub struct BufAllocator;

impl PoolAllocator for BufAllocator {
    type Item = Vec<u8>;

    fn allocate(&self) -> Vec<u8> {
        Vec::with_capacity(BUF_SIZE)
    }

    /// Optional: cleans an object before it is stored for reuse.
    fn reset(&self, obj: &mut Vec<u8>) {
        obj.clear();
    }

    /// Optional: rejects objects that should not be reused.
    fn is_valid(&self, obj: &Vec<u8>) -> bool {
        obj.capacity() == BUF_SIZE
    }
}

// A pool owned by a variable.
let pool = Pool::new(64, BufAllocator);
let mut buf = pool.get();
buf.extend_from_slice(b"hello");
drop(buf); // validated, reset, and stored for reuse

// Closures are allocators too.
let numbers = LocalPool::new(16, || Vec::<u32>::with_capacity(32));
let detached: Vec<u32> = Guard::into_inner(numbers.get()); // never returned

// Pools reachable from anywhere by name.
static_pool! {
    #[thread_cache(8)]
    pub static BUFFERS: Pool<BufAllocator> = Pool::new(64, BufAllocator);
    pub static SCRATCH: LocalPool<BufAllocator> =
        const { LocalPool::new_const(16, BufAllocator) };
}

let shared = BUFFERS.get(); // may move to other threads; cached per thread
let local = SCRATCH.get(); // stays on this thread, no synchronization
assert_eq!(size_of_val(&shared), size_of::<Vec<u8>>());
```

Pools store up to `capacity` objects; objects beyond that are allocated on demand and dropped on return. A capacity of zero disables pooling. Use `get_rc` on a pool wrapped in [`Arc`](alloc::sync::Arc) or [`Rc`](alloc::rc::Rc) for guards that keep the pool alive instead of borrowing it.

## Choosing a pool

| Pool | Shared between threads | Best for |
| --- | --- | --- |
| [`LocalPool`] | No | One thread; the fastest pool |
| [`Pool`] | Yes | Few threads, or `no_std` |
| [`ShardedPool`] | Yes | Many threads using one pool at the same time |
| [`static_pool!`] with `LocalPool` | No, one pool per thread | Per-thread pools reachable by name |
| [`static_pool!`] with `Pool` and `#[thread_cache(N)]` | Yes | Process-wide pools that many threads use |

[`Pool`] keeps every object in one queue. When several threads get and return objects at the same time, they all update the same queue and slow each other down. [`ShardedPool`] splits its capacity into shards, one per CPU by default, and gives every thread a home shard:

- `get` takes an object from the home shard. If the home shard is empty, it searches the other shards, and allocates only when every shard is empty.
- Dropping a guard stores the object in the home shard, or drops it if the home shard is full.

Threads therefore touch only their own shard most of the time, and objects returned by one thread are still found by the others. The trade-off is that one thread can keep at most `capacity / shard_count` objects stored, and [`ShardedPool::len`] adds up the shards one by one. Use [`ShardedPool::with_shards`] to choose the shard count.

```rust
# #[cfg(feature = "std")]
# fn main() {
use std::thread;

use opool::ShardedPool;

let pool = ShardedPool::new(1024, || Vec::<u8>::with_capacity(4096));
thread::scope(|scope| {
    for _ in 0..8 {
        scope.spawn(|| {
            for _ in 0..100 {
                let mut buf = pool.get();
                buf.extend_from_slice(b"request");
                buf.clear();
            }
        });
    }
});
assert!(pool.len() <= pool.capacity());
# }
# #[cfg(not(feature = "std"))]
# fn main() {}
```

Get and drop time with 8 threads sharing one pool, on an 8-core AMD EPYC-Rome. The shard count was 8 for every row.

| Pool | 1 thread | 8 threads, 8192 operations in total |
| --- | --- | --- |
| [`Pool`] | 19.5 ns | 4.29 ms |
| [`ShardedPool`] | 17.2 ns | 0.105 ms |
| [`static_pool!`] with `#[thread_cache(32)]` | 5.6 ns | 0.086 ms |

Run `cargo bench` to measure on your own hardware.

## Installation

Add this to your `Cargo.toml`:

```toml
[dependencies]
opool = "0.3"
```

For `no_std` targets, disable the default features:

```toml
[dependencies]
opool = { version = "0.3", default-features = false }
```

## Contributing

Before contributing, please read my [contribution rules](https://github.com/fereidani/contribution-rules).

## License

Opool is licensed under the MIT license. Please see the `LICENSE` file for more details.
