#include "napi.h"
#include <assert.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>

#define OK(call) do { int status = (call); if (status) { \
    fprintf(stderr, "%s:%d: %s -> %d\n", __FILE__, __LINE__, #call, status); abort(); \
} } while (0)
#define METHOD(name, callback) { name, NULL, callback, NULL, NULL, NULL, 0, NULL }

static _Atomic int cleanups, wraps, buffers, instances, aborted;
static unsigned char *aliased;

static napi_value integer(napi_env env, int x) {
    napi_value value;
    OK(napi_create_int32(env, x, &value));
    return value;
}

static napi_value label(napi_env env) {
    napi_value value;
    OK(napi_create_string_utf8(env, "native café", (size_t)-1, &value));
    return value;
}

static napi_value sync_values(napi_env env, napi_callback_info info) {
    napi_value arg, result, array, escaped, utf16, discard;
    uint16_t units[5];
    int32_t number;
    size_t argc = 1, len;
    napi_handle_scope scope;
    napi_escapable_handle_scope escape;
    OK(napi_get_cb_info(env, info, &argc, &arg, NULL, NULL));
    OK(napi_get_value_int32(env, arg, &number));
    OK(napi_open_escapable_handle_scope(env, &escape));
    OK(napi_create_object(env, &result));
    OK(napi_open_handle_scope(env, &scope));
    assert(napi_close_escapable_handle_scope(env, escape) == 13);
    OK(napi_set_named_property(env, result, "number", integer(env, number + 2)));
    OK(napi_close_handle_scope(env, scope));
    OK(napi_create_array(env, &array));
    OK(napi_set_element(env, array, 0, label(env)));
    OK(napi_create_string_utf16(env, (uint16_t[]){0x2603, 0xd83d, 0xde42}, 3, &utf16));
    OK(napi_get_value_string_utf16(env, utf16, units, 5, &len));
    assert(len == 3 && units[0] == 0x2603 && units[2] == 0xde42 && !units[3]);
    OK(napi_set_element(env, array, 1, utf16));
    OK(napi_set_named_property(env, result, "array", array));
    OK(napi_escape_handle(env, escape, result, &escaped));
    assert(napi_escape_handle(env, escape, result, &discard) == 12);
    OK(napi_close_escapable_handle_scope(env, escape));
    return escaped;
}

static void wrapped(napi_env env, void *data, void *hint) {
    (void)hint;
    assert(env != NULL);
    free(data);
    wraps++;
}

static napi_value counter(napi_env env, napi_callback_info info) {
    napi_value receiver;
    OK(napi_get_cb_info(env, info, NULL, NULL, &receiver, NULL));
    int *value = malloc(sizeof(*value));
    assert(value != NULL);
    *value = 41;
    OK(napi_wrap(env, receiver, value, wrapped, NULL, NULL));
    return receiver;
}

static napi_value inc(napi_env env, napi_callback_info info) {
    napi_value receiver;
    void *data;
    OK(napi_get_cb_info(env, info, NULL, NULL, &receiver, NULL));
    OK(napi_unwrap(env, receiver, &data));
    return integer(env, ++*(int *)data);
}

static void buffer_free(napi_env env, void *data, void *hint) {
    (void)env;
    assert(data == hint);
    assert(((unsigned char *)data)[1] == 19);
    free(data);
    buffers++;
}

static napi_value buffer(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value result;
    aliased = malloc(3);
    assert(aliased != NULL);
    aliased[0] = 7; aliased[1] = 8; aliased[2] = 9;
    OK(napi_create_external_buffer(env, 3, aliased, buffer_free, aliased, &result));
    bool yes = false;
    OK(napi_is_buffer(env, result, &yes));
    assert(yes);
    return result;
}

static napi_value byte_at_one(napi_env env, napi_callback_info info) {
    (void)info;
    return integer(env, aliased[1]);
}

static napi_value fail(napi_env env, napi_callback_info info) {
    (void)info;
    OK(napi_throw_error(env, "fixture", "native throw"));
    return NULL;
}

static napi_value catch_callback(napi_env env, napi_callback_info info) {
    napi_value cb, receiver, result;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &cb, NULL, NULL));
    OK(napi_get_undefined(env, &receiver));
    assert(napi_call_function(env, receiver, cb, 0, NULL, &result) == 10);
    OK(napi_get_and_clear_last_exception(env, &result));
    return result;
}

static napi_value settled(napi_env env, bool reject) {
    napi_value promise, value = label(env);
    napi_deferred deferred;
    OK(napi_create_promise(env, &deferred, &promise));
    if (reject) {
        OK(napi_reject_deferred(env, deferred, value));
    } else {
        OK(napi_resolve_deferred(env, deferred, value));
    }
    return promise;
}

static napi_value resolve(napi_env env, napi_callback_info info) {
    (void)info;
    return settled(env, false);
}

static napi_value reject(napi_env env, napi_callback_info info) {
    (void)info;
    return settled(env, true);
}

struct work {
    pthread_t owner;
    napi_async_work work;
    napi_deferred deferred;
    int result;
};

