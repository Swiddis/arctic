use std::collections::BTreeMap;
use std::ops::Bound;
use std::ptr;

use arctic_ffi::*;

struct Bytes(*mut ArcticBytesMap);

unsafe impl Send for Bytes {}
unsafe impl Sync for Bytes {}

impl Drop for Bytes {
    fn drop(&mut self) {
        unsafe { arctic_bytes_free(self.0) }
    }
}

impl Bytes {
    fn new() -> Self {
        Self(arctic_bytes_new())
    }

    fn raw(&self) -> *mut ArcticBytesMap {
        self.0
    }

    fn get(&self, key: &[u8]) -> Option<i64> {
        let mut out = 0;
        let status = unsafe { arctic_bytes_get(self.0, key.as_ptr(), key.len(), &mut out) };
        (status == ArcticStatus::Ok).then_some(out)
    }

    fn upsert(&self, key: &[u8], value: i64) -> Option<i64> {
        let mut out = 0;
        let status =
            unsafe { arctic_bytes_upsert(self.0, key.as_ptr(), key.len(), value, &mut out) };
        (status == ArcticStatus::Exists).then_some(out)
    }

    fn remove(&self, key: &[u8]) -> Option<i64> {
        let mut out = 0;
        let status = unsafe { arctic_bytes_remove(self.0, key.as_ptr(), key.len(), &mut out) };
        (status == ArcticStatus::Ok).then_some(out)
    }

    /// Drain a scan via repeated batched calls of size `cap`, resuming each time.
    fn range(
        &self,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        order: ArcticOrder,
        cap: usize,
    ) -> Vec<(Vec<u8>, i64)> {
        let mut out = Vec::new();
        let (mut lo, mut hi) = (owned(lo), owned(hi));
        loop {
            let (batch, status) = self.batch(cap, |batch| unsafe {
                let (lo_ptr, lo_len, lo_bound) = ffi_bound(&lo);
                let (hi_ptr, hi_len, hi_bound) = ffi_bound(&hi);
                arctic_bytes_range(
                    self.0, lo_ptr, lo_len, lo_bound, hi_ptr, hi_len, hi_bound, order, batch,
                )
            });
            out.extend_from_slice(&batch);
            match status {
                ArcticScanStatus::Done => return out,
                ArcticScanStatus::More => {
                    let last = batch.last().unwrap().0.clone();
                    match order {
                        ArcticOrder::Ascend => lo = Bound::Excluded(last),
                        ArcticOrder::Descend => hi = Bound::Excluded(last),
                    }
                }
                status => panic!("Unexpected {status:?}"),
            }
        }
    }

    fn prefix(&self, prefix: &[u8], order: ArcticOrder, cap: usize) -> Vec<(Vec<u8>, i64)> {
        let mut out = Vec::new();
        let mut resume: Option<Vec<u8>> = None;
        loop {
            let (batch, status) = self.batch(cap, |batch| unsafe {
                let (resume_ptr, resume_len) = resume
                    .as_ref()
                    .map_or((ptr::null(), 0), |key| (key.as_ptr(), key.len()));
                arctic_bytes_prefix(
                    self.0,
                    prefix.as_ptr(),
                    prefix.len(),
                    resume.is_some(),
                    resume_ptr,
                    resume_len,
                    order,
                    batch,
                )
            });
            out.extend_from_slice(&batch);
            match status {
                ArcticScanStatus::Done => return out,
                ArcticScanStatus::More => resume = Some(batch.last().unwrap().0.clone()),
                status => panic!("Unexpected {status:?}"),
            }
        }
    }

    fn batch(
        &self,
        cap: usize,
        scan: impl FnOnce(*mut ArcticBytesBatch) -> ArcticScanStatus,
    ) -> (Vec<(Vec<u8>, i64)>, ArcticScanStatus) {
        let mut key_buf = vec![0u8; cap * 16];
        let mut key_lens = vec![0usize; cap];
        let mut values = vec![0i64; cap];
        let mut batch = ArcticBytesBatch {
            key_buf: key_buf.as_mut_ptr(),
            key_buf_cap: key_buf.len(),
            key_buf_len: 0,
            key_lens: key_lens.as_mut_ptr(),
            values: values.as_mut_ptr(),
            cap,
            len: 0,
        };
        let status = scan(&mut batch);
        let mut offset = 0;
        let entries = (0..batch.len)
            .map(|i| {
                let key = key_buf[offset..offset + key_lens[i]].to_vec();
                offset += key_lens[i];
                (key, values[i])
            })
            .collect();
        assert_eq!(offset, batch.key_buf_len);
        (entries, status)
    }
}

