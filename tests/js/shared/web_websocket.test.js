import test from "vael:test";
import assert from "node:assert/strict";
import { createServer } from "node:net";
import { Buffer } from "node:buffer";
import process from "node:process";
import { EventEmitter } from "node:events";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const TIMEOUT_MS = 8000;

function withTimeout(promise, label, timeoutMs) {
    let timer = null;
    const timeout = new Promise((_resolve, reject) => {
        timer = setTimeout(() => reject(new Error("timed out waiting for " + label)), timeoutMs === undefined ? TIMEOUT_MS : timeoutMs);
    });
    return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

// The engines' node:crypto refuses sha1, so the test server uses a
// compact pure-JS SHA-1 (validated against the RFC 6455 example below).
function sha1Base64(text) {
    const bytes = [];
    for (let i = 0; i < text.length; i++) bytes.push(text.charCodeAt(i) & 0xff);
    const totalBits = bytes.length * 8;
    bytes.push(0x80);
    while (bytes.length % 64 !== 56) bytes.push(0);
    for (let shift = 56; shift >= 0; shift -= 8) {
        bytes.push(Math.floor(totalBits / Math.pow(2, shift)) & 0xff);
    }
    let h0 = 0x67452301;
    let h1 = 0xefcdab89;
    let h2 = 0x98badcfe;
    let h3 = 0x10325476;
    let h4 = 0xc3d2e1f0;
    const w = new Int32Array(80);
    const rotl = (x, n) => (x << n) | (x >>> (32 - n));
    for (let block = 0; block < bytes.length; block += 64) {
        for (let i = 0; i < 16; i++) {
            const o = block + i * 4;
            w[i] = (bytes[o] << 24) | (bytes[o + 1] << 16) | (bytes[o + 2] << 8) | bytes[o + 3];
        }
        for (let i = 16; i < 80; i++) w[i] = rotl(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
        let a = h0;
        let b = h1;
        let c = h2;
        let d = h3;
        let e = h4;
        for (let i = 0; i < 80; i++) {
            let f;
            let k;
            if (i < 20) { f = (b & c) | ((~b) & d); k = 0x5a827999; }
            else if (i < 40) { f = b ^ c ^ d; k = 0x6ed9eba1; }
            else if (i < 60) { f = (b & c) | (b & d) | (c & d); k = 0x8f1bbcdc; }
            else { f = b ^ c ^ d; k = 0xca62c1d6; }
            const temp = (rotl(a, 5) + f + e + k + w[i]) | 0;
            e = d;
            d = c;
            c = rotl(b, 30);
            b = a;
            a = temp;
        }
        h0 = (h0 + a) | 0;
        h1 = (h1 + b) | 0;
        h2 = (h2 + c) | 0;
        h3 = (h3 + d) | 0;
        h4 = (h4 + e) | 0;
    }
    const out = Buffer.alloc(20);
    const words = [h0, h1, h2, h3, h4];
    for (let i = 0; i < 5; i++) out.writeUInt32BE(words[i] >>> 0, i * 4);
    return out.toString("base64");
}

function acceptFor(key) {
    return sha1Base64(key + GUID);
}

function serverFrame(options) {
    const fin = options.fin !== false;
    const opcode = options.opcode === undefined ? 1 : options.opcode;
    const payload = Buffer.from(options.payload || []);
    const rsv = options.rsv || 0;
    const masked = options.masked === true;
    const maskKey = Buffer.from([0x37, 0xfa, 0x21, 0x3d]);
    let headerLen = 2;
    if (payload.length >= 126 && payload.length <= 65535) headerLen += 2;
    else if (payload.length > 65535) headerLen += 8;
    if (masked) headerLen += 4;
    const frame = Buffer.alloc(headerLen + payload.length);
    frame[0] = (fin ? 0x80 : 0) | (rsv << 4) | opcode;
    let offset = 1;
    const maskBit = masked ? 0x80 : 0;
    if (payload.length < 126) {
        frame[offset++] = maskBit | payload.length;
    } else if (payload.length <= 65535) {
        frame[offset++] = maskBit | 126;
        frame.writeUInt16BE(payload.length, offset);
        offset += 2;
    } else {
        frame[offset++] = maskBit | 127;
        frame.writeBigUInt64BE(BigInt(payload.length), offset);
        offset += 8;
    }
    if (masked) {
        maskKey.copy(frame, offset);
        offset += 4;
        for (let i = 0; i < payload.length; i++) {
            frame[offset++] = payload[i] ^ maskKey[i & 3];
        }
    } else {
        payload.copy(frame, offset);
    }
    return frame;
}

class TestWsServer {
    constructor(options = {}) {
        this.options = options;
        this.sessions = [];
        this.sessionWaiters = [];
        const onConnection = (socket) => this.onConnection(socket);
        this.server = options.allowHalfOpen
            ? createServer({ allowHalfOpen: true }, onConnection)
            : createServer(onConnection);
        this.port = 0;
    }

    async listen() {
        await new Promise((resolve, reject) => {
            this.server.once("error", reject);
            this.server.listen(0, "127.0.0.1", resolve);
        });
        this.port = this.server.address().port;
        return this;
    }

    waitSession() {
        if (this.sessions.length > 0) return Promise.resolve(this.sessions[0]);
        return withTimeout(new Promise((resolve) => {
            this.sessionWaiters.push(resolve);
        }), "server session");
    }

    onConnection(socket) {
        const session = {
            socket,
            requestText: "",
            buffer: Buffer.alloc(0),
            frames: [],
            frameWaiters: [],
            handshakeDone: false,
            serverCloseSent: false,
        };
        this.sessions.push(session);
        const waiters = this.sessionWaiters.splice(0);
        for (const resolve of waiters) resolve(session);
        socket.on("data", (chunk) => this.onData(session, chunk));
        socket.on("error", () => {});
        socket.on("close", () => {});
    }

    onData(session, chunk) {
        session.buffer = Buffer.concat([session.buffer, chunk]);
        if (!session.handshakeDone) {
            const marker = session.buffer.indexOf("\r\n\r\n");
            if (marker === -1) return;
            session.requestText = session.buffer.subarray(0, marker).toString("latin1");
            const leftover = session.buffer.subarray(marker + 4);
            session.buffer = Buffer.from(leftover);
            session.handshakeDone = true;
            const opts = this.options;
            if (opts.holdHandshake) return;
            if (opts.rawHandshake !== undefined) {
                const response = typeof opts.rawHandshake === "function"
                    ? opts.rawHandshake(session.requestText, session)
                    : opts.rawHandshake;
                if (response) session.socket.write(response);
                this.drainFrames(session);
                return;
            }
            session.socket.write(this.buildResponse(session.requestText, leftover));
            this.drainFrames(session);
            return;
        }
        this.drainFrames(session);
    }

    buildResponse(requestText, _leftover) {
        const opts = this.options;
        const keyMatch = /sec-websocket-key:\s*([^\r\n]+)/i.exec(requestText);
        const key = keyMatch ? keyMatch[1].trim() : "";
        let accept = acceptFor(key);
        if (opts.badAccept) accept = "AAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let head = (opts.statusLine || "HTTP/1.1 101 Switching Protocols") + "\r\n"
            + "Upgrade: websocket\r\n"
            + "Connection: Upgrade\r\n"
            + "Sec-WebSocket-Accept: " + accept + "\r\n";
        if (opts.extensions) {
            head += "Sec-WebSocket-Extensions: permessage-deflate\r\n";
        }
        if (opts.selectProtocol) {
            head += "Sec-WebSocket-Protocol: " + opts.selectProtocol + "\r\n";
        }
        if (opts.extraHeaders) {
            for (const line of opts.extraHeaders) head += line + "\r\n";
        }
        head += "\r\n";
        const headBuffer = Buffer.from(head, "latin1");
        if (opts.pipelineFrame) {
            return Buffer.concat([headBuffer, opts.pipelineFrame]);
        }
        return headBuffer;
    }

    drainFrames(session) {
        for (;;) {
            const frame = this.tryParseFrame(session);
            if (frame === null) return;
            session.frames.push(frame);
            const waiters = session.frameWaiters.splice(0);
            for (const waiter of waiters) {
                if (waiter.predicate(frame)) waiter.resolve(frame);
                else session.frameWaiters.push(waiter);
            }
            this.onClientFrame(session, frame);
        }
    }

    tryParseFrame(session) {
        const buf = session.buffer;
        if (buf.length < 2) return null;
        const b0 = buf[0];
        const b1 = buf[1];
        const fin = (b0 & 0x80) !== 0;
        const opcode = b0 & 0x0f;
        const masked = (b1 & 0x80) !== 0;
        let offset = 2;
        let lenCode = b1 & 0x7f;
        let payloadLen = lenCode;
        if (lenCode === 126) {
            if (buf.length < offset + 2) return null;
            payloadLen = buf.readUInt16BE(offset);
            offset += 2;
        } else if (lenCode === 127) {
            if (buf.length < offset + 8) return null;
            payloadLen = Number(buf.readBigUInt64BE(offset));
            offset += 8;
        }
        let maskKey = null;
        if (masked) {
            if (buf.length < offset + 4) return null;
            maskKey = buf.subarray(offset, offset + 4);
            offset += 4;
        }
        if (buf.length < offset + payloadLen) return null;
        const rawPayload = buf.subarray(offset, offset + payloadLen);
        let payload;
        if (masked) {
            payload = Buffer.alloc(payloadLen);
            for (let i = 0; i < payloadLen; i++) {
                payload[i] = rawPayload[i] ^ maskKey[i & 3];
            }
        } else {
            payload = Buffer.from(rawPayload);
        }
        session.buffer = Buffer.from(buf.subarray(offset + payloadLen));
        return { fin, opcode, masked, payload };
    }

    onClientFrame(session, frame) {
        const opts = this.options;
        if (frame.opcode === 0x8) {
            if (opts.echoClose !== false) {
                session.socket.write(serverFrame({ opcode: 0x8, payload: frame.payload }));
                const socket = session.socket;
                setTimeout(() => {
                    try { socket.end(); } catch (_err) {}
                }, 10);
            }
            return;
        }
        if (opts.closeOnFirstData && !session.serverCloseSent && (frame.opcode === 0x1 || frame.opcode === 0x2)) {
            session.serverCloseSent = true;
            session.socket.write(serverFrame({
                opcode: 0x8,
                payload: Buffer.concat([Buffer.from([0x03, 0xe9]), Buffer.from("away")]),
            }));
            return;
        }
        if (opts.autoEcho && (frame.opcode === 0x1 || frame.opcode === 0x2) && frame.fin) {
            session.socket.write(serverFrame({ opcode: frame.opcode, payload: frame.payload }));
        }
    }

    waitForFrame(session, predicate, label) {
        for (const frame of session.frames) {
            if (predicate(frame)) return Promise.resolve(frame);
        }
        return withTimeout(new Promise((resolve) => {
            session.frameWaiters.push({ predicate, resolve });
        }), label || "server frame");
    }

    async close() {
        for (const session of this.sessions) {
            try { session.socket.destroy(); } catch (_err) {}
        }
        await new Promise((resolve) => {
            try {
                this.server.close(() => resolve());
            } catch (_err) {
                resolve();
            }
        });
    }
}

function opened(ws) {
    return withTimeout(new Promise((resolve, reject) => {
        ws.addEventListener("open", () => resolve(), { once: true });
        ws.addEventListener("error", () => reject(new Error("websocket error before open")), { once: true });
    }), "open");
}

function closedEvent(ws) {
    return withTimeout(new Promise((resolve) => {
        ws.addEventListener("close", (event) => resolve(event), { once: true });
    }), "close event");
}

function nextMessage(ws) {
    return withTimeout(new Promise((resolve) => {
        ws.addEventListener("message", (event) => resolve(event), { once: true });
    }), "message");
}

async function connectClient(server, urlPath = "/", protocols) {
    const ws = protocols === undefined
        ? new WebSocket("ws://127.0.0.1:" + server.port + urlPath)
        : new WebSocket("ws://127.0.0.1:" + server.port + urlPath, protocols);
    const openPromise = opened(ws);
    const session = await server.waitSession();
    await openPromise;
    return { ws, session };
}

test("WebSocket global, constants, EventTarget identity, brand checks", () => {
    assert.equal(typeof WebSocket, "function");
    assert.equal(WebSocket.CONNECTING, 0);
    assert.equal(WebSocket.OPEN, 1);
    assert.equal(WebSocket.CLOSING, 2);
    assert.equal(WebSocket.CLOSED, 3);
    assert.equal(WebSocket.prototype.CONNECTING, 0);
    assert.equal(WebSocket.prototype.OPEN, 1);
    assert.equal(WebSocket.prototype.CLOSING, 2);
    assert.equal(WebSocket.prototype.CLOSED, 3);
    assert.throws(() => WebSocket("ws://127.0.0.1:9/"), TypeError);
    assert.throws(() => Reflect.apply(WebSocket, undefined, ["ws://127.0.0.1:9/"]), TypeError);

    const ws = new WebSocket("ws://127.0.0.1:9/discarded");
    assert.equal(ws instanceof EventTarget, true);
    assert.equal(ws instanceof WebSocket, true);
    assert.equal(ws.readyState, 0);
    assert.equal(ws.binaryType, "blob");
    assert.equal(ws.protocol, "");
    assert.equal(ws.extensions, "");
    assert.equal(ws.bufferedAmount, 0);
    ws.close();

    const forged = Object.create(WebSocket.prototype);
    for (const name of ["url", "readyState", "bufferedAmount", "extensions", "protocol", "binaryType", "onopen"]) {
        const desc = Object.getOwnPropertyDescriptor(WebSocket.prototype, name);
        assert.equal(typeof desc.get, "function", name + " getter exists");
        assert.throws(() => desc.get.call(forged), TypeError, name + " brand check");
    }
    assert.throws(() => WebSocket.prototype.send.call(forged, "x"), TypeError);
    assert.throws(() => WebSocket.prototype.close.call(forged), TypeError);
});

test("WebSocket URL validation and scheme normalization", async () => {
    const invalid = [
        "ftp://127.0.0.1/",
        "ws://127.0.0.1:9/#fragment",
        "ws://127.0.0.1:9/path#",
        "ws://user:pass@127.0.0.1:9/",
        "",
        "not a url",
        "ws://",
    ];
    for (const url of invalid) {
        assert.throws(
            () => new WebSocket(url),
            (err) => err && err.name === "SyntaxError",
            "rejects " + JSON.stringify(url),
        );
    }
    assert.throws(
        () => new WebSocket("ws://127.0.0.1:9/\r\nInjected: 1"),
        (err) => err && err.name === "SyntaxError",
    );
    assert.throws(() => new WebSocket(Symbol("ws")), TypeError);

    const httpWs = new WebSocket("http://127.0.0.1:9/path?q=1");
    assert.equal(httpWs.url, "ws://127.0.0.1:9/path?q=1");
    httpWs.close();
    const httpsWs = new WebSocket("https://127.0.0.1:9/path");
    assert.equal(httpsWs.url, "wss://127.0.0.1:9/path");
    httpsWs.close();
    const wsWs = new WebSocket("ws://127.0.0.1:9");
    assert.equal(wsWs.url, "ws://127.0.0.1:9/");
    wsWs.close();
});

test("WebSocket subprotocol validation", async () => {
    const badToken = (err) => err && err.name === "SyntaxError";
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", "bad proto"), badToken);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", ["chat", "chat"]), badToken);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", [""]), badToken);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", ["a,b"]), badToken);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", [Symbol("x")]), TypeError);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", 42), TypeError);
    const many = [];
    for (let i = 0; i < 33; i++) many.push("p" + i);
    assert.throws(() => new WebSocket("ws://127.0.0.1:9/", many), badToken);

    // Server omits a protocol the client required: connection must fail.
    {
        const server = await new TestWsServer().listen();
        try {
            const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/", ["chat"]);
            const closePromise = closedEvent(ws);
            let openedFlag = false;
            ws.addEventListener("open", () => { openedFlag = true; });
            const ev = await closePromise;
            assert.equal(openedFlag, false);
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
            assert.equal(ws.protocol, "");
        } finally {
            await server.close();
        }
    }
    // Server selects an unrequested protocol: connection must fail.
    {
        const server = await new TestWsServer({ selectProtocol: "other" }).listen();
        try {
            const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/", ["chat"]);
            const ev = await closedEvent(ws);
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
        } finally {
            await server.close();
        }
    }
    // Server selects a requested protocol: negotiated and visible.
    {
        const server = await new TestWsServer({ selectProtocol: "chat2" }).listen();
        try {
            const { ws } = await connectClient(server, "/", ["chat1", "chat2"]);
            assert.equal(ws.protocol, "chat2");
            ws.close(1000);
            await closedEvent(ws).catch(() => null);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket handshake request shape and text echo", async () => {
    const server2 = await new TestWsServer({ autoEcho: true, selectProtocol: "chat" }).listen();
    try {
        const { ws, session } = await connectClient(server2, "/chat?room=1", ["chat"]);
        assert.match(session.requestText, /^GET \/chat\?room=1 HTTP\/1\.1\r\n/);
        assert.match(session.requestText, /Host: 127\.0\.0\.1:\d+\r\n/);
        assert.match(session.requestText, /Upgrade: websocket\r\n/);
        assert.match(session.requestText, /Connection: Upgrade\r\n/);
        assert.match(session.requestText, /Sec-WebSocket-Version: 13\r\n/);
        assert.match(session.requestText, /Sec-WebSocket-Protocol: chat/);
        const keyMatch = /sec-websocket-key:\s*([^\r\n]+)/i.exec(session.requestText);
        assert.equal(Buffer.from(keyMatch[1].trim(), "base64").length, 16);

        const echoPromise = nextMessage(ws);
        ws.send("hello");
        const event = await echoPromise;
        assert.equal(event.type, "message");
        assert.equal(event.data, "hello");
        assert.equal(event.origin, "ws://127.0.0.1:" + server2.port);
        const received = await server2.waitForFrame(session, (f) => f.opcode === 0x1, "echo frame");
        assert.equal(received.masked, true);
        assert.equal(received.payload.toString(), "hello");
        ws.close(1000);
        const closeEv = await closedEvent(ws);
        assert.equal(closeEv.wasClean, true);
    } finally {
        await server2.close();
    }
});

