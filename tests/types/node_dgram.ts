import { Buffer } from "node:buffer";
import dgram, { createSocket, Socket, type RemoteInfo } from "node:dgram";
import { EventEmitter } from "node:events";

const controller = new AbortController();
const receiver: Socket = dgram.createSocket({ type: "udp6", ipv6Only: true, signal: controller.signal });
const emitter: EventEmitter = receiver;
emitter.on("error", () => receiver.close());

receiver.on("message", (msg, info) => {
    const packet: Buffer = msg;
    const rinfo: RemoteInfo = info;
    console.log(packet.toString(), rinfo.size);
});

receiver.bind({ port: 0, address: "::1" }, () => {
    const { address, port, family } = receiver.address();
    const sender = createSocket(family === "IPv6" ? "udp6" : "udp4");
    const view = new DataView(new ArrayBuffer(4));
    sender.send([Buffer.from("bytes"), "text", view, new Int32Array(2)], port, address);
    sender.send(view, 1, 2, port, address);
    sender.connect(port, address, (error) => {
        if (error) {
            sender.close();
            return;
        }
        sender.send(new Uint16Array(2), 1, 2);
        sender.send("hello", 1, 3, (err, size) => {
            if (err) console.error(err.code);
            else if (size !== undefined) console.log(size.toFixed());
            void sender[Symbol.asyncDispose]();
            controller.abort();
        });
    });
});
