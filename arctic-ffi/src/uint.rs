//! `ConcurrentMap<u64, i64>`: integer keys (ordered as unsigned) to signed values.

use core::ops::ControlFlow;

use arctic::ConcurrentMap;
use arctic::concurrent::EntryIter;
use arctic::concurrent::map::Update;
use arctic::concurrent::map::Upsert;

use crate::ArcticBound;
use crate::ArcticOrder;
use crate::ArcticScanStatus;
use crate::ArcticStatus;
use crate::slice_mut;
use crate::write;

/// cbindgen:ignore
type Map = ConcurrentMap<u64, i64>;

/// Opaque handle to a concurrent map from `uint64_t` to `int64_t`.
///
/// Keys are ordered as unsigned integers in scans.
pub struct ArcticU64Map(Map);

/// Caller-owned output buffers for `arctic_u64_range`.
#[repr(C)]
pub struct ArcticU64Batch {
    /// Output: keys, `cap` capacity.
    pub keys: *mut u64,
    /// Output: values, `cap` capacity.
    pub values: *mut i64,
    /// Input: capacity of `keys` and `values`, in entries.
    pub cap: usize,
    /// Output: number of entries written.
    pub len: usize,
}

/// Construct an empty map. Free with `arctic_u64_free`.
#[unsafe(no_mangle)]
pub extern "C" fn arctic_u64_new() -> *mut ArcticU64Map {
    Box::into_raw(Box::new(ArcticU64Map(Map::new())))
}

/// Free a map. No-op if `map` is null.
///
/// # Safety
///
/// `map` must be null or returned by `arctic_u64_new`, and must not be used concurrently or afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_free(map: *mut ArcticU64Map) {
    if !map.is_null() {
        drop(unsafe { Box::from_raw(map) });
    }
}

/// Look up `key`. Returns `ARCTIC_STATUS_OK` and writes its value to
/// `out_value` if present, or `ARCTIC_STATUS_NOT_FOUND`.
///
/// # Safety
///
/// `map` must be a live handle. `out_value` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_get(
    map: *const ArcticU64Map,
    key: u64,
    out_value: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.get(&key) {
        None => ArcticStatus::NotFound,
        Some(value) => {
            unsafe { write(out_value, *value) };
            ArcticStatus::Ok
        }
    }
}

/// Insert `key -> value` only if `key` is absent. Returns `ARCTIC_STATUS_OK` if
/// inserted, or `ARCTIC_STATUS_EXISTS` and writes the existing value to `out_existing`.
///
/// # Safety
///
/// `map` must be a live handle. `out_existing` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_insert(
    map: *const ArcticU64Map,
    key: u64,
    value: i64,
    out_existing: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.insert(key, value) {
        Ok(_) => ArcticStatus::Ok,
        Err((existing, _)) => {
            unsafe { write(out_existing, *existing) };
            ArcticStatus::Exists
        }
    }
}

/// Unconditionally associate `key` with `value`. Returns `ARCTIC_STATUS_OK` if
/// newly inserted, or `ARCTIC_STATUS_EXISTS` and writes the replaced value to `out_old`.
///
/// # Safety
///
/// `map` must be a live handle. `out_old` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_upsert(
    map: *const ArcticU64Map,
    key: u64,
    value: i64,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.upsert(key, value).old() {
        None => ArcticStatus::Ok,
        Some(old) => {
            unsafe { write(out_old, *old) };
            ArcticStatus::Exists
        }
    }
}

/// Replace the value of `key` only if it is present. Returns `ARCTIC_STATUS_OK`
/// and writes the previous value to `out_old`, or `ARCTIC_STATUS_NOT_FOUND`.
///
/// # Safety
///
/// `map` must be a live handle. `out_old` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_update(
    map: *const ArcticU64Map,
    key: u64,
    value: i64,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.update(&key, value) {
        Err(_) => ArcticStatus::NotFound,
        Ok(updated) => {
            unsafe { write(out_old, *updated.old()) };
            ArcticStatus::Ok
        }
    }
}

/// Atomically replace the value of `key` with `desired` if it currently equals
/// `expected`. Returns `ARCTIC_STATUS_OK` if swapped, `ARCTIC_STATUS_NOT_FOUND`,
/// or `ARCTIC_STATUS_MISMATCH` and writes the current value to `out_actual`.
///
/// # Safety
///
/// `map` must be a live handle. `out_actual` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_compare_and_swap(
    map: *const ArcticU64Map,
    key: u64,
    expected: i64,
    desired: i64,
    out_actual: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.update_with(&key, None, |old, _| {
        if *old == expected {
            ControlFlow::Continue(desired)
        } else {
            ControlFlow::Break(())
        }
    }) {
        Update::Success(_) => ArcticStatus::Ok,
        Update::Absent { .. } => ArcticStatus::NotFound,
        Update::Break { old, .. } => {
            unsafe { write(out_actual, *old) };
            ArcticStatus::Mismatch
        }
    }
}