test("WebSocket binary echo in arraybuffer and blob modes", async () => {
    const server = await new TestWsServer({ autoEcho: true }).listen();
    try {
        const { ws, session } = await connectClient(server);
        ws.binaryType = "arraybuffer";
        const first = nextMessage(ws);
        ws.send(new Uint8Array([1, 2, 3, 250]));
        const ev1 = await first;
        assert.equal(ev1.data instanceof ArrayBuffer, true);
        assert.deepEqual(Array.from(new Uint8Array(ev1.data)), [1, 2, 3, 250]);

        ws.binaryType = "blob";
        assert.equal(ws.binaryType, "blob");
        ws.binaryType = "invalid-value";
        assert.equal(ws.binaryType, "blob", "invalid binaryType assignment is ignored");
        const second = nextMessage(ws);
        ws.send(new Uint8Array([9, 8, 7]));
        const ev2 = await second;
        assert.equal(ev2.data instanceof Blob, true);
        assert.deepEqual(Array.from(new Uint8Array(await ev2.data.arrayBuffer())), [9, 8, 7]);

        const received = await server.waitForFrame(session, (f) => f.opcode === 0x2, "binary frame");
        assert.equal(received.masked, true);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket Blob send, TypedArray slice snapshot, FIFO ordering", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        const backing = new Uint8Array([9, 9, 1, 2, 3, 9]);
        const slice = backing.subarray(2, 5);
        ws.send(new Blob(["blob-"]));
        ws.send(slice);
        backing.fill(7);
        ws.send("tail");
        const first = await server.waitForFrame(session, (f) => f.payload.toString() === "blob-", "blob frame");
        assert.equal(first.opcode, 0x2);
        const second = await server.waitForFrame(session, (f) => f.payload.equals(Buffer.from([1, 2, 3])), "slice frame");
        assert.equal(second.opcode, 0x2);
        const third = await server.waitForFrame(session, (f) => f.payload.toString() === "tail", "tail frame");
        assert.equal(third.opcode, 0x1);
        const order = session.frames
            .filter((f) => f.opcode === 0x1 || f.opcode === 0x2)
            .map((f) => f.payload.toString("latin1"));
        assert.deepEqual(order.slice(0, 3), ["blob-", "\u0001\u0002\u0003", "tail"]);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket fragmented messages with interleaved ping", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        const textPromise = nextMessage(ws);
        session.socket.write(serverFrame({ fin: false, opcode: 0x1, payload: Buffer.from("Hel") }));
        session.socket.write(serverFrame({ opcode: 0x9, payload: Buffer.from("p!") }));
        session.socket.write(serverFrame({ fin: true, opcode: 0x0, payload: Buffer.from("lo") }));
        const pong = await server.waitForFrame(session, (f) => f.opcode === 0xa, "pong reply");
        assert.equal(pong.masked, true);
        assert.equal(pong.payload.toString(), "p!");
        const event = await textPromise;
        assert.equal(event.data, "Hello");

        ws.binaryType = "arraybuffer";
        const binPromise = nextMessage(ws);
        session.socket.write(serverFrame({ fin: false, opcode: 0x2, payload: Buffer.from([1, 2]) }));
        session.socket.write(serverFrame({ fin: true, opcode: 0x0, payload: Buffer.from([3, 4]) }));
        const binEvent = await binPromise;
        assert.deepEqual(Array.from(new Uint8Array(binEvent.data)), [1, 2, 3, 4]);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket pipelined server frame with the 101 response", async () => {
    const pipelineFrame = serverFrame({ opcode: 0x1, payload: Buffer.from("early") });
    const server = await new TestWsServer({ pipelineFrame }).listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        const messagePromise = nextMessage(ws);
        await opened(ws);
        const event = await messagePromise;
        assert.equal(event.data, "early");
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket clean close handshake and close validation", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        assert.throws(() => ws.close(1006), (err) => err.name === "InvalidAccessError");
        assert.throws(() => ws.close(2999), (err) => err.name === "InvalidAccessError");
        assert.throws(() => ws.close(5000), (err) => err.name === "InvalidAccessError");
        assert.throws(() => ws.close(999), (err) => err.name === "InvalidAccessError");
        assert.throws(() => ws.close(1000, "x".repeat(124)), (err) => err.name === "SyntaxError");
        assert.equal(ws.readyState, WebSocket.OPEN, "failed validation leaves the socket open");

        const closePromise = closedEvent(ws);
        ws.close(1000, "bye");
        assert.equal(ws.readyState, WebSocket.CLOSING);
        const sentClose = await server.waitForFrame(session, (f) => f.opcode === 0x8, "client close frame");
        assert.equal(sentClose.masked, true);
        assert.equal(sentClose.payload.readUInt16BE(0), 1000);
        assert.equal(sentClose.payload.subarray(2).toString(), "bye");
        const ev = await closePromise;
        assert.equal(ev.wasClean, true);
        assert.equal(ev.code, 1000);
        assert.equal(ev.reason, "bye");
        assert.equal(ws.readyState, WebSocket.CLOSED);
    } finally {
        await server.close();
    }
});

