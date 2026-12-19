import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import dgram, { createSocket, Socket } from "node:dgram";
import { EventEmitter, once } from "node:events";
import { builtinModules, isBuiltin } from "node:module";
import process from "node:process";

export async function loopback(type, loopback, family) {
  assert.equal(createSocket, dgram.createSocket);
  assert.equal(Socket, dgram.Socket);
  assert.equal(process.getBuiltinModule("node:dgram"), dgram);
  assert.equal(isBuiltin("dgram"), true);
  assert.equal(builtinModules.includes("dgram"), true);

  const options = Object.assign(Object.create({
    get ipv6Only() { throw new Error("inherited option read"); },
    get recvBufferSize() { throw new Error("inherited option read"); },
  }), { type, reuseAddr: true, sendBufferSize: 65536 });
  const recv = createSocket(options);
  const send = new Socket({ type, ipv6Only: type === "udp6" });
  try {
    assert.ok(recv instanceof EventEmitter);
    assert.throws(() => recv.address(), { code: "EBADF" });
    assert.throws(() => recv.getRecvBufferSize(), { code: "ERR_SOCKET_BUFFER_SIZE" });
    assert.throws(() => recv.getSendBufferSize(), { code: "ERR_SOCKET_BUFFER_SIZE" });
    const bound = new Promise((resolve) => recv.bind(
      Object.assign(Object.create({ port: -1 }), { address: loopback }), resolve
    ));
    assert.throws(() => recv.bind(0), { code: "ERR_SOCKET_ALREADY_BOUND" });
    await bound;
    const { port } = recv.address();
    assert.ok(port > 0);
    assert.deepEqual(recv.address(), { address: loopback, family, port });
    assert.equal(recv.setTTL(42), 42);
    assert.equal(recv.setMulticastTTL(1), 1);
    assert.equal(recv.setMulticastLoopback(false), false);
    if (type === "udp4") {
      recv.setBroadcast(true);
      recv.addMembership("239.255.1.23", loopback);
      recv.dropMembership("239.255.1.23", loopback);
    }
    recv.setRecvBufferSize(4096);
    send.unref().ref();
    assert.ok(recv.getRecvBufferSize() >= 4096);

    const transmit = async (expected, ...args) => {
      const received = once(recv, "message");
      const sent = new Promise((resolve, reject) => {
        send.send(...args, (error, size) => error ? reject(error) : resolve(size));
      });
      const [message, rinfo] = await received;
      assert.ok(Buffer.isBuffer(message));
      assert.equal(message.toString(), expected);
      assert.equal(await sent, message.length);
      assert.deepEqual(rinfo, { address: loopback, family, port: send.address().port, size: message.length });
    };
    await transmit("hé", "hé", port, loopback);
    send.setSendBufferSize(4096);
    assert.ok(send.getSendBufferSize() >= 4096);
    await transmit("slice", Buffer.from("_slice_"), 1, 5, port, loopback);
    await transmit("left:right", [Buffer.from("left"), ":", Buffer.from("right")], port, loopback);
    const binary = Uint8Array.from(Buffer.from("_view_16wide"));
    const view = new DataView(binary.buffer, binary.byteOffset + 1, 4);
    const words = new Uint16Array(binary.buffer, binary.byteOffset + 6, 1);
    const wide = new Int32Array(binary.buffer, binary.byteOffset + 8, 1);
    await transmit("ie", view, 1, 2, port, loopback);
    await transmit("view:16wide", [view, ":", words, wide], port, loopback);
    if (typeof SharedArrayBuffer === "function") {
      const shared = new SharedArrayBuffer(4);
      assert.throws(() => send.send(new Uint16Array(shared), port), { code: "ERR_INVALID_ARG_TYPE" });
      assert.throws(() => send.send([new DataView(shared)], port), { code: "ERR_INVALID_ARG_TYPE" });
    }
    await transmit("", new Uint8Array(0), port, loopback);
    for (const bad of [0, -1, NaN, Infinity, 3.2, 65536]) {
      assert.throws(() => send.send("bad", bad), { code: "ERR_SOCKET_BAD_PORT" });
    }
    assert.throws(() => send.send(new Uint8Array(type === "udp6" ? 65528 : 65508), port), { code: "EMSGSIZE" });
    assert.throws(() => send.send("tiny", 3, 2, port), { code: "ERR_BUFFER_OUT_OF_BOUNDS" });
    await assert.rejects(new Promise((resolve, reject) => {
      send.send("wrong family", port, type === "udp6" ? "127.0.0.1" : "::1",
        (error) => error ? reject(error) : resolve());
    }), { code: "EINVAL" });

    const connected = once(send, "connect");
    send.connect(port, loopback);
    await connected;
    assert.deepEqual(send.remoteAddress(), { address: loopback, family, port });
    assert.throws(() => send.connect(port), { code: "ERR_SOCKET_DGRAM_IS_CONNECTED" });
    assert.throws(() => send.send("bad", port), { code: "ERR_SOCKET_DGRAM_IS_CONNECTED" });
    const sourcePort = send.address().port;
    assert.equal(send.address().address, loopback);
    await transmit("connected", "connected");
    await transmit("cut", Buffer.from("_cut"), 1, 3);
    await transmit("view", view);
    send.disconnect();
    assert.equal(send.address().port, sourcePort);
    assert.throws(() => send.remoteAddress(), { code: "ERR_SOCKET_DGRAM_NOT_CONNECTED" });
    assert.throws(() => send.disconnect(), { code: "ERR_SOCKET_DGRAM_NOT_CONNECTED" });
    await transmit("disconnected", "disconnected", port, loopback);

    // The kernel peer filter must actually have been removed; a different
    // socket can now deliver to the formerly connected sender.
    const other = createSocket(type);
    try {
      const delivered = once(send, "message");
      other.send("other", sourcePort, loopback);
      assert.equal((await delivered)[0].toString(), "other");
    } finally {
      other.close();
    }

    let closes = 0;
    send.on("close", () => closes++);
    await Promise.all([
      new Promise((resolve) => send.close(resolve)),
      send[Symbol.asyncDispose](),
    ]);
    assert.equal(closes, 1);
    assert.throws(() => send.close(), { code: "ERR_SOCKET_DGRAM_NOT_RUNNING" });
    assert.throws(() => send.send("closed", port), { code: "ERR_SOCKET_DGRAM_NOT_RUNNING" });
    assert.throws(() => send.address(), { code: "ERR_SOCKET_DGRAM_NOT_RUNNING" });

    // The receive was armed when close ran. It must not retain the old FD.
    await recv[Symbol.asyncDispose]();
    const rebound = createSocket(type);
    try {
      await new Promise((resolve, reject) => {
        rebound.once("error", reject);
        rebound.bind(port, loopback, resolve);
      });
    } finally {
      rebound.close();
    }
  } finally {
    await Promise.all([recv[Symbol.asyncDispose](), send[Symbol.asyncDispose]()]);
  }
}