fn owned(bound: Bound<&[u8]>) -> Bound<Vec<u8>> {
    bound.map(<[u8]>::to_vec)
}

fn ffi_bound(bound: &Bound<Vec<u8>>) -> (*const u8, usize, ArcticBound) {
    match bound {
        Bound::Unbounded => (ptr::null(), 0, ArcticBound::Unbounded),
        Bound::Included(key) => (key.as_ptr(), key.len(), ArcticBound::Included),
        Bound::Excluded(key) => (key.as_ptr(), key.len(), ArcticBound::Excluded),
    }
}

/// Keys deliberately including escape-relevant bytes, the empty key, and shared prefixes.
fn sample_keys() -> Vec<Vec<u8>> {
    let alphabet = [0x01, 0x02, b'a', 0xfe, 0xff];
    let mut keys = vec![Vec::new()];
    for a in alphabet {
        keys.push(vec![a]);
        for b in alphabet {
            keys.push(vec![a, b]);
            for c in alphabet {
                keys.push(vec![a, b, c]);
            }
        }
    }
    keys
}

fn populated() -> (Bytes, BTreeMap<Vec<u8>, i64>) {
    let map = Bytes::new();
    let mut model = BTreeMap::new();
    for (i, key) in sample_keys().into_iter().enumerate() {
        assert_eq!(map.upsert(&key, i as i64), None);
        model.insert(key, i as i64);
    }
    (map, model)
}

#[test]
fn bytes_point_ops() {
    let (map, model) = populated();
    for (key, value) in &model {
        assert_eq!(map.get(key), Some(*value));
    }
    assert_eq!(map.get(b"missing"), None);

    // Null pointer with zero length is the empty key.
    let mut out = 0;
    let status = unsafe { arctic_bytes_get(map.0, ptr::null(), 0, &mut out) };
    assert_eq!((status, out), (ArcticStatus::Ok, model[&Vec::new()]));

    assert_eq!(map.upsert(b"\x01", 100), Some(model[&b"\x01".to_vec()]));
    assert_eq!(map.remove(b"\x01"), Some(100));
    assert_eq!(map.get(b"\x01"), None);
    assert_eq!(map.get(b"\x01\x01"), Some(model[&b"\x01\x01".to_vec()]));

    let key = b"new".as_ptr();
    unsafe {
        let status = arctic_bytes_insert(map.0, key, 3, 1, ptr::null_mut());
        assert_eq!(status, ArcticStatus::Ok);
        let status = arctic_bytes_insert(map.0, key, 3, 2, &mut out);
        assert_eq!((status, out), (ArcticStatus::Exists, 1));
        let status = arctic_bytes_update(map.0, key, 3, 5, &mut out);
        assert_eq!((status, out), (ArcticStatus::Ok, 1));
        let status = arctic_bytes_update(map.0, b"nope".as_ptr(), 4, 5, &mut out);
        assert_eq!(status, ArcticStatus::NotFound);

        let status = arctic_bytes_compare_and_swap(map.0, key, 3, 4, 9, &mut out);
        assert_eq!((status, out), (ArcticStatus::Mismatch, 5));
        let status = arctic_bytes_compare_and_swap(map.0, key, 3, 5, 9, &mut out);
        assert_eq!(status, ArcticStatus::Ok);
        assert_eq!(map.get(b"new"), Some(9));
        let status = arctic_bytes_compare_and_swap(map.0, b"x".as_ptr(), 1, 0, 0, &mut out);
        assert_eq!(status, ArcticStatus::NotFound);

        let status = arctic_bytes_fetch_add(map.0, key, 3, -10, &mut out);
        assert_eq!((status, out), (ArcticStatus::Ok, -1));
    }
}

