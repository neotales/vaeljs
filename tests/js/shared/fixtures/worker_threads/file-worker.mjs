// Worker entry used by `tests/js/shared/node_worker_threads.test.js` to prove
// that both a filesystem path and a `file:` URL run the same module on a
// worker thread. It waits for an explicit start message so the parent can
// attach listeners before the worker replies.
import { parentPort } from "node:worker_threads";

parentPort.onmessage = (event) => {
    const message = event.data;
    if (message && message.type === "run") {
        parentPort.postMessage({ ran: import.meta.url });
        parentPort.close();
    }
};
