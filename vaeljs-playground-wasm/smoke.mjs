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

  // Oversized .ts / .mts (> 16 KiB) rejected cleanly preflight and via runtime vael:fs import;
  // oversized .js (> 16 KiB) still executes cleanly.
  const bigTs = "const x: number = 1;\n" + "// a\n".repeat(4000);
  assert.ok(bigTs.length > 16384);
  for (const name of ["/big.ts", "/big.mts"]) {
    const res = run({ entry: name, files: { [name]: bigTs } });
    assert.equal(res.ok, false, name);
    assert.ok(res.error && res.error.includes("16384"), res.error);
  }
  const bigJs = "// comment\n".repeat(2000) + "console.log('js-32k-ok');";
  assert.ok(bigJs.length > 16384);
  const bigJsRes = run({ entry: "/big.js", files: { "/big.js": bigJs } });
  assert.equal(bigJsRes.ok, true, bigJsRes.error);
  assert.equal(bigJsRes.stdout, "js-32k-ok\n");

  const dynTsRes = run({
    entry: "/dyn.js",
    files: {
      "/dyn.js": `
import { writeTextFile } from "vael:fs";
writeTextFile("/gen.ts", "(".repeat(20000));
await import("/gen.ts");
`,
    },
  });
  assert.equal(dynTsRes.ok, false);
  assert.ok(dynTsRes.error && dynTsRes.error.includes("16384"), dynTsRes.error);

  // All 12 worst-case max-size (<= 16 KiB) adversarial TS payloads must execute
  // cleanly with ZERO Wasm traps (no stack overflow in SWC parser/stripper/Drop).
  const worstCasePayloads = [
    ["parens-open", "(".repeat(16384)],
    ["parens-balanced", "(".repeat(8000) + "1" + ")".repeat(8000) + ";"],
    ["bang", "const x = " + "!".repeat(16000) + "1;"],
    ["member-dot", "a.".repeat(8000) + "b;"],
    ["labels", "L:".repeat(8000) + "1;"],
    ["unary-plus", "+1".repeat(8000) + ";"],
    ["as-any", "1" + " as any".repeat(2200) + ";"],
    ["non-null", "a.b!".repeat(4000) + ";"],
    ["angle-open", "type T = " + "A<".repeat(8000)],
    ["angle-balanced", "type T = " + "A<".repeat(5400) + "number" + ">".repeat(5400) + ";"],
    ["arrow-id", "const f = " + "a=>".repeat(5000) + "1;"],
    ["arrow-tuple", "const f = " + "(a,b)=>".repeat(2200) + "1;"],
    ["if-chain", "if(1)".repeat(3200) + "1;"],
    ["obj-arrow-open", "({k:a=>".repeat(2000)],
    ["obj-arrow-balanced", "const x = " + "({k:a=>".repeat(1800) + "1" + "})".repeat(1800) + ";"],
  ];
  const utf8Encoder = new TextEncoder();
  for (const [label, code] of worstCasePayloads) {
    assert.ok(utf8Encoder.encode(code).byteLength <= 16384, `${label} exceeded 16 KiB`);
    const res = run({ entry: `/${label}.ts`, files: { [`/${label}.ts`]: code } });
    assert.equal(typeof res.ok, "boolean", `${label} must return valid JSON response`);
  }

  // Zero false positives on previously false-positived valid complex TypeScript.
  let iface = "interface Api {\n";
  for (let i = 1; i <= 150; i++) {
    iface += `  m${String(i).padStart(3, "0")}: () => Promise<void>;\n`;
  }
  iface += "}\nconst k: keyof Api = 'm001';\nconsole.log(k);\n";
  const ifaceRes = run({ entry: "/iface.ts", files: { "/iface.ts": iface } });
  assert.equal(ifaceRes.ok, true, ifaceRes.error);
  assert.equal(ifaceRes.stdout, "m001\n");

  let cmpCode = "const a = 0, b = 3; const flags: boolean[] = [";
  for (let i = 0; i < 80; i++) {
    cmpCode += i % 2 === 0 ? `a < ${i}, ` : `b < ${i}, `;
  }
  cmpCode += "];\nconsole.log(flags.length);\n";
  const cmpRes = run({ entry: "/cmp.ts", files: { "/cmp.ts": cmpCode } });
  assert.equal(cmpRes.ok, true, cmpRes.error);
  assert.equal(cmpRes.stdout, "80\n");

  const reTplRes = run({
    entry: "/re-tpl.ts",
    files: {
      "/re-tpl.ts": "const re: RegExp = /`/;\nconst s: string = `${1 + 2}`;\nconsole.log(re.test('`'), s);",
    },
  });
  assert.equal(reTplRes.ok, true, reTplRes.error);
  assert.equal(reTplRes.stdout, "true 3\n");

  const tplDosRes = run({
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
  '{{ nindent 10000 (repeat 10000 "\\n") }}',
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
try { render("{{ len .items }}", { items: new Array(2000).fill("a".repeat(1024)) }); } catch (e) {
  dataThrew = e.code === "INVALID_DATA";
}
assert(dataThrew, "template data amplification must throw INVALID_DATA");
console.log("tpl-dos-blocked");
`,
    },
  });
  assert.equal(tplDosRes.ok, true, tplDosRes.error);
  assert.equal(tplDosRes.stdout, "tpl-dos-blocked\n");

  const recovery = run({
    entry: "/ok.ts",
    files: { "/ok.ts": `const msg: string = "wasm-recovered"; console.log(msg);` },
  });
  assert.equal(recovery.ok, true, recovery.error);
  assert.equal(recovery.stdout, "wasm-recovered\n");
  console.log("8. adversarial DoS + structural Wasm TS safety + template DoS + Wasm recovery ok");
}

console.log("ALL 8 REAL WASM SMOKE CHECKS PASSED");
