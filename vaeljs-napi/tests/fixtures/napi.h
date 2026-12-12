/* Minimal declarations from the public Node-API C ABI. */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef struct napi_deferred__ *napi_deferred;
typedef struct napi_async_work__ *napi_async_work;
typedef struct napi_threadsafe_function__ *napi_threadsafe_function;
typedef struct napi_handle_scope__ *napi_handle_scope;
typedef struct napi_escapable_handle_scope__ *napi_escapable_handle_scope;
typedef struct napi_ref__ *napi_ref;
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

void napi_module_register(napi_module *);
int napi_add_env_cleanup_hook(napi_env, void (*)(void *), void *);
int napi_set_instance_data(napi_env, void *, napi_finalize, void *);
int napi_create_int32(napi_env, int32_t, napi_value *);
int napi_get_value_int32(napi_env, napi_value, int32_t *);
int napi_get_version(napi_env, uint32_t *);
int napi_create_string_utf8(napi_env, const char *, size_t, napi_value *);
int napi_create_string_utf16(napi_env, const uint16_t *, size_t, napi_value *);
int napi_get_value_string_utf16(napi_env, napi_value, uint16_t *, size_t, size_t *);
int napi_create_object(napi_env, napi_value *);
int napi_create_array(napi_env, napi_value *);
int napi_set_element(napi_env, napi_value, uint32_t, napi_value);
int napi_set_named_property(napi_env, napi_value, const char *, napi_value);
int napi_define_properties(napi_env, napi_value, size_t, const napi_property_descriptor *);
int napi_define_class(napi_env, const char *, size_t, napi_callback, void *, size_t,
                      const napi_property_descriptor *, napi_value *);
int napi_get_undefined(napi_env, napi_value *);
int napi_get_cb_info(napi_env, napi_callback_info, size_t *, napi_value *, napi_value *, void **);
int napi_call_function(napi_env, napi_value, napi_value, size_t, const napi_value *, napi_value *);
int napi_wrap(napi_env, napi_value, void *, napi_finalize, void *, napi_ref *);
int napi_unwrap(napi_env, napi_value, void **);
int napi_create_external_buffer(napi_env, size_t, void *, napi_finalize, void *, napi_value *);
int napi_is_buffer(napi_env, napi_value, bool *);
int napi_throw_error(napi_env, const char *, const char *);
int napi_get_and_clear_last_exception(napi_env, napi_value *);
int napi_create_promise(napi_env, napi_deferred *, napi_value *);
int napi_resolve_deferred(napi_env, napi_deferred, napi_value);
int napi_reject_deferred(napi_env, napi_deferred, napi_value);
int napi_create_async_work(napi_env, napi_value, napi_value, napi_async_execute_callback,
                          napi_async_complete_callback, void *, napi_async_work *);
int napi_queue_async_work(napi_env, napi_async_work);
int napi_delete_async_work(napi_env, napi_async_work);
int napi_create_threadsafe_function(napi_env, napi_value, napi_value, napi_value, size_t,
                                   size_t, void *, napi_finalize, void *,
                                   napi_threadsafe_function_call_js, napi_threadsafe_function *);
int napi_call_threadsafe_function(napi_threadsafe_function, void *, int);
int napi_release_threadsafe_function(napi_threadsafe_function, int);
int napi_open_handle_scope(napi_env, napi_handle_scope *);
int napi_close_handle_scope(napi_env, napi_handle_scope);
int napi_open_escapable_handle_scope(napi_env, napi_escapable_handle_scope *);
int napi_close_escapable_handle_scope(napi_env, napi_escapable_handle_scope);
int napi_escape_handle(napi_env, napi_escapable_handle_scope, napi_value, napi_value *);