test("WebSocket server-initiated close and abnormal drop", async () => {
    {
        const server = await new TestWsServer().listen();
        try {
            const { ws, session } = await connectClient(server);
            const closePromise = closedEvent(ws);
            session.socket.write(serverFrame({
                opcode: 0x8,
                payload: Buffer.concat([Buffer.from([0x03, 0xe9]), Buffer.from("away")]),
            }));
            const echo = await server.waitForFrame(session, (f) => f.opcode === 0x8, "close echo");
            assert.equal(echo.masked, true);
            assert.equal(echo.payload.readUInt16BE(0), 1001);
            const ev = await closePromise;
            assert.equal(ev.wasClean, true);
            assert.equal(ev.code, 1001);
            assert.equal(ev.reason, "away");
        } finally {
            await server.close();
        }
    }
    {
        const server = await new TestWsServer().listen();
        try {
            const { ws, session } = await connectClient(server);
            let errorFired = false;
            ws.addEventListener("error", () => { errorFired = true; });
            const closePromise = closedEvent(ws);
            session.socket.destroy();
            const ev = await closePromise;
            assert.equal(errorFired, true);
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket protocol errors fail with wire close codes", async () => {
    const cases = [
        {
            name: "masked server frame",
            frame: serverFrame({ opcode: 0x1, payload: Buffer.from("hi"), masked: true }),
            wireCode: 1002,
        },
        {
            name: "non-zero RSV",
            frame: serverFrame({ opcode: 0x1, payload: Buffer.from("hi"), rsv: 1 }),
            wireCode: 1002,
        },
        {
            name: "fragmented control frame",
            frame: serverFrame({ fin: false, opcode: 0x9, payload: Buffer.from("x") }),
            wireCode: 1002,
        },
        {
            name: "invalid UTF-8 text",
            frame: serverFrame({ opcode: 0x1, payload: Buffer.from([0xff, 0xfe]) }),
            wireCode: 1007,
        },
        {
            name: "oversized declared frame",
            frame: Buffer.from([0x82, 0x7f, 0, 0, 0, 0, 0x01, 0x40, 0x00, 0x00]),
            wireCode: 1009,
        },
    ];
    for (const testCase of cases) {
        const server = await new TestWsServer().listen();
        try {
            const { ws, session } = await connectClient(server);
            const closePromise = closedEvent(ws);
            session.socket.write(testCase.frame);
            const closeFrame = await server.waitForFrame(session, (f) => f.opcode === 0x8, testCase.name + " close frame");
            assert.equal(closeFrame.masked, true, testCase.name);
            assert.equal(closeFrame.payload.readUInt16BE(0), testCase.wireCode, testCase.name);
            const ev = await closePromise;
            assert.equal(ev.wasClean, false, testCase.name);
            assert.equal(ev.code, 1006, testCase.name);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket invalid Sec-WebSocket-Accept and extension rejection", async () => {
    for (const options of [{ badAccept: true }, { extensions: true }]) {
        const server = await new TestWsServer(options).listen();
        try {
            const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
            let openedFlag = false;
            ws.addEventListener("open", () => { openedFlag = true; });
            const ev = await closedEvent(ws);
            assert.equal(openedFlag, false);
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket event handlers, send-before-open, and send argument validation", async () => {
    const server = await new TestWsServer({ autoEcho: true, holdHandshake: true }).listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        assert.throws(() => ws.send("too early"), (err) => err.name === "InvalidStateError");
        assert.equal(ws.onmessage, null);
        ws.onmessage = "not a function";
        assert.equal(ws.onmessage, null, "non-function handler coerces to null");

        let handlerData = null;
        let listenerData = null;
        ws.onmessage = (event) => { handlerData = event.data; };
        ws.addEventListener("message", (event) => { listenerData = event.data; });
        const session = await server.waitSession();
        await withTimeout(new Promise((resolve) => {
            const check = () => {
                if (session.requestText !== "") resolve();
                else setTimeout(check, 1);
            };
            check();
        }), "handshake request");
        const openPromise = opened(ws);
        session.socket.write(server.buildResponse(session.requestText, Buffer.alloc(0)));
        await openPromise;
        const eventPromise = nextMessage(ws);
        ws.send("ping-data");
        const event = await eventPromise;
        assert.equal(event.data, "ping-data");
        await withTimeout(new Promise((resolve) => {
            const check = () => {
                if (handlerData === "ping-data" && listenerData === "ping-data") resolve();
                else setTimeout(check, 5);
            };
            check();
        }), "handler and listener delivery");
        assert.throws(() => ws.send(), TypeError);
        assert.throws(() => ws.send({}), TypeError);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket prototype pollution immunity", async () => {
    const server = await new TestWsServer({ autoEcho: true }).listen();
    try {
        const { ws } = await connectClient(server);
        let messageEvent = null;
        let closeEvent = null;
        const messagePromise = new Promise((resolve) => {
            ws.addEventListener("message", (event) => { messageEvent = event; resolve(); }, { once: true });
        });
        const closePromise = new Promise((resolve) => {
            ws.addEventListener("close", (event) => { closeEvent = event; resolve(); }, { once: true });
        });
        Object.prototype.code = 9999;
        Object.prototype.reason = "polluted";
        Object.prototype.data = "polluted";
        Object.prototype.wasClean = "polluted";
        try {
            ws.send("clean");
            await withTimeout(messagePromise, "pollution message");
            ws.close(1000, "bye");
            await withTimeout(closePromise, "pollution close");
        } finally {
            delete Object.prototype.code;
            delete Object.prototype.reason;
            delete Object.prototype.data;
            delete Object.prototype.wasClean;
        }
        assert.equal(messageEvent.data, "clean");
        assert.equal(closeEvent.code, 1000);
        assert.equal(closeEvent.reason, "bye");
        assert.equal(closeEvent.wasClean, true);
    } finally {
        await server.close();
    }
});

test("WebSocket wss against a plain server fails closed", async () => {
    assert.equal(acceptFor("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    const plainServer = createServer((socket) => {
        socket.on("data", () => {
            try { socket.destroy(); } catch (_err) {}
        });
        socket.on("error", () => {});
    });
    await new Promise((resolve, reject) => {
        plainServer.once("error", reject);
        plainServer.listen(0, "127.0.0.1", resolve);
    });
    const port = plainServer.address().port;
    try {
        const ws = new WebSocket("wss://127.0.0.1:" + port + "/secure");
        let openedFlag = false;
        ws.addEventListener("open", () => { openedFlag = true; });
        const ev = await closedEvent(ws);
        assert.equal(openedFlag, false);
        assert.equal(ev.wasClean, false);
        assert.equal(ev.code, 1006);
        assert.equal(ws.url, "wss://127.0.0.1:" + port + "/secure");
    } finally {
        await new Promise((resolve) => plainServer.close(() => resolve()));
    }
});

test("WebSocket send while closing updates bufferedAmount silently", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws } = await connectClient(server);
        ws.close(1000);
        assert.equal(ws.readyState, WebSocket.CLOSING);
        ws.send("after");
        assert.equal(ws.bufferedAmount, 5);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

function pollUntil(predicate, label) {
    return withTimeout(new Promise((resolve) => {
        const check = () => {
            if (predicate()) resolve();
            else setTimeout(check, 5);
        };
        check();
    }), label);
}

function delayMs(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
}

function keyFromRequest(requestText) {
    const match = /sec-websocket-key:\s*([^\r\n]+)/i.exec(requestText);
    return match ? match[1].trim() : "";
}

test("WebSocket tiny-chunked 128 KiB frame assembles via slab coalescing", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        ws.binaryType = "arraybuffer";
        const payload = Buffer.alloc(128 * 1024);
        let expectedSum = 0;
        for (let i = 0; i < payload.length; i++) {
            payload[i] = i % 251;
            expectedSum += payload[i];
        }
        const frame = serverFrame({ opcode: 0x2, payload });
        // TCP does not guarantee receive boundaries from socket.write(),
        // so small writes with brief TCP_NODELAY yields are used to
        // encourage header/payload fragmentation and multi-read assembly
        // across >2x 64 KiB slabs, keeping write volume bounded
        // (~4,100 writes) for Windows Lite.
        const messagePromise = withTimeout(new Promise((resolve) => {
            ws.addEventListener("message", (event) => resolve(event), { once: true });
        }), "tiny-chunked message", 25000);
        if (typeof session.socket.setNoDelay === "function") session.socket.setNoDelay(true);
        for (let i = 0; i < 6; i++) {
            session.socket.write(frame.subarray(i, i + 1));
            await delayMs(2);
        }
        let sinceYield = 0;
        for (let i = 6; i < frame.length; i += 32) {
            const end = Math.min(i + 32, frame.length);
            session.socket.write(frame.subarray(i, end));
            sinceYield += end - i;
            if (sinceYield >= 4096) {
                sinceYield = 0;
                await delayMs(1);
            }
        }
        const event = await messagePromise;
        const data = new Uint8Array(event.data);
        assert.equal(data.length, payload.length);
        let actualSum = 0;
        for (let i = 0; i < data.length; i++) actualSum += data[i];
        assert.equal(actualSum, expectedSum);
        assert.equal(data[0], 0);
        assert.equal(data[65535], 65535 % 251);
        assert.equal(data[data.length - 1], (data.length - 1) % 251);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket oversized handshake is rejected cleanly", async () => {
    const padding = "a".repeat(17000);
    const server = await new TestWsServer({
        rawHandshake: (requestText) => {
            const key = keyFromRequest(requestText);
            return "HTTP/1.1 101 Switching Protocols\r\n"
                + "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                + "Sec-WebSocket-Accept: " + acceptFor(key) + "\r\n"
                + "X-Pad: " + padding + "\r\n\r\n";
        },
    }).listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        let openedFlag = false;
        ws.addEventListener("open", () => { openedFlag = true; });
        const ev = await closedEvent(ws);
        assert.equal(openedFlag, false);
        assert.equal(ev.wasClean, false);
        assert.equal(ev.code, 1006);
    } finally {
        await server.close();
    }
});

test("WebSocket handshake terminator split across chunks still opens", async () => {
    const server = await new TestWsServer({ holdHandshake: true }).listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        const openPromise = opened(ws);
        const session = await server.waitSession();
        await pollUntil(() => session.requestText !== "", "handshake request");
        const head = server.buildResponse(session.requestText, Buffer.alloc(0));
        session.socket.write(head.subarray(0, head.length - 3));
        await delayMs(20);
        session.socket.write(head.subarray(head.length - 3, head.length - 1));
        await delayMs(20);
        session.socket.write(head.subarray(head.length - 1));
        await openPromise;
        assert.equal(ws.readyState, WebSocket.OPEN);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket non-minimal RFC6455 frame lengths are rejected with 1002", async () => {
    const frame126 = Buffer.concat([
        Buffer.from([0x81, 126, 0, 10]),
        Buffer.from("0123456789"),
    ]);
    const frame127Header = Buffer.alloc(10);
    frame127Header[0] = 0x82;
    frame127Header[1] = 127;
    frame127Header.writeBigUInt64BE(1000n, 2);
    for (const frame of [frame126, frame127Header]) {
        const server = await new TestWsServer().listen();
        try {
            const { ws, session } = await connectClient(server);
            const closePromise = closedEvent(ws);
            session.socket.write(frame);
            const closeFrame = await server.waitForFrame(session, (f) => f.opcode === 0x8, "1002 close frame");
            assert.equal(closeFrame.payload.readUInt16BE(0), 1002);
            const ev = await closePromise;
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket malformed 101 status and header bytes are rejected", async () => {
    const cases = [
        { statusLine: "HTTP/1.1 101abc Switching Protocols" },
        { statusLine: "HTTP/1.1 0101 Switching Protocols" },
        {
            rawHandshake: (requestText) => {
                const key = keyFromRequest(requestText);
                return "HTTP/1.1 101 Switching Protocols\r\n"
                    + "Upgrade: websocket\nConnection: Upgrade\r\n"
                    + "Sec-WebSocket-Accept: " + acceptFor(key) + "\r\n\r\n";
            },
        },
        {
            rawHandshake: (requestText) => {
                const key = keyFromRequest(requestText);
                return "HTTP/1.1 101 Switching Protocols\r\n"
                    + "Upgrade : websocket\r\nConnection: Upgrade\r\n"
                    + "Sec-WebSocket-Accept: " + acceptFor(key) + "\r\n\r\n";
            },
        },
    ];
    for (const options of cases) {
        const server = await new TestWsServer(options).listen();
        try {
            const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
            let openedFlag = false;
            ws.addEventListener("open", () => { openedFlag = true; });
            const ev = await closedEvent(ws);
            assert.equal(openedFlag, false);
            assert.equal(ev.wasClean, false);
            assert.equal(ev.code, 1006);
        } finally {
            await server.close();
        }
    }
});

test("WebSocket send(blob) followed by close() delivers blob before close frame", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        const closePromise = closedEvent(ws);
        ws.send(new Blob(["blob-payload"]));
        ws.close(1000, "done");
        ws.send("late");
        const dataFrame = await server.waitForFrame(session, (f) => f.opcode === 0x2, "blob frame");
        const closeFrame = await server.waitForFrame(session, (f) => f.opcode === 0x8, "close frame");
        assert.equal(dataFrame.payload.toString(), "blob-payload");
        assert.equal(closeFrame.payload.readUInt16BE(0), 1000);
        assert.equal(closeFrame.payload.subarray(2).toString(), "done");
        const dataIndex = session.frames.indexOf(dataFrame);
        const closeIndex = session.frames.indexOf(closeFrame);
        assert.ok(dataIndex !== -1 && closeIndex !== -1 && dataIndex < closeIndex, "blob frame precedes close frame");
        const ev = await closePromise;
        assert.equal(ev.wasClean, true);
        for (const frame of session.frames) {
            assert.notEqual(frame.payload.toString(), "late", "send after close is not transmitted");
        }
    } finally {
        await server.close();
    }
});

test("WebSocket close() while CONNECTING defers events to later listeners", async () => {
    const server = await new TestWsServer({ holdHandshake: true }).listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        await server.waitSession();
        ws.close();
        assert.equal(ws.readyState, WebSocket.CLOSING);
        let listenerEvent = null;
        let handlerCalls = 0;
        ws.addEventListener("close", (event) => { listenerEvent = event; });
        ws.onclose = () => { handlerCalls += 1; };
        await pollUntil(() => listenerEvent !== null, "deferred close event");
        assert.equal(listenerEvent.wasClean, false);
        assert.equal(listenerEvent.code, 1006);
        assert.equal(handlerCalls, 1);
        assert.equal(ws.readyState, WebSocket.CLOSED);
    } finally {
        await server.close();
    }
});

test("WebSocket on* handlers keep registration order and stopImmediatePropagation", async () => {
    const server = await new TestWsServer().listen();
    try {
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        const order = [];
        ws.onmessage = () => { order.push("handler-v1"); };
        ws.addEventListener("message", () => { order.push("listener"); });
        ws.onmessage = () => { order.push("handler-v2"); };
        const sessionPromise = server.waitSession();
        await opened(ws);
        const session = await sessionPromise;
        session.socket.write(serverFrame({ opcode: 0x1, payload: Buffer.from("order") }));
        await pollUntil(() => order.length >= 2, "ordered message delivery");
        assert.deepEqual(order, ["handler-v2", "listener"]);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }

    const server2 = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server2);
        let firstCalls = 0;
        let handlerCalls = 0;
        ws.addEventListener("message", (event) => {
            firstCalls += 1;
            event.stopImmediatePropagation();
        });
        ws.onmessage = () => { handlerCalls += 1; };
        session.socket.write(serverFrame({ opcode: 0x1, payload: Buffer.from("halt") }));
        await pollUntil(() => firstCalls === 1, "stopImmediatePropagation listener");
        await delayMs(50);
        assert.equal(handlerCalls, 0);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server2.close();
    }
});

test("WebSocket close code uses [Clamp] unsigned short conversion", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws } = await connectClient(server);
        const invalidAccess = (err) => err && err.name === "InvalidAccessError";
        assert.throws(() => ws.close(66536), invalidAccess);
        assert.throws(() => ws.close(65535), invalidAccess);
        assert.throws(() => ws.close(1001.5), invalidAccess);
        assert.throws(() => ws.close(NaN), invalidAccess);
        assert.throws(() => ws.close(Symbol("code")), TypeError);
        assert.throws(() => ws.close(1000n), TypeError);
        assert.equal(ws.readyState, WebSocket.OPEN);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket detached view send throws TypeError", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws } = await connectClient(server);
        const detach = (buf) => {
            if (typeof buf.transfer === "function") return buf.transfer();
            return structuredClone(buf, { transfer: [buf] });
        };
        const typedBuf = new ArrayBuffer(4);
        const view = new Uint8Array(typedBuf);
        detach(typedBuf);
        assert.throws(() => ws.send(view), TypeError);
        const dataBuf = new ArrayBuffer(4);
        const dataView = new DataView(dataBuf);
        detach(dataBuf);
        assert.throws(() => ws.send(dataView), TypeError);
        const directBuf = new ArrayBuffer(4);
        detach(directBuf);
        assert.throws(() => ws.send(directBuf), TypeError);
        ws.close(1000);
        await closedEvent(ws);
    } finally {
        await server.close();
    }
});

