import { isMainThread, parentPort, threadId, workerData } from "node:worker_threads";

if (isMainThread) {
    throw new Error("echo worker must never run on the main thread");
}
if (threadId === 0 || threadId === undefined) {
    throw new Error("worker threadId must be nonzero");
}

parentPort.postMessage({ kind: "ready", threadId, n: workerData.n });
parentPort.on("message", (message) => {
    if (message === "quit") {
        parentPort.postMessage({ kind: "bye" });
        parentPort.close();
        return;
    }
    parentPort.postMessage({ kind: "echo", value: message });
});
