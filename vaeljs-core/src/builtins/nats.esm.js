// The `nats` built-in module as seen by `import ... from "vael:nats"`.
//
// The implementation lives in `vael.js`, which the runtime evaluates once per
// realm when `vael-nats` is enabled, and calls private host ops registered by
// `vaeljs-core/src/messaging.rs`. This file only re-exports the public values so
// every named export shares identity with `Vael.getBuiltInModule("vael:nats")`.
const nats = Vael.getBuiltInModule("vael:nats");

export const NatsError = nats.NatsError;
export const connect = nats.connect;