test("WebSocket 0-byte send queue is capped", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws } = await connectClient(server);
        for (let i = 0; i < 4096; i++) ws.send("");
        assert.throws(() => ws.send(""), RangeError);
        const closePromise = closedEvent(ws);
        ws.close(1000);
        const ev = await closePromise;
        assert.equal(ev.wasClean, true);
    } finally {
        await server.close();
    }
});

test("WebSocket server-initiated close reports clean only after echo write", async () => {
    const server = await new TestWsServer({ echoClose: false }).listen();
    try {
        const { ws, session } = await connectClient(server);
        const order = [];
        ws.addEventListener("close", () => { order.push("close"); });
        const closePromise = closedEvent(ws);
        session.socket.write(serverFrame({
            opcode: 0x8,
            payload: Buffer.concat([Buffer.from([0x03, 0xe9]), Buffer.from("away")]),
        }));
        const echo = await server.waitForFrame(session, (f) => f.opcode === 0x8, "close echo");
        order.push("echo");
        assert.equal(echo.payload.readUInt16BE(0), 1001);
        const ev = await closePromise;
        assert.deepEqual(order, ["echo", "close"], "close event fires only after the echo write");
        assert.equal(ev.wasClean, true);
        assert.equal(ev.code, 1001);
        assert.equal(ev.reason, "away");
    } finally {
        await server.close();
    }
});

