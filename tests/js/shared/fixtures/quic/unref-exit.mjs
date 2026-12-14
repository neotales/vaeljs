// Standalone proof that a single `unref()`'d QUIC session/endpoint lets the
// event loop exit instead of pinning the process alive (Blocking #3 / Q-12).
//
// Run directly under `vjs` or `vjs-lite`:
//   timeout 20 vjs tests/js/shared/fixtures/quic/unref-exit.mjs
// The process must exit 0 on its own; a non-zero status from `timeout` means
// the ref accounting is wrong.
import { connect, listen } from "node:quic";
import { readTextFileSync } from "vael:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("./", import.meta.url));
const certs = [readTextFileSync(root + "server.pem")];
const keys = [readTextFileSync(root + "server.key")];
const ca = [readTextFileSync(root + "ca.pem")];

const endpoint = await listen(
    (session) => {
        session.on("error", () => {});
        session.on("stream", (stream) => {
            stream.on("error", () => {});
            stream.on("data", (chunk) => stream.write(chunk));
            stream.on("end", () => stream.end());
        });
    },
    { address: "127.0.0.1:0", alpn: "vael-quic-unref", certs, keys },
);

const session = await connect(endpoint.address, {
    alpn: "vael-quic-unref",
    ca,
    servername: "localhost",
});

await session.opened;
const stream = await session.openStream({ body: "unref" });
for await (const _chunk of stream) break;

// Leave everything open but unref'd: the process must still exit.
session.unref();
endpoint.unref();
console.log("UNREF_EXIT_OK");
