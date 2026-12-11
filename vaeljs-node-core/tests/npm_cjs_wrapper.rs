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

files.set("npm://pkg/probe-dep.js", `
exports.probe = function probe() {
  const caller = probe.caller;
  return {
    hasCaller: typeof caller === "function",
    callerArgCount: caller && caller.arguments ? caller.arguments.length : -1,
    callerCallerIsNull: caller ? caller.caller === null : false,
  };
};
`);
files.set("npm://pkg/probe-caller.js", `
const dep = require("./probe-dep.js");
exports.topThisIsExports = (this === exports);
exports.sloppyBareThis = (function () { return this === globalThis; })();
exports.res = dep.probe();
`);
files.set("npm://pkg/probe-strict.js", `
"use strict";
exports.strictBareThis = (function () { return this === undefined; })();
`);
files.set("npm://pkg/probe-var-exports.js", `
var exports = module.exports = { ok: 42 };
exports.extra = true;
`);
const callerRes = runtime.requireNpm("npm://pkg/probe-caller.js");
if (!callerRes.topThisIsExports) throw new Error("top-level this !== exports");
if (!callerRes.sloppyBareThis) throw new Error("sloppy bare call lost globalThis");
if (!callerRes.res.hasCaller || callerRes.res.callerArgCount !== 0 || !callerRes.res.callerCallerIsNull) {
  throw new Error("caller activation privacy check failed: " + JSON.stringify(callerRes.res));
}
const hasInstanceDescriptor = Object.getOwnPropertyDescriptor(SyntaxError, Symbol.hasInstance);
try {
  Object.defineProperty(SyntaxError, Symbol.hasInstance, { configurable: true, value: () => false });
  if (!runtime.requireNpm("npm://pkg/probe-strict.js").strictBareThis) {
    throw new Error("directive prologue 'use strict' failed");
  }
} finally {
  if (hasInstanceDescriptor) Object.defineProperty(SyntaxError, Symbol.hasInstance, hasInstanceDescriptor);
  else delete SyntaxError[Symbol.hasInstance];
}
const varExports = runtime.requireNpm("npm://pkg/probe-var-exports.js");
if (varExports.ok !== 42 || varExports.extra !== true) {
  throw new Error("var exports = module.exports pattern failed");
}
for (const [index, [prefix, strict]] of [
  ["", false],
  ['"prior\u2028directive"; "use strict";\n', true],
  ['"prior\u2029directive"; "use strict";\n', true],
  ['<!-- leading comment\n"use strict";\n', true],
  ['"use\\u0020strict";\n', false],
  [' /* leading */ // line\u2028// next\u2029// CR\r// LF\n"prior";\n"use strict";\n', true],
  ["/* block\ncomment */ 'prior'\n'use strict'\n", true],
  ['"prior\\x20directive"; /* gap */ "use strict";\n', true],
  ['"use\\x20strict";\n', false],
  ['"use strict"\n+"";\n', false],
  ['"use strict"\n!function () {}();\n', true],
  ['"use strict"\n++globalThis.__vaelDirectiveProbe;\n', true],
  ['"use strict"\nin {};\n', false],
  ['"use strict"\ninstanceof String;\n', false],
  ['"use strict"\n.5;\n', true],
].entries()) {
  const id = `npm://pkg/bare-${index}.js`;
  files.set(id, prefix + `
var exports; var module; var require; var __filename; var __dirname;
exports.ok = 1;
exports.self = exports === module.exports;
exports.buffer = require("node:buffer").Buffer.tag;
exports.file = __filename;
exports.dir = __dirname;
exports.strict = (function () { return this === undefined; })();
exports.probe = require("./probe-dep.js").probe();
module.exports.extra = 2;
`);
  const result = runtime.requireNpm(id);
  if (result.ok !== 1 || result.extra !== 2 || !result.self
      || result.buffer !== "injected-buffer" || result.file !== id
      || result.dir !== "npm://pkg" || result.strict !== strict) {
    throw new Error("bare var bindings / directive semantics failed: " + index);
  }
  if (!strict) {
    if (!result.probe.hasCaller || result.probe.callerArgCount !== 0 || !result.probe.callerCallerIsNull) {
      throw new Error("sloppy bare var caller privacy failed");
    }
  } else if (result.probe.hasCaller) {
    throw new Error("strict caller reflected capability-bearing arguments");
  }
}
files.set("npm://pkg/hoist.js", "function require() { return 42; } module.exports = require();");
if (runtime.requireNpm("npm://pkg/hoist.js") !== 42) throw new Error("function hoisting lost");
files.set("npm://pkg/alias.js", "var __vael_e; exports.ok = 1;");
if (runtime.requireNpm("npm://pkg/alias.js").ok !== 1) throw new Error("parameter scope collision");
let illegalStrict = false;
try { new Function('return function (exports = undefined) { "use strict"; };'); }
catch (err) { illegalStrict = err instanceof SyntaxError; }
if (!illegalStrict) throw new Error("engine accepted strict non-simple parameters");
for (const [index, body] of ['const = ;', '"use strict"; with ({}) {}'].entries()) {
  const id = `npm://pkg/syntax-${index}.js`;
  files.set(id, body);
  let rejected = false;
  try { runtime.requireNpm(id); } catch (err) { rejected = err instanceof SyntaxError; }
  if (!rejected) throw new Error("native syntax error lost");
}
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