test("WebSocket server-initiated close deadline finalizes cleanly when peer never sends FIN", async () => {
    // allowHalfOpen keeps the server socket open after the client's
    // echo half-close, so no TCP FIN/EOF ever arrives: only the
    // pre-write close deadline (armed before the echo write) can
    // finalize this, and because the echo succeeded it must be clean.
    const server = await new TestWsServer({ echoClose: false, allowHalfOpen: true }).listen();
    try {
        const { ws, session } = await connectClient(server);
        let closeCount = 0;
        ws.addEventListener("close", () => { closeCount += 1; });
        const closePromise = closedEvent(ws);
        session.socket.write(serverFrame({
            opcode: 0x8,
            payload: Buffer.concat([Buffer.from([0x03, 0xe9]), Buffer.from("away")]),
        }));
        const echo = await server.waitForFrame(session, (f) => f.opcode === 0x8, "close echo");
        assert.equal(echo.payload.readUInt16BE(0), 1001);
        const ev = await closePromise;
        assert.equal(ev.wasClean, true);
        assert.equal(ev.code, 1001);
        assert.equal(ev.reason, "away");
        assert.equal(ws.readyState, WebSocket.CLOSED);
        await delayMs(150);
        assert.equal(closeCount, 1, "deadline finalization emits close exactly once");
    } finally {
        await server.close();
    }
});

