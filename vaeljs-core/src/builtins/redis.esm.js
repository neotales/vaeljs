// The `redis` built-in module as seen by `import ... from "vael:redis"`.
//
// The implementation lives in `vael.js`, which the runtime evaluates once per
// realm when `vael-redis` is enabled, and calls private host ops registered by
// `vaeljs-core/src/messaging.rs`. This file only re-exports the public values so
// every named export shares identity with `Vael.getBuiltInModule("vael:redis")`.
const redis = Vael.getBuiltInModule("vael:redis");

export const RedisError = redis.RedisError;
export const connect = redis.connect;
