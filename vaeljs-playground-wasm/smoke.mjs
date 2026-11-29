import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { initSync, playground_info, run_playground } from "./pkg/vaeljs_playground_wasm.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmPath = path.join(here, "pkg", "vaeljs_playground_wasm_bg.wasm");
const wasmBytes = fs.readFileSync(wasmPath);

initSync({ module: wasmBytes });

function run(req) {
  return JSON.parse(run_playground(JSON.stringify(req)));
}

// 0. playground_info()
const info = JSON.parse(playground_info());
assert.equal(info.engine, "vael-lite");
assert.equal(info.target, "wasm32-unknown-unknown");
for (const mod of [
  "vael:ansi",
  "vael:assert",
  "vael:crypto",
  "vael:fmt",
  "vael:fs",
  "vael:template",
  "vael:test",
  "vael:uuid",
]) {
  assert.ok(info.modules.includes(mod), `missing module ${mod}`);
}
console.log("0. playground_info ok:", info.modules.length, "modules");

// 1. Multi-file .ts import
{
  const res = run({
    entry: "main.ts",
    files: {
      "main.ts": `import { greet } from "./helper.ts"; console.log(greet("Wasm"));`,
      "helper.ts": `export function greet(name: string): string { return \`Hello, \${name}!\`; }`,
    },
  });
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "Hello, Wasm!\n");
  console.log("1. multi-file TypeScript import ok");
}

// 2. vael:fmt + vael:ansi styled ANSI output (color: true)
{
  const res = run({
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
  const res = run({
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
  assert.equal(res.ok, true, res.error);
  assert.ok(res.stdout.startsWith("VAEL\nerr=INVALID_DATA"), res.stdout);
  console.log("3. vael:template Sprig rendering + wasm32 hermetic guard ok");
}

// 4. vael:crypto (blake3, createHash("sha256"), encrypt/decrypt AES-256-GCM)
{
  const res = run({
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
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "32 64 1,2,3,4\n");
  console.log("4. vael:crypto ok");
}

// 5. vael:uuid (v4 and v7 via host clock — zero SystemTime::now panic!)
{
  const res = run({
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
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "4 7\n");
  console.log("5. vael:uuid v4/v7 ok");
}

// 6. vael:fs virtual in-memory operations + traversal rejection
{
  const res = run({
    entry: "/main.ts",
    files: {
      "/main.ts": `
import { exists, lstat, mkdir, readDir, readTextFile, realpath, writeFile, writeTextFile } from "vael:fs";
mkdir("/notes");
writeTextFile("/notes/hello.txt", "hello virtual fs");
writeFile("/notes/raw.bin", new Uint8Array([0xff, 0x00]));
if (!exists("/notes/hello.txt")) throw new Error("missing file");
if (readTextFile("/notes/hello.txt") !== "hello virtual fs") throw new Error("bad read");
if (lstat("/notes/hello.txt").size !== 16) throw new Error("bad lstat");
if (realpath("./notes/hello.txt") !== "/notes/hello.txt") throw new Error("bad realpath");
const entries = readDir("/notes");
if (entries.length !== 2 || entries[0].name !== "hello.txt") throw new Error("bad readDir");
let code = "";
try {
  readTextFile("../etc/passwd");
} catch (err) {
  code = err.code;
}
if (code !== "VAEL_FS_INVALID_PATH") throw new Error("expected traversal rejection, got " + code);
console.log("fs-ok");
`,
    },
  });
  assert.equal(res.ok, true, res.error);
  assert.equal(res.stdout, "fs-ok\n");
  assert.equal(res.files["/notes/hello.txt"], "hello virtual fs");
  assert.deepEqual(res.binaryFiles, ["/notes/raw.bin"]);
  console.log("6. vael:fs + traversal rejection ok");
}

// 7. vael:test + vael:assert in "test" mode
{
  const res = run({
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
  assert.equal(res.ok, false);
  assert.deepEqual(res.testReport.total, 3);
  assert.equal(res.testReport.passed, 2);
  assert.equal(res.testReport.failed, 1);
  assert.equal(res.testReport.results.length, 1);
  console.log("7. vael:test + vael:assert testReport ok");
}

// 8. Adversarial DoS tests + deep TS nesting + clean Wasm recovery
{
  const loopRes = run({
    entry: "/loop.js",
    interruptBudget: 10,
    files: { "/loop.js": "while (true) {}" },
  });
  assert.equal(loopRes.ok, false);
  assert.ok(loopRes.error);

  const recRes = run({
    entry: "/rec.js",
    files: { "/rec.js": "function f(n) { return f(n + 1) + 1; } f(0);" },
  });
  assert.equal(recRes.ok, false);
  assert.ok(recRes.error && /stack|RangeError|call stack/i.test(recRes.error), recRes.error);

  const oomRes = run({
    entry: "/oom.js",
    memoryLimitBytes: 1024 * 1024,
    files: { "/oom.js": "const a = []; while (true) { a.push(new Uint8Array(65536)); }" },
  });
  assert.equal(oomRes.ok, false);
  assert.ok(oomRes.error);

  const deepTsRes = run({
    entry: "/deep.ts",
    files: { "/deep.ts": "(".repeat(2000) + "1" + ")".repeat(2000) + ";" },
  });
  assert.equal(deepTsRes.ok, false);
  assert.ok(deepTsRes.error && /nesting depth/i.test(deepTsRes.error), deepTsRes.error);

  const recovery = run({
    entry: "/ok.ts",
    files: { "/ok.ts": `const msg: string = "wasm-recovered"; console.log(msg);` },
  });
  assert.equal(recovery.ok, true, recovery.error);
  assert.equal(recovery.stdout, "wasm-recovered\n");
  console.log("8. adversarial DoS + deep TS nesting + Wasm recovery ok");
}

console.log("ALL 8 REAL WASM SMOKE CHECKS PASSED");
