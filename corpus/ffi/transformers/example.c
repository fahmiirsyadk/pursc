#include <pursc.h>
#include <string.h>
#include <time.h>

uint64_t transformers_t(uint64_t unit) {
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  double ms = (double)((int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000);
  uint64_t *p = rt_alloc(PURSC_TAG_NUM, 1);
  memcpy(&p[1], &ms, sizeof ms);
  return (uint64_t)p;
}