static void execute(napi_env env, void *data) {
    struct work *job = data;
    assert(!pthread_equal(job->owner, pthread_self()));
    napi_value invalid;
    assert(napi_get_undefined(env, &invalid) == 23);
    job->result = 73;
}

static void complete(napi_env env, int status, void *data) {
    struct work *job = data;
    assert(pthread_equal(job->owner, pthread_self()));
    assert(status == 0);
    OK(napi_resolve_deferred(env, job->deferred, integer(env, job->result)));
    OK(napi_delete_async_work(env, job->work));
    free(job);
}

static napi_value work(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value promise;
    struct work *job = calloc(1, sizeof(*job));
    assert(job != NULL);
    job->owner = pthread_self();
    OK(napi_create_promise(env, &job->deferred, &promise));
    OK(napi_create_async_work(env, NULL, label(env), execute, complete, job, &job->work));
    OK(napi_queue_async_work(env, job->work));
    return promise;
}

struct thread {
    pthread_t owner, worker;
    napi_threadsafe_function function;
};

static void *produce(void *data) {
    struct thread *thread = data;
    assert(!pthread_equal(thread->owner, pthread_self()));
    OK(napi_call_threadsafe_function(thread->function, NULL, 0));
    OK(napi_release_threadsafe_function(thread->function, 0));
    return NULL;
}

static void consume(napi_env env, napi_value cb, void *context, void *unused) {
    (void)unused;
    struct thread *thread = context;
    assert(pthread_equal(thread->owner, pthread_self()));
    napi_value recv, value = integer(env, 99);
    OK(napi_get_undefined(env, &recv));
    OK(napi_call_function(env, recv, cb, 1, &value, NULL));
}

static void join(napi_env env, void *data, void *hint) {
    (void)env; (void)hint;
    struct thread *thread = data;
    assert(pthread_join(thread->worker, NULL) == 0);
    free(thread);
}

static napi_value threadsafe(napi_env env, napi_callback_info info) {
    napi_value cb;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &cb, NULL, NULL));
    struct thread *thread = calloc(1, sizeof(*thread));
    assert(thread != NULL);
    thread->owner = pthread_self();
    OK(napi_create_threadsafe_function(env, cb, NULL, label(env), 1, 1,
                                      thread, join, thread, consume, &thread->function));
    assert(pthread_create(&thread->worker, NULL, produce, thread) == 0);
    return NULL;
}

static void consume_aborted(napi_env env, napi_value cb, void *context, void *data) {
    (void)context; (void)data;
    assert(env == NULL && cb == NULL);
    aborted++;
}

static napi_value saturate(napi_env env, napi_callback_info info) {
    (void)info;
    napi_threadsafe_function function;
    OK(napi_create_threadsafe_function(env, NULL, NULL, label(env), 1, 1,
                                      NULL, NULL, NULL, consume_aborted, &function));
    OK(napi_call_threadsafe_function(function, NULL, 0));
    assert(napi_call_threadsafe_function(function, NULL, 0) == 15);
    assert(napi_call_threadsafe_function(function, NULL, 1) == 21);
    OK(napi_release_threadsafe_function(function, 1));
    return NULL;
}

static napi_value counts(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value array;
    OK(napi_create_array(env, &array));
    OK(napi_set_element(env, array, 0, integer(env, cleanups)));
    OK(napi_set_element(env, array, 1, integer(env, wraps)));
    OK(napi_set_element(env, array, 2, integer(env, buffers)));
    OK(napi_set_element(env, array, 3, integer(env, instances)));
    OK(napi_set_element(env, array, 4, integer(env, aborted)));
    return array;
}

static void cleanup(void *data) {
    (void)data;
    cleanups++;
}

static void instance(napi_env env, void *data, void *hint) {
    (void)data; (void)hint;
    assert(env != NULL);
    instances++;
}

int32_t node_api_module_get_api_version_v1(void) {
    return 1;
}

napi_value napi_register_module_v1(napi_env env, napi_value exports) {
    uint32_t version;
    OK(napi_get_version(env, &version));
    assert(version == 1);
    OK(napi_add_env_cleanup_hook(env, cleanup, NULL));
    OK(napi_set_instance_data(env, NULL, instance, NULL));
    napi_value cls;
    const napi_property_descriptor properties[] = { METHOD("inc", inc) };
    OK(napi_define_class(env, "Counter", 7, counter, NULL, 1, properties, &cls));
    OK(napi_set_named_property(env, exports, "Counter", cls));
    const napi_property_descriptor methods[] = {
        METHOD("sync", sync_values), METHOD("buffer", buffer), METHOD("byte", byte_at_one),
        METHOD("fail", fail), METHOD("catchCallback", catch_callback), METHOD("resolve", resolve),
        METHOD("reject", reject), METHOD("work", work), METHOD("threadsafe", threadsafe),
        METHOD("counts", counts), METHOD("saturate", saturate),
    };
    OK(napi_define_properties(env, exports, sizeof(methods)/sizeof(*methods), methods));
    return exports;
}
