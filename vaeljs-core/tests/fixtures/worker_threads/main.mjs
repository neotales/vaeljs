import { Worker, isMainThread } from "node:worker_threads";

if (!isMainThread) {
    throw new Error("the worker_threads fixture must run on the main thread");
}

function nextMessage(worker) {
    return new Promise((resolve, reject) => {
        worker.once("message", resolve);
        worker.once("error", reject);
    });
}

const worker = new Worker(import.meta.url.replace(/\/main\.mjs$/, "/echo.mjs"), {
    workerData: { n: 7 },
    name: "vael-echo",
});

const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const ready = await nextMessage(worker);
if (ready.kind !== "ready" || ready.n !== 7 || ready.threadId === 0) {
    throw new Error(`unexpected ready payload: ${JSON.stringify(ready)}`);
}

worker.postMessage({ hello: ["world", 1, true], nested: { map: 2 } });
const echo = await nextMessage(worker);
if (
    echo.kind !== "echo" ||
    echo.value.hello[0] !== "world" ||
    echo.value.hello[1] !== 1 ||
    echo.value.hello[2] !== true ||
    echo.value.nested.map !== 2
) {
    throw new Error(`unexpected echo payload: ${JSON.stringify(echo)}`);
}

worker.postMessage("quit");
const bye = await nextMessage(worker);
if (bye.kind !== "bye") {
    throw new Error(`unexpected bye payload: ${JSON.stringify(bye)}`);
}

const exitCode = await workerExited;
if (exitCode !== 0) {
    throw new Error(`worker exited with ${exitCode}`);
}
