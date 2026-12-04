#ifndef PURSC_H
#define PURSC_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Calling convention for pursc user/project foreigns:
 * - Every argument passed to a foreign function is borrowed (do not decrement it
 *   unless you keep a reference with rt_inc).
 * - The return value must be owned: either an immediate (pursc_int / pursc_bool /
 *   PURSC_UNIT / PURSC_NULLISH) or a heap cell with ownership transferred to the caller.
 * - Effect foreigns take one extra `unit` argument (or return an `rt_effect` closure
 *   whose code callback receives the closure cell as its first argument and unit as second).
 */

#define PURSC_UNIT    1ULL
#define PURSC_FALSE   1ULL
#define PURSC_TRUE    3ULL
#define PURSC_NULLISH ((((uint64_t)((int64_t)-2147483649LL << 1)) | 1ULL))

#define PURSC_TAG_CLO  0xFFFFULL
#define PURSC_TAG_REC  0xFFFEULL
#define PURSC_TAG_STR  0xFFFDULL
#define PURSC_TAG_ARR  0xFFFCULL
#define PURSC_TAG_WSTR 0xFFFBULL
#define PURSC_TAG_BUF  0xFFF3ULL
#define PURSC_TAG_NUM  0xFFD0ULL
#define PURSC_TAG_ERR  0xFFD1ULL
#define PURSC_TAG_OBJ  0xFFB6ULL

static inline uint64_t pursc_int(int32_t n) { return ((uint64_t)((int64_t)n << 1)) | 1ULL; }
static inline int32_t pursc_to_int(uint64_t v) { return (int32_t)((int64_t)v >> 1); }
static inline uint64_t pursc_bool(int b) { return b ? PURSC_TRUE : PURSC_FALSE; }
static inline int pursc_is_imm(uint64_t v) { return (v & 1ULL) != 0; }

uint64_t *rt_alloc(uint64_t tag, uint64_t n);
uint64_t rt_apply(uint64_t f, uint64_t x);
void rt_inc(uint64_t v);
void rt_dec(uint64_t v);
uint64_t rt_tag(uint64_t *p);
uint64_t rt_fields(uint64_t *p);
uint64_t rt_field(uint64_t r, uint64_t label);
const uint64_t *rt_elems(uint64_t a);
uint64_t rt_arr_len(uint64_t a);
uint64_t rt_new_str(const uint8_t *p, uint64_t n);
uint8_t *rt_utf8(uint64_t s, uint64_t *len);
void rt_free_bytes(uint8_t *p, uint64_t n);
uint64_t rt_effect(uint64_t (*code)(uint64_t, uint64_t), const uint64_t *caps, uint64_t n);
uint64_t rt_cap(uint64_t f, uint64_t i);
void rt_uncaught(const uint8_t *p, uint64_t n);
void rt_throw(const uint8_t *p, uint64_t n);
uint64_t rt_obj_new(const uint64_t *pairs, uint64_t n_pairs);
uint64_t rt_try_apply(uint64_t f, uint64_t x, uint64_t *out);

#ifdef __cplusplus
}
#endif

#endif /* PURSC_H */
