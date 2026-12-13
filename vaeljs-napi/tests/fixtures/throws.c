#include "napi.h"

VAEL_NAPI_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
    (void)exports;
    napi_throw_error(env, "FIXTURE_INIT", "initializer threw");
    return NULL;
}