/// Atomically add `delta` (wrapping) to the value of `key`, treating an absent key
/// as 0. Returns `ARCTIC_STATUS_OK` and writes the new value to `out_new`.
///
/// # Safety
///
/// `map` must be a live handle. `out_new` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_fetch_add(
    map: *const ArcticU64Map,
    key: u64,
    delta: i64,
    out_new: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.upsert_with(key, None, |old, _| {
        ControlFlow::<(), _>::Continue(old.copied().unwrap_or(0).wrapping_add(delta))
    }) {
        Upsert::Success(upserted) => unsafe { write(out_new, *upserted.new()) },
        Upsert::Break { .. } => unreachable!(),
    }
    ArcticStatus::Ok
}

/// Remove `key`. Returns `ARCTIC_STATUS_OK` and writes its value to `out_old`,
/// or `ARCTIC_STATUS_NOT_FOUND`.
///
/// # Safety
///
/// `map` must be a live handle. `out_old` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_remove(
    map: *const ArcticU64Map,
    key: u64,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    match map.remove(&key) {
        None => ArcticStatus::NotFound,
        Some(old) => {
            unsafe { write(out_old, *old) };
            ArcticStatus::Ok
        }
    }
}

/// Scan entries with keys between `lo` and `hi` in `order`, filling `batch`.
///
/// To continue after `ARCTIC_SCAN_STATUS_MORE`, call again with the last returned
/// key as an `ARCTIC_BOUND_EXCLUDED` bound (`lo` when ascending, `hi` when descending).
///
/// # Safety
///
/// `map` must be a live handle. `batch` must be valid, with `keys` and `values`
/// each valid for writes of `cap` entries (or null if `cap == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_u64_range(
    map: *const ArcticU64Map,
    lo: u64,
    lo_bound: ArcticBound,
    hi: u64,
    hi_bound: ArcticBound,
    order: ArcticOrder,
    batch: *mut ArcticU64Batch,
) -> ArcticScanStatus {
    let map = unsafe { &(*map).0 };
    let batch = unsafe { &mut *batch };
    batch.len = 0;

    // Normalize exclusive bounds to inclusive ones; overflow means the range is empty.
    let lo = match lo_bound {
        ArcticBound::Unbounded => None,
        ArcticBound::Included => Some(lo),
        ArcticBound::Excluded => match lo.checked_add(1) {
            Some(lo) => Some(lo),
            None => return ArcticScanStatus::Done,
        },
    };
    let hi = match hi_bound {
        ArcticBound::Unbounded => None,
        ArcticBound::Included => Some(hi),
        ArcticBound::Excluded => match hi.checked_sub(1) {
            Some(hi) => Some(hi),
            None => return ArcticScanStatus::Done,
        },
    };

    let mut sink = Sink {
        keys: unsafe { slice_mut(batch.keys, batch.cap) },
        values: unsafe { slice_mut(batch.values, batch.cap) },
        len: 0,
    };
    let order = order.into();

    let status = match (lo, hi) {
        (None, None) => sink.drain(map.all().entries(order)),
        (Some(lo), None) => sink.drain(map.range(lo..).entries(order)),
        (None, Some(hi)) => sink.drain(map.range(..=hi).entries(order)),
        (Some(lo), Some(hi)) if lo > hi => ArcticScanStatus::Done,
        (Some(lo), Some(hi)) => sink.drain(map.range(lo..=hi).entries(order)),
    };

    batch.len = sink.len;
    status
}

struct Sink<'a> {
    keys: &'a mut [u64],
    values: &'a mut [i64],
    len: usize,
}

impl Sink<'_> {
    fn drain<'k, R>(&mut self, iter: EntryIter<'_, 'k, u64, i64, R>) -> ArcticScanStatus
    where
        R: arctic::Range<<u64 as arctic::Key>::Read<'k>>,
    {
        let flow = iter.try_fold((), |(), (key, value)| {
            if self.len == self.keys.len() {
                return ControlFlow::Break(ArcticScanStatus::More);
            }
            self.keys[self.len] = key;
            self.values[self.len] = *value;
            self.len += 1;
            ControlFlow::Continue(())
        });

        match flow {
            ControlFlow::Continue(()) => ArcticScanStatus::Done,
            ControlFlow::Break(status) => status,
        }
    }
}
