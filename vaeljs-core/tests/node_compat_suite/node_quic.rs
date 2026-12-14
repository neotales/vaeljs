//! `node:quic` integration coverage for the V8 runtime.

#[cfg(feature = "node-quic")]
use vaeljs_core::{Runtime, RuntimeOptions};

#[cfg(feature = "node-quic")]
const CERT_PEM: &str = include_str!("../../../tests/js/shared/fixtures/quic/server.pem");
#[cfg(feature = "node-quic")]
const KEY_PEM: &str = include_str!("../../../tests/js/shared/fixtures/quic/server.key");
#[cfg(feature = "node-quic")]
const CA_PEM: &str = include_str!("../../../tests/js/shared/fixtures/quic/ca.pem");

#[cfg(feature = "node-quic")]
fn run(source: &str) -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::with_options(RuntimeOptions::new())?;
    runtime.run_source("node_quic_test.mjs", source)
}

#[cfg(feature = "node-quic")]
fn material() -> (String, String, String) {
    (
        serde_json::to_string(CERT_PEM).unwrap(),
        serde_json::to_string(KEY_PEM).unwrap(),
        serde_json::to_string(CA_PEM).unwrap(),
    )
}

#[cfg(feature = "node-quic")]
#[test]
fn node_quic_surface_is_prefix_only_and_constants_are_frozen() {
    let source = r#"
import assert from "node:assert/strict";
import process from "node:process";
import * as moduleMod from "node:module";
import quic, {
    QuicEndpoint,
    QuicError,
    QuicSession,
    QuicStream,
    connect,
    constants,
    listEndpoints,
    listen,
} from "node:quic";

assert.equal(typeof connect, "function");
assert.equal(typeof listen, "function");
assert.equal(typeof listEndpoints, "function");
assert.equal(typeof QuicEndpoint, "function");
assert.equal(typeof QuicSession, "function");
assert.equal(typeof QuicStream, "function");
assert.equal(typeof QuicError, "function");
assert.equal(constants.cc.RENO, "reno");
assert.equal(constants.cc.CUBIC, "cubic");
assert.equal(constants.cc.BBR, "bbr");
assert.ok(Object.isFrozen(constants));
assert.ok(Object.isFrozen(constants.cc));
assert.deepEqual(Object.keys(quic).sort(), [
    "QuicEndpoint",
    "QuicError",
    "QuicSession",
    "QuicStream",
    "connect",
    "constants",
    "listEndpoints",
    "listen",
]);
assert.equal(process.features.quic, true);
assert.equal(moduleMod.isBuiltin("node:quic"), true);
assert.equal(moduleMod.isBuiltin("quic"), false);
assert.ok(moduleMod.builtinModules.includes("node:quic"));
assert.ok(!moduleMod.builtinModules.includes("quic"));
assert.equal(process.getBuiltinModule("quic"), undefined);
assert.equal(typeof process.getBuiltinModule("node:quic"), "object");

let bareError = null;
try { await import("quic"); } catch (error) { bareError = error; }
assert.ok(bareError);
assert.ok(bareError.code === "MODULE_NOT_FOUND" || bareError.code === "ERR_MODULE_NOT_FOUND");
"#;
    run(source).expect("node:quic surface");
}

#[cfg(feature = "node-quic")]
#[test]
fn node_quic_loopback_streams_datagrams_and_close() {
    let (cert, key, ca) = material();
    let source = format!(
        r#"
import assert from "node:assert/strict";
import {{ listen, connect, listEndpoints }} from "node:quic";

const certs = [{cert}];
const keys = [{key}];
const ca = [{ca}];
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let resolveSession;
const sessionPromise = new Promise((resolve) => {{ resolveSession = resolve; }});
const endpoint = await listen((session) => {{
    session.on("error", () => {{}});
    session.on("stream", (stream) => {{
        stream.on("error", () => {{}});
        void (async () => {{
            for await (const chunk of stream) {{
                if (stream.direction === "uni") continue;
                await stream.write(chunk);
            }}
            if (stream.direction !== "uni") await stream.end();
        }})().catch(() => {{}});
    }});
    resolveSession(session);
}}, {{
    address: "127.0.0.1:0",
    alpn: "vael-node-quic",
    certs,
    keys,
}});
assert.ok(listEndpoints().includes(endpoint));

const session = await connect(endpoint.address, {{
    alpn: "vael-node-quic",
    ca,
    servername: "localhost",
    rejectUnauthorized: true,
    cc: "bbr",
}});
session.on("error", () => {{}});
await session.opened;
assert.equal(session.protocol, "vael-node-quic");
assert.equal(session.hostname, "localhost");
const serverSession = await sessionPromise;
await serverSession.opened;

const stream = await session.createBidirectionalStream();
await stream.write("hello quic");
await stream.end();
let echoed = "";
for await (const chunk of stream) echoed += decoder.decode(chunk);
assert.equal(echoed, "hello quic");

const uni = await session.createUnidirectionalStream({{ body: "one way" }});
assert.equal(uni.direction, "uni");

const datagram = new Promise((resolve) => serverSession.once("datagram", resolve));
await session.sendDatagram(encoder.encode("unreliable"));
assert.equal(decoder.decode(await datagram), "unreliable");

const sessionStats = await session.refreshStats();
assert.ok(sessionStats.bytesSent > 0n);
assert.ok(sessionStats.bytesReceived > 0n);
const endpointStats = await endpoint.refreshStats();
assert.ok(endpointStats.serverSessions >= 1n);

await session.close(0, "done");
await endpoint.close();
assert.equal(endpoint.destroyed, true);
"#
    );
    run(&source).expect("node:quic loopback");
}

#[cfg(feature = "node-quic")]
#[test]
fn node_quic_rejects_http3_surface_and_early_options() {
    let (cert, key, ca) = material();
    let source = format!(
        r#"
import assert from "node:assert/strict";
import {{ listen, connect }} from "node:quic";

const endpoint = await listen(() => {{}}, {{
    address: "127.0.0.1:0",
    alpn: "vael-phase2",
    certs: [{cert}],
    keys: [{key}],
}});
const session = await connect(endpoint.address, {{
    alpn: "vael-phase2",
    ca: [{ca}],
    servername: "localhost",
}});
session.on("error", () => {{}});
await session.opened;
for (const name of ["sendHeaders", "sendInformationalHeaders", "sendTrailers"]) {{
    let error = null;
    try {{ session[name]({{}}); }} catch (caught) {{ error = caught; }}
    assert.equal(error.code, "ERR_NOT_IMPLEMENTED");
}}
for (const options of [{{ qlog: true }}, {{ enableEarlyData: true }}]) {{
    let error = null;
    try {{
        await connect(endpoint.address, {{
            alpn: "vael-phase2",
            ca: [{ca}],
            servername: "localhost",
            ...options,
        }});
    }} catch (caught) {{
        error = caught;
    }}
    assert.equal(error.code, "ERR_NOT_IMPLEMENTED");
}}
await session.close();
await endpoint.close();
"#
    );
    run(&source).expect("node:quic phase 2 denial");
}

#[cfg(not(feature = "node-quic"))]
#[test]
fn node_quic_is_absent_without_the_feature() {
    let source = r#"
import assert from "node:assert/strict";
import process from "node:process";
import * as moduleMod from "node:module";
assert.equal(process.features.quic, false);
assert.equal(moduleMod.isBuiltin("node:quic"), false);
assert.equal(process.getBuiltinModule("node:quic"), undefined);
let error = null;
try { await import("node:quic"); } catch (caught) { error = caught; }
assert.ok(error);
"#;
    run(source).expect("node:quic absent");
}
