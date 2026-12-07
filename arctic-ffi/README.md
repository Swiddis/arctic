# arctic-ffi

C ABI bindings for a few concrete instantiations of `arctic::ConcurrentMap`.
Header: [`include/arctic.h`](include/arctic.h).

| Handle           | Rust type                                 | Keys                          | Values     |
|------------------|-------------------------------------------|-------------------------------|------------|
| `ArcticU64Map`   | `ConcurrentMap<u64, i64>`                 | `uint64_t`                    | `int64_t`  |
| `ArcticBytesMap` | `ConcurrentMap<BoxedSlice<NonNull>, i64>` | byte strings without `0x00`   | `int64_t`  |

Operations: `new`, `free`, `get`, `insert`, `upsert`, `update`, `compare_and_swap`,
`fetch_add`, `remove`, `range`, and (bytes only) `prefix`.

## Design notes

- **Values only.** Values are copied in and out; no SMR guard escapes a call.
  Pointer values (with user destructors) are out of scope for now, but you may
  transmute a pointer to u64 at your own risk.
- **Batched scans instead of iterator handles.** Each scan call takes its own guard,
  fills caller buffers, and returns `DONE`, `MORE` (resume with the last key as an
  exclusive bound), `BUFFER_TOO_SMALL`, or `INVALID_KEY`. Holding a guard across
  calls would pin the iterator to one OS thread (seize guards are thread-local);
  batching also amortizes FFI overhead.
- **Byte keys must not contain `0x00`**, matching `arctic`'s `NonNull` invariant;
  such keys are rejected with `ARCTIC_STATUS_INVALID_KEY`. Callers with arbitrary
  binary keys can apply an order-preserving escape encoding on their side.
- **Values are `int64_t` everywhere.** The map never interprets values beyond
  equality (`compare_and_swap`) and wrapping addition (`fetch_add`), both of which
  are bitwise identical for signed and unsigned, so callers can transmute any
  8-byte value. `uint64_t` keys stay unsigned because they determine scan order.
- **Thread safety.** Everything except `*_free` may be called concurrently on a handle.

## Building

```sh
cargo build --release -p arctic-ffi   # target/release/libarctic_ffi.{a,so}
```

## Testing

```sh
cargo test -p arctic-ffi
```

This also:

- checks that `include/arctic.h` matches what cbindgen generates from `src/`
  (regenerate with `ARCTIC_FFI_UPDATE_HEADER=1 cargo test -p arctic-ffi --test header`,
  or with the cbindgen CLI using `cbindgen.toml`), and
- compiles `tests/c/smoke.c` against the header and static library with `$CC`
  (default `cc`) and runs it.
