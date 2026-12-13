#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define VJS_EXPORT __declspec(dllexport)
#else
#define VJS_EXPORT
#endif

VJS_EXPORT int vjs_add(int left, int right) { return left + right; }

VJS_EXPORT double vjs_mul(double left, double right) { return left * right; }

VJS_EXPORT int64_t vjs_negate64(int64_t value) { return -value; }

VJS_EXPORT uint64_t vjs_mask64(uint64_t value) {
  return value ^ UINT64_C(0xffffffffffffffff);
}

VJS_EXPORT const char *vjs_greeting(void) { return "hello from C"; }

VJS_EXPORT size_t vjs_strlen(const char *value) {
  return value == NULL ? 0 : strlen(value);
}

VJS_EXPORT void vjs_fill(uint8_t *buffer, size_t length, uint8_t value) {
  if (buffer != NULL) {
    memset(buffer, value, length);
  }
}

VJS_EXPORT void vjs_call_i32(void (*callback)(int32_t), int32_t value) {
  if (callback != NULL) {
    callback(value);
  }
}

VJS_EXPORT int64_t vjs_call_i64(int64_t (*callback)(int64_t), int64_t value) {
  return callback == NULL ? INT64_C(0) : callback(value);
}

VJS_EXPORT uint64_t vjs_call_u64(uint64_t (*callback)(uint64_t),
                                 uint64_t value) {
  return callback == NULL ? UINT64_C(0) : callback(value);
}

VJS_EXPORT int32_t vjs_compare_i32(const void *left, const void *right) {
  int32_t a = *(const int32_t *)left;
  int32_t b = *(const int32_t *)right;
  return (a > b) - (a < b);
}

VJS_EXPORT void vjs_sort_i32(int32_t *values, size_t length) {
  if (values != NULL) {
    qsort(values, length, sizeof(int32_t), vjs_compare_i32);
  }
}
