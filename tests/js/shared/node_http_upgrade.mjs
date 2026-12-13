import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { createServer } from "node:http";
import { connect } from "node:net";

const host = "127.0.0.1";
const request = "GET /socket HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive, uPgRaDe\r\nUpgrade: websocket\r\n\r\n";
const response = "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n";
const first = Buffer.from([0x82, 0x81, 0, 0, 0, 0, 0xff]); // masked binary frame
const next = Buffer.from([0x82, 0x81, 0, 0, 0, 0, 0xfe]);
const reply = Buffer.from([0x82, 1, 0xfd]); // unmasked binary frame

let requests = 0;
const server = createServer((_req, res) => {
    requests++;
    res.setHeader("Content-Length", "13");
    res.end("ordinary HTTP");
});
// Observe what actually arrived in the same read as the end of the headers;
// the TCP sender's write boundaries alone don't tell us what should be in head.
const expectedHeads = new WeakMap();
server.prependListener("connection", (socket) => {
    let input = Buffer.alloc(0);
    function observe(chunk) {
        input = Buffer.concat([input, chunk]);
        const end = input.indexOf("\r\n\r\n");
        if (end < 0) return;
        expectedHeads.set(socket, input.subarray(end + 4));
        socket.removeListener("data", observe);
    }
    socket.prependListener("data", observe);
});
let upgrades = 0;
function acceptUpgrade(req, socket, head) {
    upgrades++;
    assert.equal(req.method, "GET");
    assert.equal(req.url, "/socket");
    assert.equal(req.headers.upgrade, "websocket");
    assert.equal(req.socket, socket);
    assert.ok(Buffer.isBuffer(head));
    assert.equal(socket.listenerCount("data"), 0, "HTTP data listener must be detached");
    assert.equal(socket.listenerCount("end"), 0, "HTTP end listener must be detached");
    assert.equal(socket.listenerCount("error"), 0, "HTTP error listener must be detached");
    assert.deepEqual(head, expectedHeads.get(socket));
    let received = head;
    socket.on("data", (chunk) => {
        received = Buffer.concat([received, chunk]);
        // TCP may split a single write; only bytes read with the headers go in head.
        if (received.length >= first.length + next.length) {
            assert.deepEqual(received, Buffer.concat([first, next]));
            socket.end(reply);
        }
    });
    socket.write(response);
}

await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, host, resolve);
});
const port = server.address().port;
const deadline = setTimeout(() => {
    server.closeAllConnections();
    server.close();
    throw new Error("HTTP upgrade test timed out");
}, 5000);

function exchange(bytes, upgrade) {
    return new Promise((resolve, reject) => {
        const socket = connect(port, host, () => socket.write(bytes));
        let received = Buffer.alloc(0);
        let sentNext = false;
        socket.on("data", (chunk) => {
            received = Buffer.concat([received, chunk]);
            if (upgrade && !sentNext && received.length >= response.length) {
                assert.equal(received.subarray(0, response.length).toString(), response);
                sentNext = true;
                socket.write(next);
            }
        });
        socket.once("error", reject);
        socket.once("close", () => resolve(received));
    });
}

try {
    // An Upgrade header alone should continue through the HTTP request path.
    const ordinary = await exchange(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nUpgrade: websocket\r\n\r\n",
        false,
    );
    assert.match(ordinary.toString(), /^HTTP\/1\.1 200 /);
    assert.match(ordinary.toString(), /ordinary HTTP$/);
    const rejected = [
        ["HTTP/1.0", "Upgrade", "websocket", ""],
        ["HTTP/1.1", "Upgrade", "websocket", "Content-Length: 5\r\n\r\nhello"],
        ["HTTP/1.1", "Upgrade", "websocket", "Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n"],
        ["HTTP/1.1", "keep-alive,\xa0Upgrade", "websocket", ""],
        ["HTTP/1.1", "bad token, Upgrade", "websocket", ""],
        ["HTTP/1.1", "Upgrade", "websocket/", ""],
        ["HTTP/1.1", "Upgrade", "websocket / 1", ""],
        ["HTTP/1.1", "Upgrade", "", ""],
    ];
    function unexpectedUpgrade(_req, socket) {
        upgrades++;
        socket.destroy();
    }
    server.on("upgrade", unexpectedUpgrade);
    for (const [version, connection, protocol, framing] of rejected) {
        const suffix = framing || "\r\n";
        const message = `GET /socket ${version}\r\nHost: localhost\r\nConnection: ${connection}\r\nUpgrade: ${protocol}\r\n${suffix}`;
        const bad = await exchange(Buffer.from(message, "latin1"), false);
        assert.match(bad.toString(), /^HTTP\/1\.1 400 /);
        assert.equal(upgrades, 0);
        assert.equal(requests, 1);
    }
    server.removeListener("upgrade", unexpectedUpgrade);
    server.once("upgrade", acceptUpgrade);
    const upgraded = await exchange(Buffer.concat([Buffer.from(request), first]), true);
    assert.deepEqual(upgraded, Buffer.concat([Buffer.from(response), reply]));
    // The once listener is gone: the next valid upgrade is closed, not parsed as a request.
    assert.equal((await exchange(request, false)).length, 0);
    assert.equal(upgrades, 1);
    assert.equal(requests, 1);
} finally {
    clearTimeout(deadline);
    await new Promise((resolve) => server.close(resolve));
}
