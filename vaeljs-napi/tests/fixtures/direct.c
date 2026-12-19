#include "napi.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#define OK(call) do { int vael_ok_status = (call); if (vael_ok_status) { \
    fprintf(stderr, "%s:%d: %s -> %d\n", __FILE__, __LINE__, #call, vael_ok_status); abort(); \
} } while (0)
#define METHOD(name, callback) { name, NULL, callback, NULL, NULL, NULL, 0, NULL }

#ifdef _WIN32
typedef DWORD thread_id;
typedef HANDLE thread_handle;
typedef volatile LONG atomic_count;
#define THREAD_RESULT DWORD WINAPI
#define THREAD_DONE 0
#define current_thread() GetCurrentThreadId()
#define same_thread(a, b) ((a) == (b))
#define increment_count(count) ((void)InterlockedIncrement(&(count)))
#define read_count(count) ((int)InterlockedExchangeAdd(&(count), 0))

static void start_thread(thread_handle *handle, LPTHREAD_START_ROUTINE run, void *data) {
    *handle = CreateThread(NULL, 0, run, data, 0, NULL);
    assert(*handle != NULL);
}

static void join_thread(thread_handle handle) {
    assert(WaitForSingleObject(handle, INFINITE) == WAIT_OBJECT_0);
    assert(CloseHandle(handle));
}
#else
#include <pthread.h>
#include <stdatomic.h>
typedef pthread_t thread_id;
typedef pthread_t thread_handle;
typedef _Atomic int atomic_count;
#define THREAD_RESULT void *
#define THREAD_DONE NULL
#define current_thread() pthread_self()
#define same_thread(a, b) pthread_equal((a), (b))
#define increment_count(count) ((void)atomic_fetch_add(&(count), 1))
#define read_count(count) atomic_load(&(count))

static void start_thread(thread_handle *handle, void *(*run)(void *), void *data) {
    assert(pthread_create(handle, NULL, run, data) == 0);
}

static void join_thread(thread_handle handle) {
    assert(pthread_join(handle, NULL) == 0);
}
#endif

static atomic_count cleanups, wraps, buffers, instances, aborted;
static unsigned char *aliased;

static napi_value integer(napi_env env, int x) {
    napi_value value;
    OK(napi_create_int32(env, x, &value));
    return value;
}

static napi_value label(napi_env env) {
    napi_value value;
    OK(napi_create_string_utf8(env, "native caf\xc3\xa9", (size_t)-1, &value));
    return value;
}

static napi_value sync_values(napi_env env, napi_callback_info info) {
    static const uint16_t utf16_sample[3] = {0x2603, 0xd83d, 0xde42};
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
    OK(napi_create_string_utf16(env, utf16_sample, 3, &utf16));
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
    increment_count(wraps);
}

// NMOD-01: strict number getters must reject non-numbers with
// napi_number_expected (6) without touching the out-parameter and
// without running guest valueOf.
static napi_value probe_int32(napi_env env, napi_callback_info info) {
    napi_value arg;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &arg, NULL, NULL));
    int32_t out = -777;
    int status = napi_get_value_int32(env, arg, &out);
    return integer(env, status * 100000 + (out + 777));
}

static napi_value probe_uint32(napi_env env, napi_callback_info info) {
    napi_value arg;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &arg, NULL, NULL));
    uint32_t out = 999;
    int status = napi_get_value_uint32(env, arg, &out);
    return integer(env, status * 100000 + (int32_t)out);
}

// NMOD-03: ordinary call -> NULL new target (0); `new` -> non-NULL.
static napi_value probe_new_target(napi_env env, napi_callback_info info) {
    napi_value target = NULL;
    int status = napi_get_new_target(env, info, &target);
    assert(status == 0);
    return integer(env, target != NULL);
}

// NMOD-10: lengths above i32::MAX up to u32::MAX are accepted.
static napi_value probe_array_len(napi_env env, napi_callback_info info) {
    napi_value arg, array;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &arg, NULL, NULL));
    int64_t want = 0;
    OK(napi_get_value_int64(env, arg, &want));
    int status = napi_create_array_with_length(env, (size_t)want, &array);
    if (status != 0) return integer(env, status);
    return array;
}

// NMOD-11: non-string symbol description / error code rejected with
// napi_string_expected (3), result left NULL.
static napi_value probe_symbol_status(napi_env env, napi_callback_info info) {
    napi_value arg, out = NULL;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &arg, NULL, NULL));
    int status = napi_create_symbol(env, arg, &out);
    return integer(env, status * 10 + (out != NULL));
}

static napi_value probe_error_code_status(napi_env env, napi_callback_info info) {
    napi_value args[2], out = NULL;
    size_t argc = 2;
    OK(napi_get_cb_info(env, info, &argc, args, NULL, NULL));
    int status = napi_create_error(env, args[0], args[1], &out);
    return integer(env, status * 10 + (out != NULL));
}

// NMOD-08 churn: creating and dropping many functions/externals must
// stay callable while alive (weak-finalizer reclamation is exercised by
// the loop dropping every temporary).
static napi_value byte_at_one(napi_env env, napi_callback_info info);
static napi_value make_fn(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value fn_value;
    OK(napi_create_function(env, "churn", NAPI_AUTO_LENGTH, byte_at_one, NULL, &fn_value));
    return fn_value;
}

static napi_value make_external(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value value;
    OK(napi_create_external(env, NULL, NULL, NULL, &value));
    return value;
}

