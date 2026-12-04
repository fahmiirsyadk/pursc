#include <pursc.h>

static uint64_t own(uint64_t x) { rt_inc(x); return x; }

static uint64_t app1(uint64_t f, uint64_t x) { rt_inc(f); rt_inc(x); return rt_apply(f, x); }

uint64_t foldable_array_from_1_up_to(uint64_t n) {
  int64_t len = pursc_to_int(n);
  if (len < 0) len = 0;
  uint64_t *p = rt_alloc(PURSC_TAG_ARR, 1 + (uint64_t)len);
  p[1] = (uint64_t)len;
  for (int64_t i = 0; i < len; i++) p[2 + i] = pursc_int((int32_t)(i + 1));
  return (uint64_t)p;
}

uint64_t foldable_array_replicate(uint64_t n, uint64_t x) {
  int64_t len = pursc_to_int(n);
  if (len < 0) len = 0;
  uint64_t *p = rt_alloc(PURSC_TAG_ARR, 1 + (uint64_t)len);
  p[1] = (uint64_t)len;
  for (int64_t i = 0; i < len; i++) p[2 + i] = own(x);
  return (uint64_t)p;
}

uint64_t foldable_mk_ne_array(uint64_t nothing, uint64_t just, uint64_t arr) {
  if (rt_arr_len(arr) == 0) return own(nothing);
  return app1(just, arr);
}

uint64_t foldable_fold_map1_ne_array(uint64_t append, uint64_t f, uint64_t arr) {
  const uint64_t *xs = rt_elems(arr);
  uint64_t len = rt_arr_len(arr);
  uint64_t acc = app1(f, len > 0 ? xs[0] : PURSC_NULLISH);
  for (uint64_t i = 1; i < len; i++) {
    rt_inc(append);
    uint64_t g = rt_apply(append, acc);
    uint64_t fx = app1(f, xs[i]);
    acc = rt_apply(g, fx);
  }
  return acc;
}
