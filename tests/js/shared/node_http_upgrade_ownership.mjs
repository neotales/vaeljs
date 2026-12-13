import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { connect } from "node:net";
import { setTimeout as delay } from "node:timers/promises";

const host = "127.0.0.1";
const ordinaryRequest = "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
const upgradeRequest = "GET /echo HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive,\tUpgrade\r\nUpgrade: echo/1, echo\r\nContent-Length: 0\r\n\r\n";
const switching = "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo/1\r\n\r\n";

const server = createServer((req, res) => server.emit("test:request", req, res));
server.listen(0, host);
await once(server, "listening");
const port = server.address().port;
const clients = new Set();
let upgradedSocket;
let finished = false;

function openClient() {
    const client = connect(port, host);
    clients.add(client);
    return client;
}

async function exercise() {
    const request = once(server, "test:request");
    const upgrade = once(server, "upgrade");
    const client = openClient();
    let wire = "";
    let received101;
    let receivedWorld;
    const helloSent = new Promise((resolve) => { received101 = resolve; });
    const world = new Promise((resolve) => { receivedWorld = resolve; });
    client.on("data", (chunk) => {
        wire += chunk.toString();
        if (received101 && wire.includes(switching)) {
            client.write("hello", received101);
            received101 = null;
        }
        if (wire.endsWith("world")) receivedWorld();
    });
    await once(client, "connect");
    client.write(ordinaryRequest + upgradeRequest);
    const [req, res] = await request;
    assert.equal(req.url, "/");
    // Make sure the next request is already on the transport before finishing the first.
    while (req.socket.bytesRead < ordinaryRequest.length + upgradeRequest.length) {
        if (finished) return;
        await delay(1);
    }
    res.end("ordinary");
    const [upgradeReq, socket, head] = await upgrade;
    upgradedSocket = socket;
    assert.equal(upgradeReq.url, "/echo");
    assert.equal(head.length, 0);
    socket.write(switching);
    await helloSent;
    // Attach the protocol consumer only after the peer has sent post-101 bytes.
    await delay(30);
    let input = "";
    socket.on("data", (chunk) => {
        input += chunk.toString();
        if (input === "hello") socket.write("world");
        if (input === "helloagain") socket.end("done");
    });
    await world;
    assert.equal(input, "hello");
    assert.ok(wire.includes("ordinary"));
    assert.ok(wire.indexOf("ordinary") < wire.indexOf(switching));

    const nextRequest = once(server, "test:request");
    const ordinary = openClient();
    const ordinaryClosed = once(ordinary, "close");
    await once(ordinary, "connect");
    ordinary.write(ordinaryRequest);
    const [nextReq] = await nextRequest;
    const ordinaryServerClosed = once(nextReq.socket, "close");
    server.closeAllConnections();
    assert.equal(upgradedSocket.destroyed, false);
    await ordinaryServerClosed;
    await ordinaryClosed;

    const closed = once(client, "close");
    client.write("again");
    await closed;
    assert.equal(input, "helloagain");
    assert.ok(wire.endsWith("worlddone"));
}

let timeout;
try {
    await Promise.race([
        exercise(),
        new Promise((_, reject) => {
            timeout = setTimeout(() => reject(new Error("Pipelined HTTP upgrade timed out")), 5000);
        }),
    ]);
} finally {
    finished = true;
    clearTimeout(timeout);
    upgradedSocket?.destroy();
    for (const client of clients) client.destroy();
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
}