test("WebSocket Array.prototype.indexOf hijack cannot bypass handshake validation", async () => {
    const server = await new TestWsServer({
        rawHandshake: (requestText) => {
            const key = keyFromRequest(requestText);
            return "HTTP/1.1 101 Switching Protocols\r\n"
                + "Upgrade: h2c\r\nConnection: Upgrade\r\n"
                + "Sec-WebSocket-Accept: " + acceptFor(key) + "\r\n\r\n";
        },
    }).listen();
    const originalIndexOf = Array.prototype.indexOf;
    let ev = null;
    let openedFlag = false;
    try {
        Array.prototype.indexOf = () => 0;
        const ws = new WebSocket("ws://127.0.0.1:" + server.port + "/");
        ws.addEventListener("open", () => { openedFlag = true; });
        ev = await closedEvent(ws);
    } finally {
        Array.prototype.indexOf = originalIndexOf;
        await server.close();
    }
    assert.equal(openedFlag, false);
    assert.equal(ev.wasClean, false);
    assert.equal(ev.code, 1006);
});

test("WebSocket internal socket survives EventEmitter.prototype.on hijack", async () => {
    const originalOn = EventEmitter.prototype.on;
    let hijackCalls = 0;
    let serverSocket = null;
    let handshakeSeen = false;
    let sawFrameAfterHandshake = false;
    const server = createServer((socket) => {
        serverSocket = socket;
        originalOn.call(socket, "data", (chunk) => {
            if (!handshakeSeen) {
                handshakeSeen = true;
                const key = keyFromRequest(chunk.toString("latin1"));
                socket.write(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n"
                    + "Connection: Upgrade\r\nSec-WebSocket-Accept: " + acceptFor(key) + "\r\n\r\n",
                );
            } else {
                sawFrameAfterHandshake = true;
            }
        });
        originalOn.call(socket, "error", () => {});
        socket.resume();
    });
    await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
    });
    const port = server.address().port;
    try {
        // The hijack spans only the synchronous construction window,
        // during which the client registers every internal socket
        // listener. A dynamic `socket.on(...)` implementation would
        // record calls here and lose its listeners; the boot-captured
        // registration must bypass the hijack entirely.
        EventEmitter.prototype.on = function () {
            hijackCalls += 1;
            return this;
        };
        const ws = new WebSocket("ws://127.0.0.1:" + port + "/");
        const openPromise = opened(ws);
        EventEmitter.prototype.on = originalOn;
        await openPromise;
        ws.send("probe");
        await pollUntil(() => sawFrameAfterHandshake, "server frame after hijack attempt");
        const closePromise = closedEvent(ws);
        if (serverSocket !== null) serverSocket.destroy();
        const ev = await closePromise;
        assert.equal(ev.wasClean, false);
        assert.equal(ws.readyState, WebSocket.CLOSED);
    } finally {
        EventEmitter.prototype.on = originalOn;
        if (serverSocket !== null) {
            try { serverSocket.destroy(); } catch (_err) {}
        }
        await new Promise((resolve) => {
            try { server.close(() => resolve()); } catch (_err) { resolve(); }
        });
    }
    assert.equal(hijackCalls, 0);
});

