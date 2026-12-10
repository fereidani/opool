use criterion::{Criterion, black_box, criterion_group, criterion_main};
use opool::{LocalPool, Pool, PoolAllocator, ShardedPool, static_pool};

struct Allocator;

const POOL_OBJECT_SIZE: usize = 1024 * 1024 * 1024;

impl PoolAllocator for Allocator {
    type Item = Vec<u8>;

    #[inline(always)]
    fn allocate(&self) -> Vec<u8> {
        Vec::with_capacity(POOL_OBJECT_SIZE)
    }

    #[inline(always)]
    fn reset(&self, obj: &mut Vec<u8>) {
        obj.clear();
    }

    #[inline(always)]
    fn is_valid(&self, obj: &Vec<u8>) -> bool {
        obj.capacity() == POOL_OBJECT_SIZE
    }
}

static_pool! {
    static STATIC_POOL: Pool<Allocator> = Pool::new(1024, Allocator);
    #[thread_cache(32)]
    static CACHED_POOL: Pool<Allocator> = Pool::new(1024, Allocator);
    static TLS_POOL: LocalPool<Allocator> =
        const { LocalPool::new_const(1024, Allocator) };
}

fn allocate(c: &mut Criterion) {
    c.bench_function("opool", |b| {
        let pool = Pool::new(1024, Allocator);
        b.iter(|| {
            let obj = black_box(pool.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("opool_sharded", |b| {
        let pool = ShardedPool::new(1024, Allocator);
        b.iter(|| {
            let obj = black_box(pool.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("opool_static", |b| {
        b.iter(|| {
            let obj = black_box(STATIC_POOL.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("opool_static_cached", |b| {
        b.iter(|| {
            let obj = black_box(CACHED_POOL.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("opool_thread_local", |b| {
        let pool = LocalPool::new(1024, Allocator);
        b.iter(|| {
            let obj = black_box(pool.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("opool_thread_local_static", |b| {
        b.iter(|| {
            let obj = black_box(TLS_POOL.get());
            black_box(obj.capacity())
        });
    });
    c.bench_function("system", |b| {
        b.iter(|| {
            let obj = black_box(Allocator.allocate());
            black_box(obj.capacity())
        });
    });
}

fn allocate_multi(c: &mut Criterion) {
    use rayon::prelude::*;
    c.bench_function("opool_multi", |b| {
        let pool = Pool::new(1024, Allocator);
        b.iter(|| {
            (0..8192).into_par_iter().for_each(|_i| {
                let obj = black_box(pool.get());
                black_box(obj.capacity());
            });
        });
    });
    c.bench_function("opool_sharded_multi", |b| {
        let pool = ShardedPool::new(1024, Allocator);
        b.iter(|| {
            (0..8192).into_par_iter().for_each(|_i| {
                let obj = black_box(pool.get());
                black_box(obj.capacity());
            });
        });
    });
    c.bench_function("opool_static_cached_multi", |b| {
        b.iter(|| {
            (0..8192).into_par_iter().for_each(|_i| {
                let obj = black_box(CACHED_POOL.get());
                black_box(obj.capacity());
            });
        });
    });
    c.bench_function("opool_thread_local_static_multi", |b| {
        b.iter(|| {
            (0..8192).into_par_iter().for_each(|_i| {
                let obj = black_box(TLS_POOL.get());
                black_box(obj.capacity());
            });
        });
    });
    c.bench_function("system_multi", |b| {
        b.iter(|| {
            (0..8192).into_par_iter().for_each(|_i| {
                let obj = black_box(Allocator.allocate());
                black_box(obj.capacity());
            });
        });
    });
}

criterion_group!(benches, allocate, allocate_multi);
criterion_main!(benches);