#[test]
fn bytes_invalid_keys() {
    let (map, _) = populated();
    let bad = b"a\x00b";
    let (ptr, len) = (bad.as_ptr(), bad.len());
    let mut out = 0;
    unsafe {
        let invalid = ArcticStatus::InvalidKey;
        assert_eq!(arctic_bytes_get(map.0, ptr, len, &mut out), invalid);
        assert_eq!(arctic_bytes_insert(map.0, ptr, len, 1, &mut out), invalid);
        assert_eq!(arctic_bytes_upsert(map.0, ptr, len, 1, &mut out), invalid);
        assert_eq!(arctic_bytes_update(map.0, ptr, len, 1, &mut out), invalid);
        assert_eq!(
            arctic_bytes_compare_and_swap(map.0, ptr, len, 1, 2, &mut out),
            invalid
        );
        assert_eq!(
            arctic_bytes_fetch_add(map.0, ptr, len, 1, &mut out),
            invalid
        );
        assert_eq!(arctic_bytes_remove(map.0, ptr, len, &mut out), invalid);
    }

    // Prefix "a\0" must not match the key "a" (stored internally as "a\0").
    let invalid = ArcticScanStatus::InvalidKey;
    let (_, status) = map.batch(4, |batch| unsafe {
        arctic_bytes_prefix(
            map.0,
            ptr,
            2,
            false,
            ptr::null(),
            0,
            ArcticOrder::Ascend,
            batch,
        )
    });
    assert_eq!(status, invalid);
    let (_, status) = map.batch(4, |batch| unsafe {
        let unbounded = ArcticBound::Unbounded;
        let order = ArcticOrder::Ascend;
        arctic_bytes_range(
            map.0,
            ptr,
            len,
            ArcticBound::Included,
            ptr,
            0,
            unbounded,
            order,
            batch,
        )
    });
    assert_eq!(status, invalid);
}

#[test]
fn bytes_range_matches_btreemap() {
    let (map, model) = populated();
    let keys = sample_keys();
    fn bounds(key: &[u8]) -> [Bound<&[u8]>; 3] {
        [Bound::Unbounded, Bound::Included(key), Bound::Excluded(key)]
    }

    for cap in [1, 3, 1000] {
        for lo_key in keys.iter().step_by(7) {
            for hi_key in keys.iter().step_by(11) {
                for lo in bounds(lo_key) {
                    for hi in bounds(hi_key) {
                        if let (
                            Bound::Included(l) | Bound::Excluded(l),
                            Bound::Included(h) | Bound::Excluded(h),
                        ) = (lo, hi)
                            && (l > h
                                || (l == h
                                    && !matches!(
                                        (lo, hi),
                                        (Bound::Included(_), Bound::Included(_))
                                    )))
                        {
                            // BTreeMap panics on these; check that we return nothing.
                            assert!(map.range(lo, hi, ArcticOrder::Ascend, cap).is_empty());
                            continue;
                        }

                        let expected = model
                            .range::<[u8], _>((lo, hi))
                            .map(|(k, v)| (k.clone(), *v))
                            .collect::<Vec<_>>();
                        assert_eq!(map.range(lo, hi, ArcticOrder::Ascend, cap), expected);

                        let reversed = expected.into_iter().rev().collect::<Vec<_>>();
                        assert_eq!(map.range(lo, hi, ArcticOrder::Descend, cap), reversed);
                    }
                }
            }
        }
    }
}

#[test]
fn bytes_prefix_matches_btreemap() {
    let (map, model) = populated();
    for prefix in sample_keys().iter().filter(|key| key.len() < 3) {
        let expected = model
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), *v))
            .collect::<Vec<_>>();
        for cap in [1, 2, 1000] {
            assert_eq!(map.prefix(prefix, ArcticOrder::Ascend, cap), expected);
            let reversed = expected.iter().cloned().rev().collect::<Vec<_>>();
            assert_eq!(map.prefix(prefix, ArcticOrder::Descend, cap), reversed);
        }
    }
}

