import assert from "node:assert/strict";
import { once } from "node:events";
import { Worker } from "node:worker_threads";
import { runInThisContext } from "node:vm";

// The ready signal is sent from inside timed VM execution, not before it.
// Use a long enough deadline to prove termination, not timeout, ends the run.
const worker = new Worker(`
    import { parentPort } from "node:worker_threads";
    import { runInThisContext } from "node:vm";
    globalThis.runInnerVm = () => runInThisContext("signalEnteredVm(); for (;;) {}", { timeout: 3000 });
    globalThis.signalEnteredVm = () => parentPort.postMessage("entered");
    try {
        runInThisContext("runInnerVm()", { timeout: 10000 });
    } catch (err) {
        parentPort.postMessage(err.code);
    }
`, { eval: true });
const messages = [];
worker.on("message", (message) => messages.push(message));
assert.deepEqual(await once(worker, "message"), ["entered"]);
assert.equal(await worker.terminate(), 1);
assert.deepEqual(messages, ["entered"]);
assert.equal(runInThisContext("1+1"), 2);
