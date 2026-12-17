import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";

import { initSync, playground_info, run_playground } from "./pkg/vaeljs_playground_wasm.js";

const thisFilePath = fileURLToPath(import.meta.url);
const here = path.dirname(thisFilePath);
const wasmPath = path.join(here, "pkg", "vaeljs_playground_wasm_bg.wasm");

let cachedWasmBytes = null;
let activeWorker = null;
let callSeq = 0;

function ensureWorker() {
  if (activeWorker === null) {
    if (cachedWasmBytes === null) {
      cachedWasmBytes = new Uint8Array(fs.readFileSync(wasmPath));
    }
    activeWorker = new Worker(thisFilePath, { workerData: { wasmBytes: cachedWasmBytes } });
  }
  return activeWorker;
}

async function closeWorker() {
  if (activeWorker !== null) {
    const worker = activeWorker;
    activeWorker = null;
    await Promise.resolve(worker.terminate());
  }
}

/**
 * Production Dedicated Web Worker isolation contract: executes `run_playground`
 * inside a dedicated worker thread, catches any host `RangeError` or
 * `WebAssembly.RuntimeError` (or unexpected worker exit), immediately terminates
 * the tainted Worker + Wasm instance, and spawns a fresh Worker on the next call.
 */
function callWorker(kind, req) {
  const worker = ensureWorker();
  const id = ++callSeq;
  return new Promise((resolve, reject) => {
    let settled = false;
    const cleanup = () => {
      worker.removeListener("message", onMessage);
      worker.removeListener("error", onError);
      worker.removeListener("exit", onExit);
    };
    const onMessage = async (msg) => {
      if (!msg || msg.id !== id || settled) return;
      settled = true;
      cleanup();
      if (msg.ok) {
        resolve(msg.data);
        return;
      }
      if (msg.trapped) {
        await closeWorker();
        resolve({
          ok: false,
          stdout: "",
          stderr: "",
          error: msg.error,
          testReport: null,
          files: {},
          binaryFiles: [],
          trapped: true,
        });
        return;
      }
      reject(new Error(msg.error || "worker invocation failed"));
    };
    const onError = async (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      await closeWorker();
      resolve({
        ok: false,
        stdout: "",
        stderr: "",
        error: err instanceof Error ? `${err.name}: ${err.message}` : String(err),
        testReport: null,
        files: {},
        binaryFiles: [],
        trapped: true,
      });
    };
    const onExit = (code) => {
      if (settled) return;
      settled = true;
      cleanup();
      if (activeWorker === worker) {
        activeWorker = null;
      }
      resolve({
        ok: false,
        stdout: "",
        stderr: "",
        error: `worker exited unexpectedly with code ${code}`,
        testReport: null,
        files: {},
        binaryFiles: [],
        trapped: true,
      });
    };
    worker.on("message", onMessage);
    worker.once("error", onError);
    worker.once("exit", onExit);
    worker.postMessage({ id, kind, req });
  });
}

function runIsolated(req) {
  return callWorker("run", req);
}