#[test]
fn bytes_buffer_too_small() {
    let map = Bytes::new();
    map.upsert(b"a long key", 1);

    let mut key_buf = [0u8; 4];
    let mut key_lens = [0usize; 4];
    let mut values = [0i64; 4];
    let mut batch = ArcticBytesBatch {
        key_buf: key_buf.as_mut_ptr(),
        key_buf_cap: key_buf.len(),
        key_buf_len: 0,
        key_lens: key_lens.as_mut_ptr(),
        values: values.as_mut_ptr(),
        cap: 4,
        len: 0,
    };
    let status = unsafe {
        arctic_bytes_range(
            map.0,
            ptr::null(),
            0,
            ArcticBound::Unbounded,
            ptr::null(),
            0,
            ArcticBound::Unbounded,
            ArcticOrder::Ascend,
            &mut batch,
        )
    };
    assert_eq!(status, ArcticScanStatus::BufferTooSmall);
    assert_eq!(batch.len, 0);
    assert_eq!(batch.key_buf_len, 10);
}

#[test]
fn bytes_concurrent_fetch_add() {
    let map = Bytes::new();
    let threads = 8;
    let iterations = 10_000;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let map = &map;
            scope.spawn(move || {
                for i in 0..iterations {
                    let key = [b'k', (i % 4) as u8 + 1];
                    unsafe {
                        arctic_bytes_fetch_add(
                            map.raw(),
                            key.as_ptr(),
                            key.len(),
                            1,
                            ptr::null_mut(),
                        )
                    };
                }
            });
        }
    });
    for i in 0..4u8 {
        assert_eq!(map.get(&[b'k', i + 1]), Some(threads * iterations / 4));
    }
}

#[test]
fn u64_ops_and_range() {
    let map = arctic_u64_new();
    unsafe {
        for key in (0..1000u64).chain([u64::MAX - 1, u64::MAX]) {
            let status = arctic_u64_upsert(map, key, (key as i64).wrapping_mul(2), ptr::null_mut());
            assert_eq!(status, ArcticStatus::Ok);
        }
        let mut out = 0;
        assert_eq!(arctic_u64_get(map, 10, &mut out), ArcticStatus::Ok);
        assert_eq!(out, 20);
        assert_eq!(arctic_u64_fetch_add(map, 10, 5, &mut out), ArcticStatus::Ok);
        assert_eq!(out, 25);
        // Negative deltas decrement; values may go negative.
        assert_eq!(
            arctic_u64_fetch_add(map, 10, -30, &mut out),
            ArcticStatus::Ok
        );
        assert_eq!(out, -5);
        assert_eq!(
            arctic_u64_fetch_add(map, 5000, 5, &mut out),
            ArcticStatus::Ok
        );
        assert_eq!(out, 5);
        assert_eq!(arctic_u64_remove(map, 5000, &mut out), ArcticStatus::Ok);
        assert_eq!(out, 5);
        assert_eq!(arctic_u64_get(map, 5000, &mut out), ArcticStatus::NotFound);

        // Paginate (5, MAX] ascending in batches of 7.
        let mut keys = [0u64; 7];
        let mut values = [0i64; 7];
        let mut seen = Vec::new();
        let mut lo = (5, ArcticBound::Excluded);
        loop {
            let mut batch = ArcticU64Batch {
                keys: keys.as_mut_ptr(),
                values: values.as_mut_ptr(),
                cap: keys.len(),
                len: 0,
            };
            let status = arctic_u64_range(
                map,
                lo.0,
                lo.1,
                u64::MAX,
                ArcticBound::Included,
                ArcticOrder::Ascend,
                &mut batch,
            );
            seen.extend_from_slice(&keys[..batch.len]);
            match status {
                ArcticScanStatus::Done => break,
                ArcticScanStatus::More => lo = (keys[batch.len - 1], ArcticBound::Excluded),
                status => panic!("Unexpected {status:?}"),
            }
        }
        let expected = (6..1000)
            .chain([u64::MAX - 1, u64::MAX])
            .collect::<Vec<_>>();
        assert_eq!(seen, expected);

        // Excluded upper bound at 0 is empty.
        let mut batch = ArcticU64Batch {
            keys: keys.as_mut_ptr(),
            values: values.as_mut_ptr(),
            cap: keys.len(),
            len: 0,
        };
        let status = arctic_u64_range(
            map,
            0,
            ArcticBound::Unbounded,
            0,
            ArcticBound::Excluded,
            ArcticOrder::Descend,
            &mut batch,
        );
        assert_eq!((status, batch.len), (ArcticScanStatus::Done, 0));

        arctic_u64_free(map);
    }
}
