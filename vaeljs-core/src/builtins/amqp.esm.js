// The `amqp` built-in module as seen by `import ... from "vael:amqp"`.
//
// The implementation lives in `vael.js`, which the runtime evaluates once per
// realm when `vael-amqp` is enabled, and calls private host ops registered by
// `vaeljs-core/src/messaging.rs`. This file only re-exports the public values so
// every named export shares identity with `Vael.getBuiltInModule("vael:amqp")`.
const amqp = Vael.getBuiltInModule("vael:amqp");

export const AmqpError = amqp.AmqpError;
export const connect = amqp.connect;