async function runSuite() {
// 0. playground_info()
{
  const info = await callWorker("info", null);
  assert.equal(info.engine, "vael-lite");
  assert.equal(info.target, "wasm32-unknown-unknown");
  for (const modName of [
    "vael:ansi",
    "vael:assert",
    "vael:crypto",
    "vael:darwin/plist",
    "vael:dotenv",
    "vael:fmt",
    "vael:fs",
    "vael:html",
    "vael:os/env",
    "vael:template",
    "vael:test",
    "vael:uuid",
    "vael:win32/pe",
  ]) {
    assert.ok(info.modules.includes(modName), `missing module ${modName}`);
  }
  console.log("0. playground_info ok:", info.modules.length, "modules");
}

// 1. Multi-file .ts and .vts/.vjs import
{
  const res = await runIsolated({
    entry: "main.ts",
    files: {
      "main.ts": `import { greet } from "./helper.ts"; console.log(greet("Wasm"));`,
      "helper.ts": `export function greet(name: string): string { return \`Hello, \${name}!\`; }`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "Hello, Wasm!\n");

  const vtsRes = await runIsolated({
    entry: "/main.vts",
    files: {
      "/main.vts": `import { mul } from "./helper.vjs";\nconst out: number = mul(6, 7);\nconsole.log(out);`,
      "/helper.vjs": `export const mul = (a, b) => a * b;`,
    },
  });
  assert.notEqual(vtsRes.trapped, true);
  assert.equal(vtsRes.ok, true, vtsRes.error);
  assert.equal(vtsRes.stdout, "42\n");
  console.log("1. multi-file TypeScript (.ts/.vts/.vjs) import ok");
}

// 1a. Microtask TLA in a typed module graph and test registration after await.
{
  const res = await runIsolated({
    entry: "/main.vts",
    mode: "test",
    files: {
      "/main.vts": `
        import test from "vael:test";
        import { answer, bump } from "./middle.ts";
        const initial: number = await Promise.resolve(answer);
        test("registered after TLA", async () => {
          await bump();
          if (initial !== 41 || answer !== 42) throw Error("live binding");
        });`,
      "/middle.ts": `export { answer, bump } from "./leaf.vts";`,
      "/leaf.vts": `
        export let answer: number = 0;
        answer = await Promise.resolve(41);
        export async function bump() { await 0; answer++; }`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.equal(res.testReport.total, 1);
  assert.equal(res.testReport.passed, 1);

  for (const [leaf, message] of [
    [`await Promise.reject(new Error("playground TLA rejected"));`, /playground TLA rejected/],
    [`await new Promise(() => {});`, /top-level await could not settle/],
  ]) {
    const failed = await runIsolated({
      entry: "/main.vts",
      files: {
        "/main.vts": `import "./leaf.ts"; console.log("must not run");`,
        "/leaf.ts": leaf,
      },
    });
    assert.notEqual(failed.trapped, true);
    assert.equal(failed.ok, false);
    assert.match(failed.error, message);
    assert.equal(failed.stdout, "");
  }
  console.log("1a. module-graph TLA, test registration and clean failures ok");
}

// 1b. QuickJS patches behave the same way in the Worker and native Lite.
{
  const lateImport = await runIsolated({
    entry: "/main.js",
    files: {
      "/main.js": `
        import * as parent from "./parent.js";
        const { read } = await import("./outer.js");
        if (read() !== parent.value) throw Error("late import lost the binding");
        console.log(read());`,
      "/outer.js": `import { value } from "./parent.js"; export const read = () => value;`,
      "/parent.js": `export { value } from "./leaf.js";`,
      "/leaf.js": `export const value = await Promise.resolve(42);`,
    },
  });
  assert.notEqual(lateImport.trapped, true);
  assert.equal(lateImport.ok, true, lateImport.error);
  assert.equal(lateImport.stdout, "42\n");

  const rejectionOrder = await runIsolated({
    entry: "/main.js",
    files: {
      "/main.js": `
        globalThis.gate = Promise.withResolvers();
        globalThis.aStarted = Promise.withResolvers();
        const trace = [];
        function observe(promise, label) {
          return promise.then(() => { throw Error(label + " fulfilled"); }, () => trace.push(label));
        }
        const b = observe(import("./b.js"), "B");
        const a = observe(import("./a.js"), "A");
        await aStarted.promise;
        gate.reject("expected");
        await Promise.all([a, b]);
        console.log(trace.join(", "));`,
      "/a.js": `import "./started.js"; import "./b.js";`,
      "/started.js": `globalThis.aStarted.resolve();`,
      "/b.js": `await globalThis.gate.promise;`,
    },
  });
  assert.notEqual(rejectionOrder.trapped, true);
  assert.equal(rejectionOrder.ok, true, rejectionOrder.error);
  assert.equal(rejectionOrder.stdout, "B, A\n");
  console.log("1b. late import and dependency-first rejection ok");
}

// 1c. Unicode sets and case folding are handled by QuickJS inside the Worker.
{
  const regexp = await runIsolated({
    entry: "/main.js",
    files: {
      "/main.js": `
        console.log(/-256(?:color)?$/iv.test("x-256color"));
        console.log(/[\\p{ASCII}&&\\p{Letter}]/v.test("a"));
        console.log(/[\\p{ASCII}&&\\p{Letter}]/v.test("1"));`,
    },
  });
  assert.notEqual(regexp.trapped, true);
  assert.equal(regexp.ok, true, regexp.error);
  assert.equal(regexp.stdout, "true\ntrue\nfalse\n");
  console.log("1c. RegExp /v case folding and set intersection ok");
}

// 2. vael:fmt + vael:ansi styled ANSI output (color: true)
{
  const res = await runIsolated({
    entry: "/main.ts",
    color: true,
    files: {
      "/main.ts": `
import { isColorEnabled, red, rgb24 } from "vael:ansi";
import { printf } from "vael:fmt/printf";
printf("%s|%s|%s\\n", String(isColorEnabled()), red("hi"), rgb24(12, 34, 56, "tc"));
console.error("stderr-ok");
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.ok(
    res.stdout.includes("true|\x1b[31mhi\x1b[39m|\x1b[38;2;12;34;56mtc\x1b[39m"),
    res.stdout,
  );
  assert.equal(res.stderr, "stderr-ok\n");
  console.log("2. vael:fmt + vael:ansi TrueColor ok");
}

// 3. vael:template Sprig rendering + non-hermetic rejection in Wasm
{
  const res = await runIsolated({
    entry: "/main.ts",
    files: {
      "/main.ts": `
import { render } from "vael:template";
console.log(render("{{ upper .name }}", { name: "vael" }));
let nonHermeticErr = "";
try {
  render("{{ now }}", {}, { hermetic: false });
} catch (err) {
  nonHermeticErr = err.code || err.message;
}
console.log("err=" + nonHermeticErr);
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.ok(res.stdout.startsWith("VAEL\nerr=INVALID_DATA"), res.stdout);
  console.log("3. vael:template Sprig rendering + wasm32 hermetic guard ok");
}

// 4. vael:crypto (blake3, createHash("sha256"), encrypt/decrypt AES-256-GCM)
{
  const res = await runIsolated({
    entry: "/main.ts",
    files: {
      "/main.ts": `
import { blake3, createHash, decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
const b3 = blake3(new Uint8Array([97, 98, 99]));
const sha = createHash("sha256").update("abc").digest("hex");
const key = generateEnvelopeKey();
const sealed = encrypt(key, new Uint8Array([1, 2, 3, 4]));
const opened = decrypt(key, sealed);
console.log(b3.byteLength, sha.length, opened.join(","));
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "32 64 1,2,3,4\n");
  console.log("4. vael:crypto ok");
}

// 5. vael:uuid (v4 and v7 via host clock — zero SystemTime::now panic!)
{
  const res = await runIsolated({
    entry: "/main.ts",
    files: {
      "/main.ts": `
import { v4, v7 } from "vael:uuid";
const u4 = v4();
const u7 = v7();
const re = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
if (!re.test(u4) || !re.test(u7)) throw new Error("invalid uuid");
console.log(u4[14], u7[14]);
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "4 7\n");
  console.log("5. vael:uuid v4/v7 ok");
}

// 6. vael:fs virtual in-memory operations + traversal rejection
{
  const res = await runIsolated({
    entry: "/main.ts",
    files: {
      "/main.ts": `
import * as fs from "vael:fs";
for (const name of ["exists", "remove", "readDir"]) if (name in fs) throw new Error("obsolete export");
fs.mkdirSync("/notes");
fs.writeTextFileSync("/notes/hello.txt", "hello virtual fs");
fs.writeFileSync("/notes/raw.bin", new Uint8Array([0xff, 0x00]));
if (!fs.statSync("/notes/hello.txt").isFile) throw new Error("missing file");
if (fs.readTextFileSync("/notes/hello.txt") !== "hello virtual fs") throw new Error("bad read");
if (fs.lstatSync("/notes/hello.txt").size !== 16) throw new Error("bad fs.lstatSync");
if (fs.realpathSync("./notes/hello.txt") !== "/notes/hello.txt") throw new Error("bad fs.realpathSync");
const entries = [...fs.readdirSync("/notes")];
if (entries.length !== 2 || entries[0].name !== "hello.txt") throw new Error("bad readDir");
let code = "";
try {
  fs.readTextFileSync("../etc/passwd");
} catch (err) {
  code = err.code;
}
if (code !== "VAEL_FS_INVALID_PATH") throw new Error("expected traversal rejection, got " + code);
console.log("fs-ok");
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "fs-ok\n");
  assert.equal(res.files["/notes/hello.txt"], "hello virtual fs");
  assert.deepEqual(res.binaryFiles, ["/notes/raw.bin"]);
  console.log("6. vael:fs + traversal rejection ok");
}

// 7. vael:test + vael:assert in "test" mode
{
  const res = await runIsolated({
    entry: "/math.test.ts",
    mode: "test",
    files: {
      "/math.test.ts": `
import { test } from "vael:test";
import assert from "vael:assert";
test("adds", () => assert(2 + 2 === 4));
test("subtracts", () => assert(5 - 2 === 3));
test("fails", () => assert(false, "expected failure"));
`,
    },
  });
  assert.notEqual(res.trapped, true);
  assert.equal(res.ok, false);
  assert.deepEqual(res.testReport.total, 3);
  assert.equal(res.testReport.passed, 2);
  assert.equal(res.testReport.failed, 1);
  assert.equal(res.testReport.results.length, 1);
  console.log("7. vael:test + vael:assert testReport ok");
}

// 8. Runtime DoS, valid complex TS, oversized TS cap, trap isolation, & template DoS
{
  // QuickJS runtime DoS bounds MUST reject without trapping Wasm.
  const loopRes = await runIsolated({
    entry: "/loop.js",
    interruptBudget: 10,
    files: { "/loop.js": "while (true) {}" },
  });
  assert.notEqual(loopRes.trapped, true);
  assert.equal(loopRes.ok, false);
  assert.ok(loopRes.error);

  const recRes = await runIsolated({
    entry: "/rec.js",
    files: { "/rec.js": "function f(n) { return f(n + 1) + 1; } f(0);" },
  });
  assert.notEqual(recRes.trapped, true);
  assert.equal(recRes.ok, false);
  assert.ok(recRes.error && /stack|RangeError|call stack/i.test(recRes.error), recRes.error);

  const oomRes = await runIsolated({
    entry: "/oom.js",
    memoryLimitBytes: 1024 * 1024,
    files: { "/oom.js": "const a = []; while (true) { a.push(new Uint8Array(65536)); }" },
  });
  assert.notEqual(oomRes.trapped, true);
  assert.equal(oomRes.ok, false);
  assert.ok(oomRes.error);

  // Oversized .ts / .mts / .vts (> 64 KiB = 65536 bytes) rejected cleanly without trapping Wasm;
  // > 64 KiB .js still executes cleanly.
  const bigTs = "const x: number = 1;\n" + "// a\n".repeat(16500);
  assert.ok(bigTs.length > 65536);
  for (const name of ["/big.ts", "/big.mts", "/big.vts"]) {
    const res = await runIsolated({ entry: name, files: { [name]: bigTs } });
    assert.notEqual(res.trapped, true, `${name} must not trap Wasm`);
    assert.equal(res.ok, false, name);
    assert.ok(res.error && res.error.includes("65536"), res.error);
  }
  const bigJs = "// comment\n".repeat(8000) + "console.log('js-88k-ok');";
  assert.ok(bigJs.length > 65536);
  const bigJsRes = await runIsolated({ entry: "/big.js", files: { "/big.js": bigJs } });
  assert.notEqual(bigJsRes.trapped, true);
  assert.equal(bigJsRes.ok, true, bigJsRes.error);
  assert.equal(bigJsRes.stdout, "js-88k-ok\n");

  const dynTsRes = await runIsolated({
    entry: "/dyn.js",
    files: {
      "/dyn.js": `
import { writeTextFileSync } from "vael:fs";
writeTextFileSync("/gen.ts", "(".repeat(70000));
await import("/gen.ts");
`,
    },
  });
  assert.notEqual(dynTsRes.trapped, true);
  assert.equal(dynTsRes.ok, false);
  assert.ok(dynTsRes.error && dynTsRes.error.includes("65536"), dynTsRes.error);

  // Valid complex TypeScript (zero false positives, zero traps).
  let iface = "interface Api {\n";
  for (let i = 1; i <= 150; i++) {
    iface += `  m${String(i).padStart(3, "0")}: () => Promise<void>;\n`;
  }
  iface += "}\nconst k: keyof Api = 'm001';\nconsole.log(k);\n";
  const ifaceRes = await runIsolated({ entry: "/iface.ts", files: { "/iface.ts": iface } });
  assert.notEqual(ifaceRes.trapped, true);
  assert.equal(ifaceRes.ok, true, ifaceRes.error);
  assert.equal(ifaceRes.stdout, "m001\n");

  let cmpCode = "const a = 0, b = 3; const flags: boolean[] = [";
  for (let i = 0; i < 80; i++) {
    cmpCode += i % 2 === 0 ? `a < ${i}, ` : `b < ${i}, `;
  }
  cmpCode += "];\nconsole.log(flags.length);\n";
  const cmpRes = await runIsolated({ entry: "/cmp.ts", files: { "/cmp.ts": cmpCode } });
  assert.notEqual(cmpRes.trapped, true);
  assert.equal(cmpRes.ok, true, cmpRes.error);
  assert.equal(cmpRes.stdout, "80\n");

  const reTplRes = await runIsolated({
    entry: "/re-tpl.ts",
    files: {
      "/re-tpl.ts":
        "const re: RegExp = /`/;\nconst s: string = `${1 + 2}`;\nconsole.log(re.test('`'), s);",
    },
  });
  assert.notEqual(reTplRes.trapped, true);
  assert.equal(reTplRes.ok, true, reTplRes.error);
  assert.equal(reTplRes.stdout, "true 3\n");

  // Adversarial deep TypeScript payloads (<= 64 KiB): must be cleanly contained
  // (either `{ ok: false }` / valid return OR caught host/Wasm trap + fresh-instance respawn)
  // and MUST allow subsequent normal execution in a fresh instance.
  const deepTsCases = [
    ["parens-2000", "(".repeat(2000) + "1" + ")".repeat(2000) + ";"],
    ["regex-parens-2000", "const r = /`/;\n" + "(".repeat(2000) + "1" + ")".repeat(2000) + ";"],
    ["bang-4000", "const x = " + "!".repeat(4000) + "1;"],
    ["add-4000", "1" + "+1".repeat(4000) + ";"],
    ["as-1500", "1" + " as any".repeat(1500) + ";"],
    ["if-1500", "if(1)".repeat(1500) + "1;"],
    ["gen-1500", "type T = " + "A<".repeat(1500) + "number" + ">".repeat(1500) + ";"],
    ["arrow-1500", "const f = " + "a=>".repeat(1500) + "1;"],
    ["label-2000", "L:".repeat(2000) + "1;"],
    ["obj-arrow-1500", "const x = " + "({k:a=>".repeat(1500) + "1" + "})".repeat(1500) + ";"],
  ];
  const utf8Encoder = new TextEncoder();
  let trapRespawns = 0;
  for (const [label, code] of deepTsCases) {
    assert.ok(utf8Encoder.encode(code).byteLength <= 65536, `${label} exceeded 64 KiB`);
    const res = await runIsolated({ entry: `/${label}.ts`, files: { [`/${label}.ts`]: code } });
    assert.equal(typeof res.ok, "boolean", `${label} must return valid response object`);
    if (res.trapped) {
      assert.equal(res.ok, false);
      assert.ok(res.error);
      trapRespawns++;
    }
    const after = await runIsolated({
      entry: "/probe.ts",
      files: { "/probe.ts": `const tag: string = "${label}-recovered"; console.log(tag);` },
    });
    assert.notEqual(after.trapped, true, `probe after ${label} trapped unexpectedly`);
    assert.equal(after.ok, true, after.error);
    assert.equal(after.stdout, `${label}-recovered\n`);
  }

  // Template + Sprig DoS cases MUST return cleanly without trapping Wasm.
  const tplDosRes = await runIsolated({
    entry: "/tpl-dos.js",
    files: {
      "/tpl-dos.js": `
import { render } from "vael:template";
import assert from "vael:assert";
for (const src of [
  "{{ " + "(".repeat(2000) + "1" + ")".repeat(2000) + " }}",
  "{{ until 10001 }}",
  '{{ $s := "aaaa" }}{{ $s1 := replace "a" $s $s }}{{ $s2 := replace "a" $s1 $s1 }}{{ $s3 := replace "a" $s2 $s2 }}{{ $s4 := replace "a" $s3 $s3 }}{{ $s5 := replace "a" $s4 $s4 }}{{ $s6 := replace "a" $s5 $s5 }}{{ $s7 := replace "a" $s6 $s6 }}{{ $s8 := replace "a" $s7 $s7 }}{{ $s9 := replace "a" $s8 $s8 }}{{ $s10 := replace "a" $s9 $s9 }}{{ $s11 := replace "a" $s10 $s10 }}{{ $s12 := replace "a" $s11 $s11 }}{{ $s13 := replace "a" $s12 $s12 }}{{ $s14 := replace "a" $s13 $s13 }}{{ $s14 }}',
  '{{ indent 400000000 "a" }}',
  '{{ indent "400000000" "a" }}',
  '{{ nindent 10000 (repeat 10000 "\\\\n") }}',
  '{{ $s := repeat 1000 "a" }}{{ $x := regexReplaceAll "a" $s $s }}{{ regexReplaceAll "a" $x $x }}',
  '{{ $s := repeat 1000 "a" }}{{ $x := regexReplaceAllLiteral "a" $s $s }}{{ mustRegexReplaceAllLiteral "a" $x $x }}',
  '{{ wrapWith 1 (repeat 100000 "x") (repeat 100000 "a ") }}',
  '{{ join (repeat 100000 "x") (splitList "" (repeat 10000 "a")) }}',
  '{{ split "" (repeat 200000 "a") }}',
  '{{ $x := list "a" }}' + '{{ $x := list $x }}'.repeat(100) + '{{ $x }}',
  '{{ fromJson (repeat 500 "[") }}',
]) {
  let caught = null;
  try { render(src, {}); } catch (e) { caught = e; }
  assert(caught && caught.code === "LIMIT_EXCEEDED", "template attack must throw LIMIT_EXCEEDED: " + src.slice(0, 60) + " got " + (caught && caught.code));
}
let dataThrew = false;
const shared1k = "a".repeat(1024);
try { render("{{ len .items }}", { items: new Array(2000).fill(shared1k) }); } catch (e) {
  dataThrew = e.code === "INVALID_DATA";
}
assert(dataThrew, "template shared-string data amplification must throw INVALID_DATA");
console.log("tpl-dos-blocked");
`,
    },
  });
  assert.notEqual(tplDosRes.trapped, true, tplDosRes.error);
  assert.equal(tplDosRes.ok, true, tplDosRes.error);
  assert.equal(tplDosRes.stdout, "tpl-dos-blocked\n");

  const finalOk = await runIsolated({
    entry: "/ok.ts",
    files: { "/ok.ts": `const msg: string = "wasm-recovered"; console.log(msg);` },
  });
  assert.notEqual(finalOk.trapped, true);
  assert.equal(finalOk.ok, true, finalOk.error);
  assert.equal(finalOk.stdout, "wasm-recovered\n");
  console.log(
    `8. DoS bounds + 64 KiB TS cap + trap isolation (${trapRespawns} trap respawns) + template DoS ok`,
  );
}

console.log("ALL 8 REAL WASM SMOKE CHECKS PASSED");
}

if (!isMainThread) {
  initSync({ module: workerData.wasmBytes });
  parentPort.on("message", ({ id, kind, req }) => {
    try {
      const raw = kind === "info" ? playground_info() : run_playground(JSON.stringify(req));
      parentPort.postMessage({ id, ok: true, data: JSON.parse(raw) });
    } catch (err) {
      const isTrap =
        err instanceof WebAssembly.RuntimeError ||
        err instanceof RangeError ||
        (err && (err.name === "RangeError" || err.name === "RuntimeError"));
      parentPort.postMessage({
        id,
        ok: false,
        trapped: Boolean(isTrap),
        error: err instanceof Error ? `${err.name}: ${err.message}` : String(err),
      });
    }
  });
} else {
  runSuite()
    .catch((err) => {
      console.error(err);
      process.exitCode = 1;
    })
    .finally(async () => {
      await closeWorker();
    });
}
