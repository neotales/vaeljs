//! Behavioral check of the confined CJS wrapper, evaluated by Node so the
//! crate stays free of a JavaScript engine dependency.

use std::path::Path;
use std::process::Command;

#[test]
fn outer_closure_shadows_injected_names_without_leaking() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/js/npm_cjs.js");
    let harness = r#"
const fs = require("node:fs");
const src = fs.readFileSync(process.argv[1], "utf8");
const createNpmCjsRuntime = new Function(src + "\nreturn createNpmCjsRuntime;")();
const before = {
  Buffer: globalThis.Buffer,
  process: globalThis.process,
  setTimeout: globalThis.setTimeout,
};
const files = new Map();
files.set("npm://pkg/shadow.js", `
const { Buffer } = require("node:buffer");
const process = require("node:process");
const { setTimeout } = require("node:timers");
exports.bufferTag = Buffer.tag;
exports.processTag = process.tag;
exports.timerTag = setTimeout.tag;
exports.globalIsThis = global === globalThis;
`);
files.set("npm://pkg/plain.js", `
exports.bufferTag = Buffer.tag;
exports.processTag = process.tag;
exports.timerTag = setTimeout.tag;
exports.globalIsThis = global === globalThis;
try { throw new Error("stack-marker"); } catch (err) { exports.stack = String(err.stack || ""); }
`);
files.set("npm://pkg/builtins.js", `
const EventEmitter = require("events");
const Stream = require("stream");
const assert = require("assert");
const bufferMod = require("node:buffer");
exports.ee = typeof EventEmitter === "function" && typeof EventEmitter.once === "function";
exports.stream = typeof Stream === "function" && typeof Stream.Readable === "function";
exports.assertFn = typeof assert === "function" && typeof assert.strictEqual === "function";
exports.bufferNs = bufferMod !== bufferMod.Buffer && bufferMod.Buffer.tag === "injected-buffer";
`);
const BufferFn = function Buffer() {};
BufferFn.tag = "injected-buffer";
const processObj = { tag: "injected-process", cwd() { return "/"; } };
const setTimeoutFn = function setTimeout() {};
setTimeoutFn.tag = "injected-timer";
const EventEmitter = function EventEmitter() {};
EventEmitter.once = function once() {};
const Stream = function Stream() {};
Stream.Readable = function Readable() {};
const assertFn = function assert() {};
assertFn.strictEqual = function strictEqual() {};
const builtins = {
  "node:buffer": { Buffer: BufferFn },
  "node:process": processObj,
  "node:timers": {
    setTimeout: setTimeoutFn,
    clearTimeout() {},
    setInterval() {},
    clearInterval() {},
    setImmediate() {},
    clearImmediate() {},
  },
  "node:events": { EventEmitter },
  "node:stream": { Stream },
  "node:assert": assertFn,
};
function getBuiltinModule(id) {
  const key = typeof id === "string" && id.startsWith("node:") ? id : "node:" + id;
  return builtins[key];
}
const host = {
  resolveCjs(parentId, specifier) {
    const builtinsMap = {
      "node:buffer": "node:buffer",
      buffer: "node:buffer",
      "node:process": "node:process",
      process: "node:process",
      "node:timers": "node:timers",
      timers: "node:timers",
      events: "node:events",
      "node:events": "node:events",
      stream: "node:stream",
      "node:stream": "node:stream",
      assert: "node:assert",
      "node:assert": "node:assert",
    };
    if (Object.prototype.hasOwnProperty.call(builtinsMap, specifier)) {
      return { kind: "builtin", id: builtinsMap[specifier] };
    }
    if (specifier.startsWith("./")) {
      const slash = parentId.lastIndexOf("/");
      const id = parentId.slice(0, slash + 1) + specifier.slice(2);
      return { kind: "cjs", id, dirname: id.slice(0, id.lastIndexOf("/")) };
    }
    throw new Error("unexpected specifier " + specifier);
  },
  loadCjsSource(id) {
    const text = files.get(id);
    if (text === undefined) throw new Error("missing " + id);
    return text;
  },
  canCreateRequire() { return { allowed: false }; },
  allowFacade(url) {
    return { allowed: files.has(url), dirname: url.slice(0, url.lastIndexOf("/")) };
  },
};
const runtime = createNpmCjsRuntime(host, getBuiltinModule);
const shadow = runtime.requireNpm("npm://pkg/shadow.js");
const plain = runtime.requireNpm("npm://pkg/plain.js");
const loaded = runtime.requireNpm("npm://pkg/builtins.js");
if (shadow.bufferTag !== "injected-buffer") throw new Error("shadow buffer " + shadow.bufferTag);
if (shadow.processTag !== "injected-process") throw new Error("shadow process");
if (shadow.timerTag !== "injected-timer") throw new Error("shadow timer");
if (shadow.globalIsThis !== true) throw new Error("shadow global");
if (plain.bufferTag !== "injected-buffer") throw new Error("outer buffer " + plain.bufferTag);
if (plain.processTag !== "injected-process") throw new Error("outer process");
if (plain.timerTag !== "injected-timer") throw new Error("outer timer");
if (plain.globalIsThis !== true) throw new Error("outer global");
if (!plain.stack.includes("npm://pkg/plain.js")) throw new Error("sourceURL missing: " + plain.stack);
if (!loaded.ee || !loaded.stream || !loaded.assertFn || !loaded.bufferNs) {
  throw new Error("builtin shape " + JSON.stringify(loaded));
}
if (globalThis.Buffer !== before.Buffer) throw new Error("leaked Buffer");
if (globalThis.process !== before.process) throw new Error("leaked process");
if (globalThis.setTimeout !== before.setTimeout) throw new Error("leaked setTimeout");
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(harness)
        .arg(source)
        .output()
        .expect("node is required to check the CJS wrapper");
    if !output.status.success() {
        panic!(
            "wrapper check failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
