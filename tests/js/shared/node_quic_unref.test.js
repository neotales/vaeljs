// NQUIC-20: the unref-exit fixture must actually run under the
// `*.test.{js,ts}` glob. This test spawns the standalone fixture with the
// current interpreter and requires it to exit 0 on its own (a refed
// session/endpoint would pin the process until the timeout kills it),
// then repeats the scenario inline as a shape check.
import test from "vael:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import process from "node:process";
import { connect, listen } from "node:quic";
import { readTextFileSync } from "vael:fs";
import { fileURLToPath } from "node:url";

const fixtureRoot = fileURLToPath(new URL("./fixtures/quic/", import.meta.url));
const fixturePath = fixtureRoot + "unref-exit.mjs";
const certs = [readTextFileSync(fixtureRoot + "server.pem")];
const keys = [readTextFileSync(fixtureRoot + "server.key")];
const ca = [readTextFileSync(fixtureRoot + "ca.pem")];

test("node:quic unref fixture exits on its own under the test glob", async () => {
    const exited = new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [fixturePath], {
            stdio: ["ignore", "pipe", "pipe"],
        });
        let stdout = "";
        let stderr = "";
        const timer = setTimeout(() => {
            child.kill("SIGKILL");
            reject(new Error(`unref-exit fixture did not exit within 20s (stdout=${stdout} stderr=${stderr})`));
        }, 20000);
        child.stdout.on("data", (chunk) => {
            stdout += chunk;
        });
        child.stderr.on("data", (chunk) => {
            stderr += chunk;
        });
        child.on("error", (error) => {
            clearTimeout(timer);
            reject(error);
        });
        child.on("exit", (code, signal) => {
            clearTimeout(timer);
            resolve({ code, signal, stdout, stderr });
        });
    });
    const { code, signal, stdout } = await exited;
    assert.strictEqual(signal, null);
    assert.strictEqual(code, 0, `unref-exit fixture must exit 0, stdout=${stdout}`);
    assert.match(stdout, /UNREF_EXIT_OK/);
});

test("node:quic unref session and endpoint do not pin the inline flow", async () => {
    const endpoint = await listen(
        (session) => {
            session.on("error", () => {});
            session.on("stream", (stream) => {
                stream.on("error", () => {});
                stream.on("data", (chunk) => stream.write(chunk));
                stream.on("end", () => stream.end());
            });
        },
        { address: "127.0.0.1:0", alpn: "vael-quic-unref-inline", certs, keys },
    );
    const session = await connect(endpoint.address, {
        alpn: "vael-quic-unref-inline",
        ca,
        servername: "localhost",
    });
    session.on("error", () => {});
    await session.opened;
    const stream = await session.openStream({ body: "unref" });
    for await (const _chunk of stream) break;
    session.unref();
    endpoint.unref();
    // Everything is intentionally left open but unref'd. If ref accounting
    // regresses, the test runner process hangs and CI times out — that is
    // the regression this test exists to catch.
    assert.strictEqual(session.closed, false);
});
