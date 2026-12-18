// Both Rust harnesses provide the loopback certificate and its test key.
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { setTimeout } from "node:timers";
import { strictEqual } from "node:assert";

const server = tls.createServer({cert, key}).unref();
await once(server.listen(0, "127.0.0.1"), "listening");
const accepted = once(server, "secureConnection");
const base = net.connect(server.address().port, "127.0.0.1").unref();
const client = tls.connect({socket: base, ca: cert}).unref().ref();
// Keep the accept alive until both sides are published, independent of
// scheduling. Afterward only the upgraded client's pending read is refed.
server.ref();
const [, [peer]] = await Promise.all([once(client, "secureConnect"), accepted]);
server.unref();
peer.unref();
strictEqual(base._socketId, undefined);
const data = once(client, "data");
setTimeout(() => peer.write("refed"), 20).unref();
strictEqual((await data)[0].toString(), "refed");
client.destroy();
peer.destroy();
await new Promise(resolve => server.close(resolve));
