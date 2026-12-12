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
  const watchdog = setTimeout(() => { throw new Error("UDP loopback timed out"); }, 4000);
  try {
    assert.ok(recv instanceof EventEmitter);
    assert.throws(() => recv.address(), { code: "EBADF" });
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
    await transmit("", new Uint8Array(0), port, loopback);
    for (const bad of [0, -1, NaN, Infinity, 3.2, 65536]) {
      assert.throws(() => send.send("bad", bad), { code: "ERR_SOCKET_BAD_PORT" });
    }
    assert.throws(() => send.send(new Uint8Array(65508), port), { code: "EMSGSIZE" });
    assert.throws(() => send.send("tiny", 3, 2, port), { code: "ERR_OUT_OF_RANGE" });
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
    recv.close();
    send.close();
    clearTimeout(watchdog);
  }
}

export async function lifecycle() {
  const sockets = [];
  const watchdog = setTimeout(() => { throw new Error("UDP lifecycle timed out"); }, 4000);
  try {
    for (let i = 0; i < 64; i++) sockets.push(createSocket("udp4"));
    assert.throws(() => createSocket("udp4"), { code: "EMFILE" });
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
    clearTimeout(watchdog);
  }
}
