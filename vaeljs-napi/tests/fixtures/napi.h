/* Minimal declarations from the public Node-API C ABI. */
#ifndef VAEL_FIXTURE_NAPI_H
#define VAEL_FIXTURE_NAPI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#include <assert.h>
#include <windows.h>
#define VAEL_NAPI_EXPORT __declspec(dllexport)

/* Resolve from the running executable, without a host-specific import library.
 * C4191 warns about converting FARPROC to the exact C ABI signature.
 */
#pragma warning(push)
#pragma warning(disable : 4191)
#define VAEL_NAPI_IMPORT(type, name, params, args, ret) \
    static inline type name params { \
        typedef type (__cdecl *host_fn) params; \
        host_fn call = (host_fn)GetProcAddress(GetModuleHandleW(NULL), #name); \
        assert(call != NULL); \
        ret call args; \
    }
#else
#define VAEL_NAPI_EXPORT __attribute__((visibility("default")))
#define VAEL_NAPI_IMPORT(type, name, params, args, ret) type name params;
#endif

#define NAPI_AUTO_LENGTH ((size_t)-1)

typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef struct napi_deferred__ *napi_deferred;
typedef struct napi_async_work__ *napi_async_work;
typedef struct napi_threadsafe_function__ *napi_threadsafe_function;
typedef struct napi_handle_scope__ *napi_handle_scope;
typedef struct napi_escapable_handle_scope__ *napi_escapable_handle_scope;
typedef struct napi_ref__ *napi_ref;
typedef struct {
    const char *error_message;
    void *engine_reserved;
    uint32_t engine_error_code;
    int32_t error_code;
} napi_extended_error_info;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef void (*napi_finalize)(napi_env, void *, void *);
typedef void (*napi_async_execute_callback)(napi_env, void *);
typedef void (*napi_async_complete_callback)(napi_env, int, void *);
typedef void (*napi_threadsafe_function_call_js)(napi_env, napi_value, void *, void *);
typedef struct {
    const char *utf8name;
    napi_value name;
    napi_callback method;
    napi_callback getter;
    napi_callback setter;
    napi_value value;
    int attributes;
    void *data;
} napi_property_descriptor;
typedef struct {
    int nm_version;
    unsigned int nm_flags;
    const char *nm_filename;
    napi_value (*nm_register_func)(napi_env, napi_value);
    const char *nm_modname;
    void *nm_priv;
    void *reserved[4];
} napi_module;

VAEL_NAPI_IMPORT(void, napi_module_register, (napi_module *module), (module), )
#define VAEL_NAPI_STATUS(name, params, args) VAEL_NAPI_IMPORT(int, name, params, args, return)
VAEL_NAPI_STATUS(napi_add_env_cleanup_hook, (napi_env env, void (*hook)(void *), void *data),
                (env, hook, data))
VAEL_NAPI_STATUS(napi_set_instance_data, (napi_env env, void *data, napi_finalize finalize, void *hint),
                (env, data, finalize, hint))
VAEL_NAPI_STATUS(napi_create_int32, (napi_env env, int32_t number, napi_value *out), (env, number, out))
VAEL_NAPI_STATUS(napi_get_value_int32, (napi_env env, napi_value value, int32_t *out), (env, value, out))
VAEL_NAPI_STATUS(napi_get_value_uint32, (napi_env env, napi_value value, uint32_t *out), (env, value, out))
VAEL_NAPI_STATUS(napi_get_value_int64, (napi_env env, napi_value value, int64_t *out), (env, value, out))
VAEL_NAPI_STATUS(napi_get_new_target, (napi_env env, napi_callback_info info, napi_value *out),
                (env, info, out))
VAEL_NAPI_STATUS(napi_create_array_with_length,
                (napi_env env, size_t length, napi_value *out), (env, length, out))
VAEL_NAPI_STATUS(napi_create_symbol, (napi_env env, napi_value description, napi_value *out),
                (env, description, out))
VAEL_NAPI_STATUS(napi_create_error,
                (napi_env env, napi_value code, napi_value message, napi_value *out),
                (env, code, message, out))
VAEL_NAPI_STATUS(napi_create_function,
                (napi_env env, const char *name, size_t length, napi_callback cb, void *data,
                 napi_value *out),
                (env, name, length, cb, data, out))
VAEL_NAPI_STATUS(napi_create_external,
                (napi_env env, void *data, napi_finalize finalize, void *hint, napi_value *out),
                (env, data, finalize, hint, out))
VAEL_NAPI_STATUS(napi_get_last_error_info,
                (napi_env env, const napi_extended_error_info **out), (env, out))
VAEL_NAPI_STATUS(napi_get_version, (napi_env env, uint32_t *out), (env, out))
VAEL_NAPI_STATUS(napi_create_string_utf8,
                (napi_env env, const char *text, size_t len, napi_value *out), (env, text, len, out))
VAEL_NAPI_STATUS(napi_create_string_utf16,
                (napi_env env, const uint16_t *text, size_t len, napi_value *out), (env, text, len, out))
VAEL_NAPI_STATUS(napi_get_value_string_utf16,
                (napi_env env, napi_value value, uint16_t *text, size_t cap, size_t *len),
                (env, value, text, cap, len))
VAEL_NAPI_STATUS(napi_create_object, (napi_env env, napi_value *out), (env, out))
VAEL_NAPI_STATUS(napi_create_array, (napi_env env, napi_value *out), (env, out))
VAEL_NAPI_STATUS(napi_set_element, (napi_env env, napi_value array, uint32_t index, napi_value value),
                (env, array, index, value))
VAEL_NAPI_STATUS(napi_set_named_property,
                (napi_env env, napi_value object, const char *name, napi_value value),
                (env, object, name, value))
VAEL_NAPI_STATUS(napi_define_properties,
                (napi_env env, napi_value object, size_t count, const napi_property_descriptor *props),
                (env, object, count, props))
VAEL_NAPI_STATUS(napi_define_class,
                (napi_env env, const char *name, size_t len, napi_callback ctor, void *data,
                 size_t count, const napi_property_descriptor *props, napi_value *out),
                (env, name, len, ctor, data, count, props, out))
VAEL_NAPI_STATUS(napi_get_undefined, (napi_env env, napi_value *out), (env, out))
VAEL_NAPI_STATUS(napi_get_cb_info,
                (napi_env env, napi_callback_info info, size_t *argc, napi_value *argv,
                 napi_value *receiver, void **data),
                (env, info, argc, argv, receiver, data))
VAEL_NAPI_STATUS(napi_call_function,
                (napi_env env, napi_value receiver, napi_value fn, size_t argc,
                 const napi_value *argv, napi_value *out),
                (env, receiver, fn, argc, argv, out))
VAEL_NAPI_STATUS(napi_wrap,
                (napi_env env, napi_value object, void *data, napi_finalize finalize,
                 void *hint, napi_ref *ref),
                (env, object, data, finalize, hint, ref))
VAEL_NAPI_STATUS(napi_unwrap, (napi_env env, napi_value object, void **out), (env, object, out))
VAEL_NAPI_STATUS(napi_create_external_buffer,
                (napi_env env, size_t len, void *data, napi_finalize finalize,
                 void *hint, napi_value *out),
                (env, len, data, finalize, hint, out))
VAEL_NAPI_STATUS(napi_is_buffer, (napi_env env, napi_value value, bool *out), (env, value, out))
VAEL_NAPI_STATUS(napi_throw_error, (napi_env env, const char *code, const char *message),
                (env, code, message))
VAEL_NAPI_STATUS(napi_get_and_clear_last_exception, (napi_env env, napi_value *out), (env, out))
VAEL_NAPI_STATUS(napi_create_promise, (napi_env env, napi_deferred *deferred, napi_value *out),
                (env, deferred, out))
VAEL_NAPI_STATUS(napi_resolve_deferred, (napi_env env, napi_deferred deferred, napi_value value),
                (env, deferred, value))
VAEL_NAPI_STATUS(napi_reject_deferred, (napi_env env, napi_deferred deferred, napi_value value),
                (env, deferred, value))
VAEL_NAPI_STATUS(napi_create_async_work,
                (napi_env env, napi_value resource, napi_value name, napi_async_execute_callback execute,
                 napi_async_complete_callback complete, void *data, napi_async_work *out),
                (env, resource, name, execute, complete, data, out))
VAEL_NAPI_STATUS(napi_queue_async_work, (napi_env env, napi_async_work work), (env, work))
VAEL_NAPI_STATUS(napi_delete_async_work, (napi_env env, napi_async_work work), (env, work))
VAEL_NAPI_STATUS(napi_create_threadsafe_function,
                (napi_env env, napi_value fn, napi_value resource, napi_value name, size_t max_queue,
                 size_t threads, void *data, napi_finalize finalize, void *context,
                 napi_threadsafe_function_call_js call_js, napi_threadsafe_function *out),
                (env, fn, resource, name, max_queue, threads, data, finalize, context, call_js, out))
VAEL_NAPI_STATUS(napi_call_threadsafe_function, (napi_threadsafe_function fn, void *data, int mode),
                (fn, data, mode))
VAEL_NAPI_STATUS(napi_release_threadsafe_function, (napi_threadsafe_function fn, int mode), (fn, mode))
VAEL_NAPI_STATUS(napi_open_handle_scope, (napi_env env, napi_handle_scope *out), (env, out))
VAEL_NAPI_STATUS(napi_close_handle_scope, (napi_env env, napi_handle_scope scope), (env, scope))
VAEL_NAPI_STATUS(napi_open_escapable_handle_scope, (napi_env env, napi_escapable_handle_scope *out),
                (env, out))
VAEL_NAPI_STATUS(napi_close_escapable_handle_scope, (napi_env env, napi_escapable_handle_scope scope),
                (env, scope))
VAEL_NAPI_STATUS(napi_escape_handle,
                (napi_env env, napi_escapable_handle_scope scope, napi_value value, napi_value *out),
                (env, scope, value, out))
#undef VAEL_NAPI_STATUS
#undef VAEL_NAPI_IMPORT
#ifdef _WIN32
#pragma warning(pop)
#endif
#endif