static napi_value cb_info(napi_env env, napi_callback_info info) {
    // Count-only query must write the full `size_t` width (napi.h declares
    // `size_t *argc`), clearing any pre-existing upper bits.
#if SIZE_MAX > 0xFFFFFFFFu
    size_t argc = (size_t)0xDEADBEEFCAFEBABEull;
#else
    size_t argc = (size_t)0xDEADBEEF;
#endif
    OK(napi_get_cb_info(env, info, &argc, NULL, NULL, NULL));
    assert(argc == 3);
    // A bounded copy may not write past the caller's capacity.
    size_t capacity = 2;
    napi_value argv[2];
    OK(napi_get_cb_info(env, info, &capacity, argv, NULL, NULL));
    assert(capacity == 3);
    assert(argv[0] != NULL && argv[1] != NULL);
    return integer(env, (int32_t)(argc + capacity));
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
    increment_count(buffers);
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

static napi_value last_error(napi_env env, napi_callback_info info) {
    (void)info;
    napi_value text;
    int64_t number;
    OK(napi_create_string_utf8(env, "not a number", (size_t)-1, &text));
    // A failing call stores its exact status. Reading it back immediately must
    // not clear `last_error` on entry.
    int status = napi_get_value_int64(env, text, &number);
    assert(status == 6); // napi_number_expected
    const napi_extended_error_info *error = NULL;
    OK(napi_get_last_error_info(env, &error));
    assert(error != NULL && error->error_code == status);
    assert(error->error_message != NULL);
    return integer(env, error->error_code);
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
    thread_id owner;
    napi_async_work work;
    napi_deferred deferred;
    int result;
};

static void execute(napi_env env, void *data) {
    struct work *job = data;
    assert(!same_thread(job->owner, current_thread()));
    napi_value invalid;
    assert(napi_get_undefined(env, &invalid) == 23);
    job->result = 73;
}

static void complete(napi_env env, int status, void *data) {
    struct work *job = data;
    assert(same_thread(job->owner, current_thread()));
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
    job->owner = current_thread();
    OK(napi_create_promise(env, &job->deferred, &promise));
    OK(napi_create_async_work(env, NULL, label(env), execute, complete, job, &job->work));
    OK(napi_queue_async_work(env, job->work));
    return promise;
}

struct thread {
    thread_id owner;
    thread_handle worker;
    napi_threadsafe_function function;
};

static THREAD_RESULT produce(void *data) {
    struct thread *thread = data;
    assert(!same_thread(thread->owner, current_thread()));
    OK(napi_call_threadsafe_function(thread->function, NULL, 0));
    OK(napi_release_threadsafe_function(thread->function, 0));
    return THREAD_DONE;
}

static void consume(napi_env env, napi_value cb, void *context, void *unused) {
    (void)unused;
    struct thread *thread = context;
    assert(same_thread(thread->owner, current_thread()));
    napi_value recv, value = integer(env, 99);
    OK(napi_get_undefined(env, &recv));
    OK(napi_call_function(env, recv, cb, 1, &value, NULL));
}

static void join(napi_env env, void *data, void *hint) {
    (void)env; (void)hint;
    struct thread *thread = data;
    join_thread(thread->worker);
    free(thread);
}

static napi_value threadsafe(napi_env env, napi_callback_info info) {
    napi_value cb;
    size_t argc = 1;
    OK(napi_get_cb_info(env, info, &argc, &cb, NULL, NULL));
    struct thread *thread = calloc(1, sizeof(*thread));
    assert(thread != NULL);
    thread->owner = current_thread();
    OK(napi_create_threadsafe_function(env, cb, NULL, label(env), 1, 1,
                                      thread, join, thread, consume, &thread->function));
    start_thread(&thread->worker, produce, thread);
    return NULL;
}

static void consume_aborted(napi_env env, napi_value cb, void *context, void *data) {
    (void)context; (void)data;
    assert(env == NULL && cb == NULL);
    increment_count(aborted);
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
    OK(napi_set_element(env, array, 0, integer(env, read_count(cleanups))));
    OK(napi_set_element(env, array, 1, integer(env, read_count(wraps))));
    OK(napi_set_element(env, array, 2, integer(env, read_count(buffers))));
    OK(napi_set_element(env, array, 3, integer(env, read_count(instances))));
    OK(napi_set_element(env, array, 4, integer(env, read_count(aborted))));
    return array;
}

static void cleanup(void *data) {
    (void)data;
    increment_count(cleanups);
}

static void instance(napi_env env, void *data, void *hint) {
    (void)data; (void)hint;
    assert(env != NULL);
    increment_count(instances);
}

VAEL_NAPI_EXPORT int32_t node_api_module_get_api_version_v1(void) {
    return 1;
}

VAEL_NAPI_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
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
        METHOD("cbInfo", cb_info), METHOD("lastError", last_error),
        METHOD("probeInt32", probe_int32), METHOD("probeUint32", probe_uint32),
        METHOD("probeNewTarget", probe_new_target), METHOD("probeArrayLen", probe_array_len),
        METHOD("probeSymbol", probe_symbol_status),
        METHOD("probeErrorCode", probe_error_code_status),
        METHOD("makeFn", make_fn), METHOD("makeExternal", make_external),
    };
    OK(napi_define_properties(env, exports, sizeof(methods)/sizeof(*methods), methods));
    return exports;
}
