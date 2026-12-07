//! `ConcurrentMap<BoxedSlice<NonNull>, i64>`: byte-string keys without `0x00` bytes.
//!
//! Keys containing `0x00` are rejected with `ARCTIC_STATUS_INVALID_KEY` /
//! `ARCTIC_SCAN_STATUS_INVALID_KEY`. Scans return keys in plain lexicographic
//! byte order (`memcmp`, with shorter keys first on ties).

use core::ops::ControlFlow;

use arctic::ConcurrentMap;
use arctic::concurrent::EntryIter;
use arctic::concurrent::map::Update;
use arctic::concurrent::map::Upsert;
use arctic::key::BoxedSlice;
use arctic::key::NonNull;
use arctic::key::Slice;

use crate::ArcticBound;
use crate::ArcticOrder;
use crate::ArcticScanStatus;
use crate::ArcticStatus;
use crate::slice;
use crate::slice_mut;
use crate::write;

/// cbindgen:ignore
type Key = BoxedSlice<NonNull>;
/// cbindgen:ignore
type Map = ConcurrentMap<Key, i64>;

/// Opaque handle to a concurrent map from byte strings (without `0x00`) to `int64_t`.
pub struct ArcticBytesMap(Map);

/// Caller-owned buffers for `arctic_bytes_range` and `arctic_bytes_prefix`.
///
/// Keys are written back-to-back into `key_buf`; entry `i` occupies
/// `key_lens[i]` bytes starting right after entry `i - 1`.
#[repr(C)]
pub struct ArcticBytesBatch {
    /// Output: concatenated key bytes, `key_buf_cap` capacity.
    pub key_buf: *mut u8,
    /// Input: capacity of `key_buf`, in bytes.
    pub key_buf_cap: usize,
    /// Output: number of bytes written to `key_buf`. On
    /// `ARCTIC_SCAN_STATUS_BUFFER_TOO_SMALL`, the size required for the next key.
    pub key_buf_len: usize,
    /// Output: length of each key, `cap` capacity.
    pub key_lens: *mut usize,
    /// Output: values, `cap` capacity.
    pub values: *mut i64,
    /// Input: capacity of `key_lens` and `values`, in entries.
    pub cap: usize,
    /// Output: number of entries written.
    pub len: usize,
}

/// Validate a raw key, returning `$invalid` from the enclosing function on failure.
macro_rules! key {
    ($ptr:expr, $len:expr, $invalid:expr) => {
        match Slice::<NonNull>::new(unsafe { slice($ptr, $len) }) {
            Ok(key) => key,
            Err(_) => return $invalid,
        }
    };
}

/// Construct an empty map. Free with `arctic_bytes_free`.
#[unsafe(no_mangle)]
pub extern "C" fn arctic_bytes_new() -> *mut ArcticBytesMap {
    Box::into_raw(Box::new(ArcticBytesMap(Map::new())))
}

/// Free a map. No-op if `map` is null.
///
/// # Safety
///
/// `map` must be null or returned by `arctic_bytes_new`, and must not be used
/// concurrently or afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_free(map: *mut ArcticBytesMap) {
    if !map.is_null() {
        drop(unsafe { Box::from_raw(map) });
    }
}

/// Look up `key`. Returns `ARCTIC_STATUS_OK` and writes its value to
/// `out_value` if present, or `ARCTIC_STATUS_NOT_FOUND`.
///
/// # Safety
///
/// `map` must be a live handle. `key` must be valid for reads of `key_len` bytes
/// (or null if `key_len == 0`). `out_value` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_get(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    out_value: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
    match map.get(key) {
        None => ArcticStatus::NotFound,
        Some(value) => {
            unsafe { write(out_value, *value) };
            ArcticStatus::Ok
        }
    }
}

/// Insert `key -> value` only if `key` is absent. Returns `ARCTIC_STATUS_OK` if
/// inserted, or `ARCTIC_STATUS_EXISTS` and writes the existing value to
/// `out_existing`. The key bytes are copied.
///
/// # Safety
///
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_insert(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    value: i64,
    out_existing: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
    match map.insert(key, value) {
        Ok(_) => ArcticStatus::Ok,
        Err((existing, _)) => {
            unsafe { write(out_existing, *existing) };
            ArcticStatus::Exists
        }
    }
}

