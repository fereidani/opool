#![no_std]
#![doc = include_str!("../README.md")]
#![warn(missing_docs, missing_debug_implementations)]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod allocator;
mod concurrent;
mod global;
mod guard;
mod local;
#[cfg(feature = "std")]
mod sharded;

pub use allocator::*;
pub use concurrent::*;
pub use global::*;
pub use guard::*;
pub use local::*;
#[cfg(feature = "std")]
pub use sharded::*;
