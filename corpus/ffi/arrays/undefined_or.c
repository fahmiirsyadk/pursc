#include <pursc.h>

static uint64_t own(uint64_t x) { rt_inc(x); return x; }

static uint64_t app1(uint64_t f, uint64_t x) { rt_inc(f); rt_inc(x); return rt_apply(f, x); }

static uint64_t app2(uint64_t f, uint64_t x, uint64_t y) { uint64_t g = app1(f, x); rt_inc(y); return rt_apply(g, y); }

uint64_t arrays_undefined(void) { return PURSC_NULLISH; }

uint64_t arrays_defined(uint64_t x) { return own(x); }

uint64_t arrays_eq_undefined_or(uint64_t eq, uint64_t a, uint64_t b) {
  if (a == PURSC_NULLISH && b == PURSC_NULLISH) return pursc_bool(1);
  return app2(eq, a, b);
}

uint64_t arrays_compare_undefined_or(uint64_t lt, uint64_t eq, uint64_t gt, uint64_t compare, uint64_t a, uint64_t b) {
  if (a == PURSC_NULLISH && b == PURSC_NULLISH) return own(eq);
  if (a == PURSC_NULLISH) return own(lt);
  if (b == PURSC_NULLISH) return own(gt);
  return app2(compare, a, b);
}