test("WebSocket process.getBuiltinModule override cannot hijack the transport", async () => {
    const server = await new TestWsServer({ autoEcho: true }).listen();
    const originalGetBuiltinModule = process.getBuiltinModule;
    try {
        process.getBuiltinModule = () => ({
            connect() { throw new Error("hijacked connect"); },
        });
        const { ws } = await connectClient(server);
        const messagePromise = nextMessage(ws);
        ws.send("still-safe");
        const event = await messagePromise;
        assert.equal(event.data, "still-safe");
        const closePromise = closedEvent(ws);
        ws.close(1000);
        const ev = await closePromise;
        assert.equal(ev.wasClean, true);
    } finally {
        process.getBuiltinModule = originalGetBuiltinModule;
        await server.close();
    }
});

test("WebSocket server-initiated close with early socket destroy is not clean", async () => {
    const server = await new TestWsServer({ echoClose: false }).listen();
    try {
        const { ws, session } = await connectClient(server);
        // Lite flushes the 12 MiB send through the tunnel one host
        // operation at a time, so the close event legitimately takes
        // longer than the default 8s test timeout.
        const closePromise = withTimeout(new Promise((resolve) => {
            ws.addEventListener("close", (event) => resolve(event), { once: true });
        }), "close event", 25000);
        // Saturate the client socket with a large send the paused
        // server never reads, so the send's write callback stays
        // pending. The server-initiated Close echo queues behind it
        // in the client socket's writable stream, keeping the echo
        // write in flight -- its callback cannot complete (successfully
        // or at all) until the large send flushes.
        session.socket.pause();
        ws.send("x".repeat(12 * 1024 * 1024));
        await delayMs(50);
        session.socket.write(serverFrame({
            opcode: 0x8,
            payload: Buffer.concat([Buffer.from([0x03, 0xe9]), Buffer.from("away")]),
        }));
        // Destroy the transport while the client's echo Close write
        // is still in flight: the echo cannot be trusted to have
        // completed, so the close must not be reported clean.
        session.socket.destroy();
        const ev = await closePromise;
        assert.equal(ev.wasClean, false);
        assert.equal(ev.code, 1006);
        assert.equal(ws.readyState, WebSocket.CLOSED);
    } finally {
        await server.close();
    }
});