/// Unconditionally associate `key` with `value`. Returns `ARCTIC_STATUS_OK` if
/// newly inserted, or `ARCTIC_STATUS_EXISTS` and writes the replaced value to
/// `out_old`. The key bytes are copied.
///
/// # Safety
///
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_upsert(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    value: i64,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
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
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_update(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    value: i64,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
    match map.update(key, value) {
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
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_compare_and_swap(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    expected: i64,
    desired: i64,
    out_actual: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
    match map.update_with(key, None, |old, _| {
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
/// The key bytes are copied if inserted.
///
/// # Safety
///
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_fetch_add(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    delta: i64,
    out_new: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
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
/// As `arctic_bytes_get`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_remove(
    map: *const ArcticBytesMap,
    key: *const u8,
    key_len: usize,
    out_old: *mut i64,
) -> ArcticStatus {
    let map = unsafe { &(*map).0 };
    let key = key!(key, key_len, ArcticStatus::InvalidKey);
    match map.remove(key) {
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
/// `map` must be a live handle. `lo` and `hi` must be valid for reads of
/// `lo_len` and `hi_len` bytes respectively (or null if the length is zero).
/// `batch` must be valid, with each buffer valid for writes of its capacity
/// (or null if the capacity is zero).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_range(
    map: *const ArcticBytesMap,
    lo: *const u8,
    lo_len: usize,
    lo_bound: ArcticBound,
    hi: *const u8,
    hi_len: usize,
    hi_bound: ArcticBound,
    order: ArcticOrder,
    batch: *mut ArcticBytesBatch,
) -> ArcticScanStatus {
    let map = unsafe { &(*map).0 };
    let batch = unsafe { &mut *batch };
    batch.len = 0;
    batch.key_buf_len = 0;

    let lo = match lo_bound {
        ArcticBound::Unbounded => None,
        _ => Some(key!(lo, lo_len, ArcticScanStatus::InvalidKey)),
    };
    let hi = match hi_bound {
        ArcticBound::Unbounded => None,
        _ => Some(key!(hi, hi_len, ArcticScanStatus::InvalidKey)),
    };

    let mut sink = unsafe { Sink::new(batch) };
    // Arctic only supports inclusive bounds, so we scan inclusively and
    // skip the (at most one) key equal to an exclusive bound.
    sink.skip = [
        lo.filter(|_| lo_bound == ArcticBound::Excluded)
            .map(Slice::as_bytes),
        hi.filter(|_| hi_bound == ArcticBound::Excluded)
            .map(Slice::as_bytes),
    ];
    let order = order.into();

    // NOTE: bounds must be `&Slice<NonNull>` rather than `&[u8]`: the latter
    // converts to a *prefix* reader without the implicit null terminator, so
    // an inclusive upper bound `..=hi` would exclude `hi` itself.
    let status = match (lo, hi) {
        (None, None) => sink.drain(map.all().entries(order)),
        (Some(lo), None) => sink.drain(map.range(lo..).entries(order)),
        (None, Some(hi)) => sink.drain(map.range(..=hi).entries(order)),
        (Some(lo), Some(hi)) if lo > hi => ArcticScanStatus::Done,
        (Some(lo), Some(hi)) => sink.drain(map.range(lo..=hi).entries(order)),
    };

    sink.finish(batch);
    status
}

/// Scan entries whose keys start with `prefix` in `order`, filling `batch`.
///
/// If `resume` is true, the scan starts strictly after (when ascending) or
/// before (when descending) `resume_key`, which should be the last key returned
/// by the previous call with the same prefix and order.
///
/// # Safety
///
/// As `arctic_bytes_range`, for `prefix` and `resume_key`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn arctic_bytes_prefix(
    map: *const ArcticBytesMap,
    prefix: *const u8,
    prefix_len: usize,
    resume: bool,
    resume_key: *const u8,
    resume_key_len: usize,
    order: ArcticOrder,
    batch: *mut ArcticBytesBatch,
) -> ArcticScanStatus {
    let map = unsafe { &(*map).0 };
    let batch = unsafe { &mut *batch };
    batch.len = 0;
    batch.key_buf_len = 0;

    // Validated as a key, but passed to `ConcurrentMap::prefix` as raw bytes:
    // a `&Slice` would be read as a complete key (with the implicit terminator).
    let prefix = key!(prefix, prefix_len, ArcticScanStatus::InvalidKey).as_bytes();
    let resume_key = match resume {
        false => None,
        true => Some(key!(
            resume_key,
            resume_key_len,
            ArcticScanStatus::InvalidKey
        )),
    };

    let mut sink = unsafe { Sink::new(batch) };
    let status = match resume_key {
        None => sink.drain(map.prefix(prefix).entries(order.into())),
        Some(resume) if !resume.as_bytes().starts_with(prefix) => ArcticScanStatus::Done,
        Some(resume) => {
            // The prefix subtree is a contiguous key range, so resuming is a
            // range scan from the resume key that stops at the first key
            // outside the prefix.
            sink.skip = [Some(resume.as_bytes()), None];
            sink.prefix = Some(prefix);
            match order {
                ArcticOrder::Ascend => sink.drain(map.range(resume..).entries(order.into())),
                ArcticOrder::Descend => sink.drain(map.range(..=resume).entries(order.into())),
            }
        }
    };

    sink.finish(batch);
    status
}

struct Sink<'a> {
    key_buf: &'a mut [u8],
    key_buf_len: usize,
    key_lens: &'a mut [usize],
    values: &'a mut [i64],
    len: usize,
    /// Keys to skip (for exclusive bounds).
    skip: [Option<&'a [u8]>; 2],
    /// Stop at the first key not starting with this prefix.
    prefix: Option<&'a [u8]>,
}

impl<'a> Sink<'a> {
    /// # Safety
    ///
    /// `batch` buffers must be valid for writes of their capacities, for `'a`.
    unsafe fn new(batch: &ArcticBytesBatch) -> Self {
        unsafe {
            Sink {
                key_buf: slice_mut(batch.key_buf, batch.key_buf_cap),
                key_buf_len: 0,
                key_lens: slice_mut(batch.key_lens, batch.cap),
                values: slice_mut(batch.values, batch.cap),
                len: 0,
                skip: [None, None],
                prefix: None,
            }
        }
    }

    fn drain<'k, R>(&mut self, iter: EntryIter<'_, 'k, Key, i64, R>) -> ArcticScanStatus
    where
        R: arctic::Range<<Key as arctic::Key>::Read<'k>>,
    {
        let flow = iter.try_fold((), |(), (key, value)| self.push(key.as_bytes(), *value));
        match flow {
            ControlFlow::Continue(()) => ArcticScanStatus::Done,
            ControlFlow::Break(status) => status,
        }
    }

    #[inline]
    fn push(&mut self, key: &[u8], value: i64) -> ControlFlow<ArcticScanStatus> {
        if self.skip.contains(&Some(key)) {
            return ControlFlow::Continue(());
        }

        if let Some(prefix) = self.prefix
            && !key.starts_with(prefix)
        {
            return ControlFlow::Break(ArcticScanStatus::Done);
        }

        if self.len == self.values.len() {
            return ControlFlow::Break(ArcticScanStatus::More);
        }

        let end = self.key_buf_len + key.len();
        if end > self.key_buf.len() {
            if self.len == 0 {
                self.key_buf_len = key.len();
                return ControlFlow::Break(ArcticScanStatus::BufferTooSmall);
            }
            return ControlFlow::Break(ArcticScanStatus::More);
        }

        self.key_buf[self.key_buf_len..end].copy_from_slice(key);
        self.key_buf_len = end;
        self.key_lens[self.len] = key.len();
        self.values[self.len] = value;
        self.len += 1;
        ControlFlow::Continue(())
    }

    fn finish(self, batch: &mut ArcticBytesBatch) {
        batch.key_buf_len = self.key_buf_len;
        batch.len = self.len;
    }
}
