// Exercise the exact private fallback on both engines. Lite's public
// MessageChannel selects native transferable ports and bypasses this branch.
import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { AsyncLocalStorage } from "node:async_hooks";

export function createLocalMessageChannel() {
    const source = readFileSync(fileURLToPath(new URL(
        "../../../vaeljs-node-core/src/js/channels.js", import.meta.url,
    )), "utf8");
    const bindings = {
        fnCallBind: (fn) => Function.prototype.call.bind(fn),
        objectCreate: Object.create,
        objectFreeze: Object.freeze,
        objectDefineProperty: Object.defineProperty,
        getOwnPropertyDescriptor: Object.getOwnPropertyDescriptor,
        getPrototypeOf: Object.getPrototypeOf,
        defineDataProp: (o, k, v) => Object.defineProperty(o, k, {
            value: v, writable: true, configurable: true,
        }),
        bootProtos: null,
        host: {},
        bindAsyncContinuation: (fn) => AsyncLocalStorage.bind(fn),
        makeError: Error,
        makeTypeError: TypeError,
        makeNodeError: (Ctor, code, message) => Object.assign(new Ctor(message), { code }),
        ownOpt: (o, k) => Object.hasOwn(o, k) ? o[k] : undefined,
        arrayIsArray: Array.isArray,
        numberIsInteger: Number.isInteger,
    };
    const channels = new Function(...Object.keys(bindings), source + "\nreturn _channels;")(
        ...Object.values(bindings),
    );
    channels.setWtTransportHooks({
        prepareWorkerValue: (value) => ({ cloned: value, detach() {} }),
        measureWorkerValue: () => 16,
    });
    const workerSource = readFileSync(fileURLToPath(new URL(
        "../../../vaeljs-node-core/src/js/worker_threads.js", import.meta.url,
    )), "utf8");
    const receiveSource = workerSource.slice(
        workerSource.indexOf("    function receiveMessageOnPort("),
        workerSource.indexOf("    function markAsUncloneable("),
    );
    const receiveMessageOnPort = new Function("channels", `
        const { isMessagePortBrand, lookupPortState, workerQueueShift } = channels;
        const makeTypeError = TypeError;
        const hostPortReceive = null;
        ${receiveSource}
        return receiveMessageOnPort;
    `)(channels);
    const { port1, port2 } = new channels.MessageChannel();
    return { port1, port2, receiveMessageOnPort };
}
