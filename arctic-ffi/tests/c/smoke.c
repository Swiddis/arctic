// Minimal end-to-end exercise of the C API. Run via `cargo test -p arctic-ffi --test c_smoke`.

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "arctic.h"

#define CHECK(cond)                                                       \
  do {                                                                    \
    if (!(cond)) {                                                        \
      fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #cond); \
      exit(1);                                                            \
    }                                                                     \
  } while (0)

#define KEY(s) (const uint8_t *)(s), strlen(s)

#define THREADS 4
#define ITERATIONS 10000

static void *count(void *map) {
  for (int i = 0; i < ITERATIONS; i++) {
    CHECK(arctic_bytes_fetch_add(map, KEY("counter"), 1, NULL) == ARCTIC_STATUS_OK);
  }
  return NULL;
}

static void test_u64(void) {
  ArcticU64Map *map = arctic_u64_new();
  for (uint64_t key = 0; key < 100; key++) {
    CHECK(arctic_u64_insert(map, key, (int64_t)key * -10, NULL) == ARCTIC_STATUS_OK);
  }

  int64_t value = 0;
  CHECK(arctic_u64_get(map, 42, &value) == ARCTIC_STATUS_OK && value == -420);
  CHECK(arctic_u64_get(map, 1000, &value) == ARCTIC_STATUS_NOT_FOUND);

  // Descending scan of [10, 50), paginated 8 at a time.
  uint64_t keys[8];
  int64_t values[8];
  uint64_t hi = 50, expected = 49;
  ArcticBound hi_bound = ARCTIC_BOUND_EXCLUDED;
  for (;;) {
    ArcticU64Batch batch = {.keys = keys, .values = values, .cap = 8};
    ArcticScanStatus status =
        arctic_u64_range(map, 10, ARCTIC_BOUND_INCLUDED, hi, hi_bound, ARCTIC_ORDER_DESCEND, &batch);
    for (size_t i = 0; i < batch.len; i++, expected--) {
      CHECK(keys[i] == expected && values[i] == (int64_t)expected * -10);
    }
    if (status == ARCTIC_SCAN_STATUS_DONE) break;
    CHECK(status == ARCTIC_SCAN_STATUS_MORE);
    hi = keys[batch.len - 1];
  }
  CHECK(expected == 9);

  arctic_u64_free(map);
}

static void test_bytes(void) {
  ArcticBytesMap *map = arctic_bytes_new();
  const char *words[] = {"apple", "apricot", "banana", "cherry", "app"};
  for (int64_t i = 0; i < 5; i++) {
    CHECK(arctic_bytes_upsert(map, KEY(words[i]), i, NULL) == ARCTIC_STATUS_OK);
  }

  int64_t value = 0;
  CHECK(arctic_bytes_get(map, KEY("banana"), &value) == ARCTIC_STATUS_OK && value == 2);
  CHECK(arctic_bytes_get(map, (const uint8_t *)"a\0b", 3, &value) == ARCTIC_STATUS_INVALID_KEY);

  // Prefix scan for "ap", paginated 1 entry at a time.
  const char *expected[] = {"app", "apple", "apricot"};
  uint8_t key_buf[64];
  size_t key_lens[1];
  int64_t values[1];
  uint8_t resume[64];
  size_t resume_len = 0;
  bool has_resume = false;
  size_t seen = 0;
  for (;;) {
    ArcticBytesBatch batch = {
        .key_buf = key_buf, .key_buf_cap = sizeof key_buf,
        .key_lens = key_lens, .values = values, .cap = 1,
    };
    ArcticScanStatus status = arctic_bytes_prefix(map, KEY("ap"), has_resume, resume, resume_len,
                                                  ARCTIC_ORDER_ASCEND, &batch);
    if (batch.len == 1) {
      CHECK(seen < 3);
      CHECK(key_lens[0] == strlen(expected[seen]));
      CHECK(memcmp(key_buf, expected[seen], key_lens[0]) == 0);
      memcpy(resume, key_buf, key_lens[0]);
      resume_len = key_lens[0];
      has_resume = true;
      seen++;
    }
    if (status == ARCTIC_SCAN_STATUS_DONE) break;
    CHECK(status == ARCTIC_SCAN_STATUS_MORE);
  }
  CHECK(seen == 3);

  // Concurrent counters from multiple threads.
  pthread_t threads[THREADS];
  for (int i = 0; i < THREADS; i++) CHECK(pthread_create(&threads[i], NULL, count, map) == 0);
  for (int i = 0; i < THREADS; i++) CHECK(pthread_join(threads[i], NULL) == 0);
  CHECK(arctic_bytes_get(map, KEY("counter"), &value) == ARCTIC_STATUS_OK);
  CHECK(value == THREADS * ITERATIONS);

  arctic_bytes_free(map);
}

int main(void) {
  test_u64();
  test_bytes();
  printf("ok\n");
  return 0;
}