test("WebSocket send write failure fails the connection instead of staying open", async () => {
    const server = await new TestWsServer().listen();
    try {
        const { ws, session } = await connectClient(server);
        let errorFired = false;
        ws.addEventListener("error", () => { errorFired = true; });
        const closePromise = closedEvent(ws);
        session.socket.destroy();
        // Issued synchronously after the destroy, before the client
        // can process the transport loss: the queued send's write
        // fails, which must fail the connection rather than silently
        // discarding the message and staying OPEN.
        ws.send("doomed");
        const ev = await closePromise;
        assert.equal(errorFired, true);
        assert.equal(ev.wasClean, false);
        assert.equal(ev.code, 1006);
        assert.equal(ws.readyState, WebSocket.CLOSED);
    } finally {
        await server.close();
    }
});

test("WebSocket peer close while client close is queued drains sends before clean close", async () => {
    const server = await new TestWsServer({ closeOnFirstData: true }).listen();
    try {
        const { ws, session } = await connectClient(server);
        const closePromise = closedEvent(ws);
        const payload = "x".repeat(16384);
        for (let i = 0; i < 64; i++) ws.send(payload);
        ws.close(1000, "done");
        assert.equal(ws.readyState, WebSocket.CLOSING);
        const ev = await closePromise;
        // The server's simultaneous Close (1001) arrived while the
        // client's Close was still queued behind the sends, so the
        // sends drain first and the client still sends its own Close
        // frame before the clean finalize with the peer's code.
        assert.equal(ev.wasClean, true);
        assert.equal(ev.code, 1001);
        assert.equal(ev.reason, "away");
        const closeFrame = await server.waitForFrame(session, (f) => f.opcode === 0x8, "client close frame");
        assert.equal(closeFrame.payload.readUInt16BE(0), 1000);
        assert.equal(closeFrame.payload.subarray(2).toString(), "done");
        const dataFrames = session.frames.filter((f) => f.opcode === 0x1 || f.opcode === 0x2);
        assert.equal(dataFrames.length, 64);
        const closeIndex = session.frames.indexOf(closeFrame);
        for (const frame of dataFrames) {
            assert.ok(session.frames.indexOf(frame) < closeIndex, "queued sends precede the client close frame");
        }
    } finally {
        await server.close();
    }
});