export async function lifecycle() {
  const sockets = [];
  try {
    for (let i = 0; i < 512; i++) sockets.push(createSocket("udp4"));
    assert.throws(() => createSocket("udp4"), { code: "ERR_SOCKET_DGRAM_LIMIT" });
    await sockets.pop()[Symbol.asyncDispose]();
    sockets.push(createSocket("udp4"));
    while (sockets.length) sockets.pop().close();

    const controller = new AbortController();
    const socket = createSocket({ type: "udp4", signal: controller.signal });
    const listening = once(socket, "listening");
    socket.bind(0, "localhost");
    await listening;
    const didClose = once(socket, "close");
    controller.abort();
    await didClose;
    assert.throws(() => socket.bind(), { code: "ERR_SOCKET_DGRAM_NOT_RUNNING" });

    const preAborted = createSocket({ type: "udp4", signal: controller.signal });
    await once(preAborted, "close");
    assert.throws(() => createSocket({ type: "udp4", signal: {} }), { code: "ERR_INVALID_ARG_TYPE" });

    const lookupCalls = [];
    const custom = createSocket({
      type: "udp4",
      lookup(name, family, callback) {
        lookupCalls.push([name, family]);
        callback(null, "127.0.0.1", 4);
      },
    });
    try {
      await new Promise((resolve) => custom.bind(0, "custom.invalid", resolve));
      assert.deepEqual(lookupCalls, [["custom.invalid", 4]]);
    } finally {
      custom.close();
    }

    let startedLookup;
    const lookupStarted = new Promise((resolve) => { startedLookup = resolve; });
    const pending = createSocket({
      type: "udp4",
      lookup(_name, _family, callback) { startedLookup(callback); },
    });
    const cancelled = new Promise((resolve) => pending.send("pending", 1234, "deferred.invalid", resolve));
    const resolveLookup = await lookupStarted;
    pending.close();
    assert.equal((await cancelled).code, "EBADF");
    resolveLookup(null, "127.0.0.1", 4); // must not revive its old handle

    const connecting = createSocket({ type: "udp4", lookup() {} });
    const ready = once(connecting, "listening");
    const result = new Promise((resolve) => connecting.connect(1234, "deferred.invalid", resolve));
    await ready;
    connecting.close();
    assert.equal((await result).code, "EBADF");
  } finally {
    for (const socket of sockets) socket.close();
  }
}

const localhost = "127.0.0.1";
const bound = (socket) => new Promise((resolve, reject) => {
  socket.once("error", reject);
  socket.bind(0, localhost, () => {
    socket.removeListener("error", reject);
    resolve();
  });
});

