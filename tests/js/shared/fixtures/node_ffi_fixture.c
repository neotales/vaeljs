#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

int vjs_add(int left, int right) { return left + right; }

double vjs_mul(double left, double right) { return left * right; }

int64_t vjs_negate64(int64_t value) { return -value; }

uint64_t vjs_mask64(uint64_t value) { return value ^ UINT64_C(0xffffffffffffffff); }

const char *vjs_greeting(void) { return "hello from C"; }

size_t vjs_strlen(const char *value) { return value == NULL ? 0 : strlen(value); }

void vjs_fill(uint8_t *buffer, size_t length, uint8_t value) {
  if (buffer != NULL) {
    memset(buffer, value, length);
  }
}

void vjs_call_i32(void (*callback)(int32_t), int32_t value) {
  if (callback != NULL) {
    callback(value);
  }
}

int32_t vjs_compare_i32(const void *left, const void *right) {
  int32_t a = *(const int32_t *)left;
  int32_t b = *(const int32_t *)right;
  return (a > b) - (a < b);
}

void vjs_sort_i32(int32_t *values, size_t length) {
  if (values != NULL) {
    qsort(values, length, sizeof(int32_t), vjs_compare_i32);
  }
}
