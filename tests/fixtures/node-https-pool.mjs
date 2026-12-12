// Both Rust harnesses provide the loopback certificate and its test key.
import assert from "node:assert/strict";
import { once } from "node:events";
import https from "node:https";

let connections = 0;
const server = https.createServer({ cert, key }, (_req, res) => {
    res.setHeader("content-length", "2");
    res.end("ok");
});
server.on("secureConnection", (socket) => {
    assert.equal(socket.authorized, false);
    // Identity rejection and Agent.destroy() can abort without close_notify.
    socket.on("error", error => {
        assert.ok(["EIO", "ECONNRESET", "ECONNABORTED", "EPIPE"].includes(error.code), error.code);
    });
    connections++;
});
await once(server.listen(0, "127.0.0.1"), "listening");
const agent = new https.Agent({ keepAlive: true, ca: cert });
const address = { host: "127.0.0.1", port: server.address().port, agent };
assert.equal(typeof agent.getName({ checkServerIdentity() {} }), "string");

async function get(policy) {
    const req = https.get({ ...address, ...policy });
    const [res] = await once(req, "response");
    const drained = once(res, "end");
    res.resume();
    await drained;
    assert.equal(res.statusCode, 200);
    return req.reusedSocket;
}

try {
    assert.equal(await get({ ca: undefined }), false);
    assert.equal(await get({}), true);
    assert.equal(connections, 1);
    // A different CA policy must perform a handshake instead of inheriting
    // trust from the agent's already-pooled and authorized connection.
    await assert.rejects(get({ ca: "" }));
    assert.equal(connections, 1);

    const deny = Object.assign(new Error("rejected by identity policy"), { code: "TEST_IDENTITY" });
    await assert.rejects(get({ checkServerIdentity: (identity) => {
        assert.equal(identity, "127.0.0.1");
        return deny;
    } }), { code: deny.code });

    let checked = 0;
    const allow = { checkServerIdentity: () => { checked++; } };
    assert.equal(await get(allow), false);
    assert.equal(await get(allow), false);
    assert.equal(checked, 2);
    assert.equal(await get({}), true);
} finally {
    agent.destroy();
    await new Promise(resolve => server.close(resolve));
}