export async function readySends() {
  const first = createSocket("udp4");
  const second = createSocket("udp4");
  const toClose = createSocket("udp4");
  const toReconnect = createSocket("udp4");
  try {
    await Promise.all([bound(first), bound(second)]);
    const receivedFirst = [];
    const receivedSecond = [];
    first.on("message", (msg) => receivedFirst.push(msg.toString()));
    second.on("message", (msg) => receivedSecond.push(msg.toString()));

    for (const [socket, change, data] of [
      [toClose, () => toClose.close(), "a"],
      [toReconnect, () => toReconnect.disconnect(), "b"],
    ]) {
      const message = once(first, "message");
      const sent = new Promise((resolve, reject) => {
        socket.connect(first.address().port, localhost, (error) => {
          if (error) return reject(error);
          socket.send(data, (err, size) => err ? reject(err) : resolve(size));
          change();
        });
      });
      assert.equal(await sent, 1);
      assert.equal((await message)[0].toString(), data);
    }

    // Reassociate without waiting for the first send result. The marker on
    // second proves that its receive loop has run after the peer change.
    const newMessage = once(second, "message");
    const burstSizes = [];
    const oldBurst = new Promise((resolve) => {
      first.on("message", () => {
        if (receivedFirst.length === 4) resolve();
      });
    });
    const sent = new Promise((resolve, reject) => {
      toReconnect.connect(first.address().port, localhost, (error) => {
        if (error) return reject(error);
        for (const data of ["old", "burst"]) {
          toReconnect.send(data, (err, size) => {
            if (err) return reject(err);
            burstSizes.push(size);
            if (burstSizes.length === 2) resolve();
          });
        }
        toReconnect.disconnect();
        toReconnect.connect(second.address().port, localhost, (err) => {
          if (err) return reject(err);
          toReconnect.send("new");
        });
      });
    });
    await sent;
    assert.deepEqual(burstSizes, [3, 5]);
    await oldBurst;
    assert.equal((await newMessage)[0].toString(), "new");
    assert.deepEqual(receivedFirst, ["a", "b", "old", "burst"]);
    assert.deepEqual(receivedSecond, ["new"]);
  } finally {
    for (const socket of [first, second, toClose, toReconnect]) await socket[Symbol.asyncDispose]();
  }
}

export async function callbackOrder() {
  const order = [];
  const socket = createSocket("udp4");
  const closed = once(socket, "close");
  socket.on("listening", () => order.push("before bind"));
  socket.bind(0, localhost, function () {
    assert.equal(this, socket);
    order.push("bind callback");
  });
  socket.on("listening", () => {
    order.push("after bind");
    socket.on("close", () => order.push("before close"));
    socket.close(function () {
      assert.equal(this, socket);
      order.push("close callback");
    });
    socket.on("close", () => order.push("after close"));
  });
  await closed;
  assert.deepEqual(order, ["before bind", "bind callback", "after bind", "before close", "close callback", "after close"]);

  const holder = createSocket("udp4");
  const retry = createSocket("udp4");
  let failedCallback = 0;
  let lookupAttempts = 0;
  const connecting = createSocket({
    type: "udp4",
    lookup(_name, _family, done) {
      if (++lookupAttempts === 1) done(new Error("lookup failed"));
      else done(null, localhost, 4);
    },
  });
  try {
    await bound(holder);
    const failed = new Promise((resolve) => retry.once("error", resolve));
    const callback = () => failedCallback++;
    retry.bind(holder.address().port, localhost, callback);
    retry.once("listening", callback);
    const independent = retry.rawListeners("listening")[1];
    assert.equal((await failed).code, "EADDRINUSE");
    assert.deepEqual(retry.rawListeners("listening"), [independent]);
    retry.removeListener("listening", independent);
    await bound(retry);
    assert.equal(failedCallback, 0);

    let failedConnectCalls = 0;
    await new Promise((resolve, reject) => {
      connecting.connect(holder.address().port, localhost, (error) => {
        failedConnectCalls++;
        if (error?.message !== "lookup failed") reject(new Error("missing lookup failure"));
        else resolve();
      });
    });
    const connectOrder = [];
    connecting.on("connect", () => connectOrder.push("before"));
    await new Promise((resolve, reject) => {
      connecting.connect(holder.address().port, localhost, function (error) {
        if (error) return reject(error);
        assert.equal(this, connecting);
        connectOrder.push("callback");
        resolve();
      });
      connecting.on("connect", () => connectOrder.push("after"));
    });
    assert.equal(failedConnectCalls, 1);
    assert.deepEqual(connectOrder, ["before", "callback", "after"]);
  } finally {
    for (const current of [holder, retry, connecting]) await current[Symbol.asyncDispose]();
  }
}

export async function bindGetters() {
  const socket = createSocket("udp4");
  const closing = createSocket("udp4");
  try {
    const listening = once(socket, "listening");
    assert.throws(() => socket.bind({
      get port() { socket.bind(0, localhost); return 0; },
    }), { code: "ERR_SOCKET_ALREADY_BOUND" });
    await listening;
    assert.equal(socket.address().address, localhost);
    assert.throws(() => closing.bind({
      get address() { closing.close(); return localhost; },
    }), { code: "ERR_SOCKET_DGRAM_NOT_RUNNING" });
  } finally {
    await socket[Symbol.asyncDispose]();
    await closing[Symbol.asyncDispose]();
  }
}
