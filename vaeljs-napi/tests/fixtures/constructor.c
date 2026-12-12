#include "napi.h"
#include <assert.h>

static napi_value init(napi_env env, napi_value exports) {
    napi_value value;
    assert(napi_create_int32(env, 17, &value) == 0);
    assert(napi_set_named_property(env, exports, "constructorValue", value) == 0);
    return exports;
}

static napi_module module = { 1, 0, NULL, init, "fixture", NULL, {NULL} };

__attribute__((constructor))
static void register_fixture(void) {
    napi_module_register(&module);
}
