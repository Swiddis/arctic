//! C ABI bindings for a few concrete instantiations of [`arctic::ConcurrentMap`].
//!
//! # Design
//!
//! Each map type is exposed through an opaque handle (`ArcticU64Map`,
//! `ArcticBytesMap`) and a set of `extern "C"` functions. Only plain-value
//! instantiations are supported for now: values are copied in and out, so no
//! safe memory reclamation state ever escapes a single FFI call.
//!
//! Scans are **batched** rather than exposed as iterator handles: each call
//! takes its own SMR guard, fills a caller-provided buffer, and drops the guard
//! before returning. The caller resumes a scan by passing the last key it saw
//! as an exclusive bound. Because of that:
//!
//! - No SMR guard (which is thread-local for the default seize backend) is
//!   ever held across calls, so every function except `*_free` can be
//!   called from any thread at any time.
//! - Scans are already non-linearizable in `arctic`; batching does not weaken
//!   that further in any meaningful way (each key is still observed at most once,
//!   in order).
//! - Each FFI crossing is amortized over a batch of entries.
//!
//! # Thread safety contract
//!
//! - `*_new` returns a handle that may be shared freely across threads.
//! - All functions other than `*_free` may be called concurrently on the same handle.
//! - `*_free` must not race with any other call on the same handle, and the
//!   handle must not be used afterwards.
//!
//! # Pointers
//!
//! Key pointers may be null when the corresponding length is zero.
//! Out-pointers (`out_*`) may be null if the caller does not need the result.
//! Panics abort the process (Rust's default for `extern "C"`).

mod bytes;
mod uint;

pub use bytes::*;
pub use uint::*;

/// Outcome of a point operation.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArcticStatus {
    /// The operation succeeded (`get`, `update`, `remove`: key was present;
    /// `insert`, `upsert`: key was newly inserted; `compare_and_swap`: value
    /// was swapped; `fetch_add`: always).
    Ok = 0,
    /// The key was not present (`get`, `update`, `remove`, `compare_and_swap`).
    NotFound = 1,
    /// The key was already present (`insert`: nothing was changed and the existing
    /// value was written to `out_existing`; `upsert`: the old value was replaced
    /// and written to `out_old`).
    Exists = 2,
    /// The current value did not equal `expected` (`compare_and_swap`); it was
    /// written to `out_actual`.
    Mismatch = 3,
    /// The key is not valid for this map (byte-string keys may not contain `0x00`).
    /// The map was not accessed.
    InvalidKey = 4,
}

/// Outcome of a batched scan.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArcticScanStatus {
    /// The scan is exhausted; the batch holds the final entries (possibly none).
    Done = 0,
    /// The batch is full and more entries remain. Resume with the last
    /// returned key as an exclusive bound.
    More = 1,
    /// The key buffer is too small to hold even the next key. Nothing was
    /// written; the batch's `key_buf_len` holds the required size.
    BufferTooSmall = 2,
    /// A bound, prefix, or resume key is not valid for this map
    /// (byte-string keys may not contain `0x00`). Nothing was written.
    InvalidKey = 3,
}

/// Kind of bound for range scans.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArcticBound {
    /// No bound; the key argument is ignored.
    Unbounded = 0,
    /// Bound includes the key.
    Included = 1,
    /// Bound excludes the key.
    Excluded = 2,
}

/// Key order for scans.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArcticOrder {
    /// Ascending key order.
    Ascend = 0,
    /// Descending key order.
    Descend = 1,
}

impl From<ArcticOrder> for arctic::Order {
    fn from(order: ArcticOrder) -> Self {
        match order {
            ArcticOrder::Ascend => arctic::Order::Ascend,
            ArcticOrder::Descend => arctic::Order::Descend,
        }
    }
}

/// Borrow `len` elements from `ptr`, allowing a null pointer when `len == 0`.
///
/// # Safety
///
/// If `len > 0`, `ptr` must be valid for reads of `len` elements for `'a`.
#[inline]
unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(ptr, len) }
    }
}

/// Mutably borrow `len` elements from `ptr`, allowing a null pointer when `len == 0`.
///
/// # Safety
///
/// If `len > 0`, `ptr` must be valid for writes of `len` elements for `'a`.
#[inline]
unsafe fn slice_mut<'a, T>(ptr: *mut T, len: usize) -> &'a mut [T] {
    if len == 0 {
        &mut []
    } else {
        unsafe { core::slice::from_raw_parts_mut(ptr, len) }
    }
}

/// Write `value` to `out` if it is non-null.
///
/// # Safety
///
/// If non-null, `out` must be valid for writes.
#[inline]
unsafe fn write<T>(out: *mut T, value: T) {
    if let Some(out) = unsafe { out.as_mut() } {
        *out = value;
    }
}
