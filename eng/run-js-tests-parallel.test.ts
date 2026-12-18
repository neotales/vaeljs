// Unit tests for eng/run-js-tests-parallel-lib.ts (imported here) and the
// thin CLI entrypoint eng/run-js-tests-parallel.ts (executed as a
// subprocess in the CLI tests at the bottom).
//
// Run on either engine (the runner and these tests use only APIs available
// identically in `vjs` and `vjs-lite`):
//   vjs test eng/run-js-tests-parallel.test.ts
//   vjs-lite test eng/run-js-tests-parallel.test.ts
//
// Integration tests invoke the runner in-process with the runner binary set
// to the current engine (`process.execPath`, verified on both engines),
// against generated test files whose behaviour (pass / fail / sleep /
// spawn-a-sleeping-descendant) is baked into their contents. Every child
// script spawned here is plain JS run by the engine itself — no Unix-only
// `sleep`, `/bin/sh`, or similar — so this file is Windows-portable.

import process from "node:process";
import { join } from "vael:path";
import assert from "vael:assert";
import test from "vael:test";
import {
  mkdtempSync,
  readTextFileSync,
  rmSync,
  statSync,
  writeTextFileSync,
} from "vael:fs";
import { exec } from "vael:exec";
import {
  DEFAULT_TIMEOUT_MS,
  discover,
  emitWorkerOutput,
  isFile,
  loadWeights,
  main,
  partition,
  resolveBinary,
  weightFor,
} from "./run-js-tests-parallel-lib.ts";
import type { RunnerIo } from "./run-js-tests-parallel-lib.ts";

// Current engine binary, portably: `process.execPath` is the engine
// executable on both `vjs` and `vjs-lite` (verified), on Unix and Windows.
const ENGINE: string = process.execPath ?? process.argv[0];

function capturingIo(): { io: RunnerIo; out: string[]; err: string[]; written: string[] } {
  const out: string[] = [];
  const err: string[] = [];
  const written: string[] = [];
  return {
    out,
    err,
    written,
    io: {
      log: (message) => out.push(message),
      error: (message) => err.push(message),
      // Raw-write capture: `written.join("")` must reconstruct emitted
      // worker output exactly (no spurious newlines from `log`).
      write: (text) => written.push(text),
    },
  };
}

/** True if `text` contains a lone (unpaired) UTF-16 surrogate. */
function hasLoneSurrogate(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = i + 1 < text.length ? text.charCodeAt(i + 1) : -1;
      if (next < 0xdc00 || next > 0xdfff) return true;
      i += 1;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function writeFile(path: string, text = ""): string {
  writeTextFileSync(path, text);
  return path;
}

function errorOf(fn: () => unknown): Error {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof Error, `expected Error, got ${String(err)}`);
    return err;
  }
  throw new Error("expected function to throw");
}

async function withTempRoot<T>(fn: (root: string) => Promise<T> | T): Promise<T> {
  const root = mkdtempSync({ prefix: "run-js-tests-parallel-test-" });
  try {
    return await fn(root);
  } finally {
    rmSync(root, { recursive: true });
  }
}

// --- Generated fake test files (run via `<engine> test <file>` workers) ---

const OK_FILE = `
import process from "node:process";
import test from "vael:test";
import assert from "vael:assert";
import { writeTextFileSync } from "vael:fs";
test("fake ok", () => {
  const proof = process.env.FAKE_PROOF;
  if (proof) {
    writeTextFileSync(proof, process.env.TEMP + "\\t" + Date.now() + "\\n", { append: true });
  }
  console.log("FAKE done temp=" + process.env.TEMP);
  assert.ok(true);
});
`;

const FAIL_FILE = `
import test from "vael:test";
import assert from "vael:assert";
test("fake intentional failure", () => {
  console.log("FAKE intentional failure");
  assert.ok(false, "FAKE intentional failure");
});
`;

// Portable keep-alive child: plain JS run by the engine itself
// (`process.execPath` + this script), with no Unix-only `sleep`/`/bin/sh`.
const SLEEPER_FILE = `
console.log("SLEEPER STARTED");
setInterval(() => {}, 1000);
`;

const SPAWNER_FILE = `
import process from "node:process";
import { spawn } from "node:child_process";
import test from "vael:test";
test("spawn sleeping descendant holding stdout open", async () => {
  const sleeper = process.env.SPAWNER_SLEEPER;
  const child = spawn(process.execPath, [sleeper], { stdio: "inherit" });
  console.log("SPAWNED pid=" + child.pid);
  await new Promise((resolveSleep) => setTimeout(resolveSleep, 30000));
});
`;

// --- Partition ---

test("partition: LPT exact bins", () => {
  const files = ["a.js", "b.js", "c.js", "d.js", "e.js", "f.js"];
  const weights = { "a.js": 10, "b.js": 9, "c.js": 8, "d.js": 7, "e.js": 6, "f.js": 5 };
  const [bins, binWeights] = partition(files, 2, weights);
  // LPT: a->0(10), b->1(9), c->1(17), d->0(17), e->0(23 tie->idx0), f->1(22)
  assert.strictEquals(JSON.stringify(bins), JSON.stringify([["a.js", "d.js", "e.js"], ["b.js", "c.js", "f.js"]]));
  assert.strictEquals(JSON.stringify(binWeights), JSON.stringify([23, 22]));
});

test("partition: disjoint union invariant over 37 files / 3 workers", () => {
  const files = Array.from({ length: 37 }, (_, i) => `f${String(i).padStart(2, "0")}.test.js`);
  const [bins] = partition(files, 3, { "f00.test.js": 100 });
  const flat = bins.flat();
  assert.strictEquals(flat.length, files.length);
  assert.strictEquals(new Set(flat).size, flat.length);
  assert.strictEquals(JSON.stringify([...flat].sort()), JSON.stringify([...files].sort()));
});

test("partition: unknown files default to weight 1, built-ins are descending", () => {
  assert.strictEquals(weightFor("never_seen_xyz.test.js", {}), 1.0);
  assert.strictEquals(DEFAULT_TIMEOUT_MS, 720000);
  assert.strictEquals(weightFor("audit_batch_4a1_buffer_sd_punycode.test.js", {}), 180);
  assert.strictEquals(weightFor("node_http2_transport.test.js", {}), 110);
  assert.strictEquals(weightFor("node_quic_parity.test.js", {}), 94);
  assert.strictEquals(weightFor("audit_batch_4a2_node_qs_url_path.test.js", {}), 90);
  assert.strictEquals(weightFor("audit_batch_4b_node_streams_events.test.js", {}), 75);
  assert.strictEquals(weightFor("node_http2_parity.test.js", {}), 75);
});

test("partition: deterministic tie-breaking regardless of input order", () => {
  const files = ["z.js", "m.js", "a.js"];
  const [bins1] = partition(files, 2, {});
  const [bins2] = partition([...files].reverse(), 2, {});
  assert.strictEquals(JSON.stringify(bins1), JSON.stringify(bins2));
});

test("partition: rejects empty file list and bad worker counts", () => {
  assert.ok(errorOf(() => partition([], 2, {})).message.includes("empty"));
  assert.ok(errorOf(() => partition(["a.js"], 0, {})).message.includes("--workers"));
  assert.ok(errorOf(() => partition(["a.js"], 1.5, {})).message.includes("--workers"));
});

test("partition: more workers than files still covers every file once", () => {
  const [bins, binWeights] = partition(["a.js", "b.js"], 4, {});
  assert.strictEquals(JSON.stringify([...bins.flat()].sort()), JSON.stringify(["a.js", "b.js"]));
  assert.strictEquals(binWeights.length, 4);
});

// --- Discovery ---

test("discover: requires at least one positional pattern", async () => {
  await withTempRoot((root) => {
    const extra = writeFile(join(root, "extra.test.js"));
    const err = errorOf(() => discover([], [extra]));
    assert.ok(err.message.includes("at least one positional"), err.message);
  });
});

test("discover: EVERY pattern must match >= 1 file, independently of --extra", async () => {
  await withTempRoot((root) => {
    writeFile(join(root, "a.test.js"));
    const extra = writeFile(join(root, "extra.test.js"));
    // Positive control: single good pattern + extra works.
    assert.strictEquals(discover([join(root, "*.test.js")], [extra]).length, 2);
    // A second, empty pattern fails even with matches elsewhere and --extra.
    const err = errorOf(() =>
      discover([join(root, "*.test.js"), join(root, "*.nope.js")], [extra]),
    );
    assert.ok(err.message.includes("*.nope.js"), err.message);
    // And the empty pattern fails on its own too.
    assert.ok(errorOf(() => discover([join(root, "*.zzz.js")], [])).message.includes("*.zzz.js"));
  });
});

test("discover: missing --extra file throws", async () => {
  await withTempRoot((root) => {
    writeFile(join(root, "a.test.js"));
    const err = errorOf(() =>
      discover([join(root, "*.test.js")], [join(root, "definitely_missing_xyz.test.js")]),
    );
    assert.ok(err.message.includes("does not exist"), err.message);
  });
});

test("discover: glob + extra are sorted and de-duplicated", async () => {
  await withTempRoot((root) => {
    writeFile(join(root, "b.test.js"));
    writeFile(join(root, "a.test.js"));
    const extra = writeFile(join(root, "extra.test.js"));
    const files = discover(
      [join(root, "*.test.js")],
      [extra], // duplicate of a globbed file: must collapse
    );
    assert.strictEquals(files.length, 3);
    const names = files.map((f) => f.replaceAll("\\", "/").split("/").pop());
    assert.strictEquals(JSON.stringify(names), JSON.stringify(["a.test.js", "b.test.js", "extra.test.js"]));
  });
});

test("discover: relative pattern resolves against cwd and returns absolute paths", async () => {
  // The repo-root relative glob used by CI must match the win32 TS files.
  const files = discover(["tests/js/shared/win32*.test.ts"], []);
  assert.strictEquals(files.length, 2);
  assert.ok(
    files.every((f) => f.startsWith("/") || f.startsWith("\\") || /^[A-Za-z]:/.test(f)),
    files.join(","),
  );
});

test("loadWeights: JSON object merges, missing path yields {}", async () => {
  await withTempRoot((root) => {
    const path = writeFile(join(root, "w.json"), JSON.stringify({ "a.js": 3 }));
    assert.strictEquals(JSON.stringify(loadWeights(path)), JSON.stringify({ "a.js": 3 }));
    assert.strictEquals(JSON.stringify(loadWeights(undefined)), "{}");
    const bad = writeFile(join(root, "bad.json"), JSON.stringify([1, 2]));
    assert.ok(errorOf(() => loadWeights(bad)).message.includes("JSON object"));
  });
});

test("resolveBinary: appends .exe only when the bare path is not a file", async () => {
  await withTempRoot((root) => {
    const bare = join(root, "fakebin");
    const exe = join(root, "fakebin2");
    assert.ok(!isFile(join(root, "nope_xyz")), `isFile(nope)=true root=${root}`);
    writeFile(bare);
    writeFile(exe + ".exe");
    assert.strictEquals(resolveBinary(bare), bare);
    assert.strictEquals(resolveBinary(exe), exe + ".exe");
    assert.strictEquals(resolveBinary(exe + ".exe"), exe + ".exe");
    assert.ok(isFile(bare), `isFile(bare)=false bare=${bare} root=${root} resolveBare=${resolveBinary(bare)}`);
  });
});

// --- Worker output emission (no vael:console truncation) ---

test("emitWorkerOutput: >20 KiB multi-line output is emitted completely in small chunks", () => {
  const lines = Array.from({ length: 600 }, (_, i) => `line ${i} ${"x".repeat(40)}`);
  // One very long single line too: even that must be chunked, not truncated.
  lines.push("tail-" + "y".repeat(9000));
  lines.push("final failure marker");
  const output = lines.join("\n") + "\n";
  assert.ok(output.length > 20 * 1024, `fixture too small: ${output.length}`);
  const { io, out, written } = capturingIo();
  emitWorkerOutput(output, io);
  assert.strictEquals(out.length, 0, "write path must not go through log (no spurious newlines)");
  assert.ok(written.every((chunk) => chunk.length <= 4096), "a chunk exceeded 4 KiB and could be truncated by vael:console");
  assert.ok(written.every((chunk) => !hasLoneSurrogate(chunk)), "a chunk split a surrogate pair");
  // Exact reconstruction: lines + final newline, nothing dropped,
  // nothing inserted (the >9,000-char line gains zero newlines).
  const joined = written.join("");
  assert.strictEquals(joined, output);
  assert.strictEquals(joined.split("\n").length, output.split("\n").length);
  assert.ok(joined.includes("line 0"), joined.slice(0, 80));
  assert.ok(joined.includes("final failure marker"), joined.slice(-80));
  assert.ok(!joined.includes("more characters"), "output was truncated");
});

test("emitWorkerOutput: exact reconstruction and no split surrogate pair at the 4096 boundary", () => {
  // (a) >20 KiB output with a >9,000-char single line reconstructs
  // identically, including the final newline.
  const longLine = "z".repeat(9005);
  const outputA = `${longLine}\n${"q".repeat(20000)}\nend\n`;
  assert.ok(outputA.length > 20 * 1024, `fixture too small: ${outputA.length}`);
  const capA = capturingIo();
  emitWorkerOutput(outputA, capA.io);
  assert.strictEquals(capA.written.join(""), outputA);
  assert.ok(capA.written.every((chunk) => chunk.length <= 4096 && !hasLoneSurrogate(chunk)));

  // (b) Emoji straddling the 4096 code-unit boundary: 4095 x "a", then
  // U+1F600 (high surrogate at index 4095, low at 4096). The first chunk
  // must step back to 4095 so the pair is never split across chunks.
  const line = "a".repeat(4095) + "😀" + "b".repeat(100);
  const outputB = line + "\n";
  const capB = capturingIo();
  emitWorkerOutput(outputB, capB.io);
  assert.strictEquals(capB.written.join(""), outputB);
  assert.ok(capB.written.every((chunk) => !hasLoneSurrogate(chunk)), "a chunk contains a lone surrogate");
  assert.strictEquals(capB.written[0].length, 4095);
  assert.ok(capB.written[0].endsWith("a"), "first chunk must end before the emoji");
  assert.ok(capB.written[1].startsWith("😀"), `second chunk must start with the intact emoji, got ${JSON.stringify(capB.written[1].slice(0, 4))}`);
});

test("emitWorkerOutput: empty lines survive and a trailing newline adds none", () => {
  const { io, written } = capturingIo();
  emitWorkerOutput("a\n\nb\n", io);
  assert.strictEquals(written.join(""), "a\n\nb\n");
});

test("emitWorkerOutput: log-only io falls back to newline boundaries, surrogate-safe chunks", () => {
  const logged: string[] = [];
  const io: RunnerIo = {
    log: (message) => logged.push(message),
    error: () => {},
  };
  emitWorkerOutput("a\n\nb\n", io);
  assert.strictEquals(JSON.stringify(logged), JSON.stringify(["a", "", "b"]));
  // Forced chunking of a long line still never splits a surrogate pair.
  logged.length = 0;
  const line = "a".repeat(4095) + "😀" + "b".repeat(100);
  emitWorkerOutput(line + "\n", io);
  assert.ok(logged.every((chunk) => chunk.length <= 4096 && !hasLoneSurrogate(chunk)));
  assert.strictEquals(logged[0].length, 4095);
  assert.ok(logged[1].startsWith("😀"));
});

// --- Integration through main() with the current engine as --binary ---

test("main: success across 2 workers with isolated, cleaned temp dirs", async () => {
  await withTempRoot(async (root) => {
    for (const name of ["one.test.js", "two.test.js", "three.test.js", "four.test.js"]) {
      writeFile(join(root, name), OK_FILE);
    }
    const extra = writeFile(join(root, "wpt_url.test.js"), OK_FILE);
    const proof = join(root, "proof.txt");
    process.env.FAKE_PROOF = proof;
    try {
      const { io, out, err, written } = capturingIo();
      const rc = await main(
        [
          "--binary", ENGINE,
          "--workers", "2",
          "--extra", extra,
          join(root, "*.test.js"),
        ],
        io,
      );
      assert.strictEquals(rc, 0, out.join("\n") + written.join("") + err.join("\n"));
      // Worker output now arrives via raw `write` (exact text, no added
      // newlines); headers/summary still arrive via `log`.
      const text = out.join("\n") + written.join("");
      // One "FAKE done" line per file (5 files), buffered across 2 workers.
      assert.strictEquals(text.split("FAKE done").length - 1, 5);
      assert.ok(text.includes("worker 1:"));
      assert.ok(text.includes("worker 2:"));
      assert.ok(text.includes("all 2 worker(s) passed (5 files total)"), text);
      const proofText = readTextFileSync(proof);
      const temps = new Set(
        proofText.trim().split("\n").map((line) => line.split("\t")[0]),
      );
      assert.ok(
        temps.size === 2,
        `expected 2 worker temps, got ${temps.size}: ${[...temps].join(",")} proof=${JSON.stringify(proofText)}`,
      );
      for (const temp of temps) {
        assert.ok(temp.length > 0);
        assert.ok(!isFile(temp), `temp dir must be cleaned up: ${temp}`);
        assert.ok(errorOf(() => statSync(temp)).message.length >= 0);
      }
    } finally {
      delete process.env.FAKE_PROOF;
    }
  });
}, { timeout: 60000 });

test("main: a failing worker makes the runner exit 1 with FAILED", async () => {
  await withTempRoot(async (root) => {
    writeFile(join(root, "ok.test.js"), OK_FILE);
    writeFile(join(root, "FAILME_bad.test.js"), FAIL_FILE);
    const { io, out } = capturingIo();
    const rc = await main(
      ["--binary", ENGINE, "--workers", "2", join(root, "*.test.js")],
      io,
    );
    assert.strictEquals(rc, 1);
    assert.ok(out.join("\n").includes("FAILED"), out.join("\n"));
  });
}, { timeout: 60000 });

test("main: timeout kills the whole worker tree (sleeping descendant holding stdout)", async () => {
  await withTempRoot(async (root) => {
    const sleeper = writeFile(join(root, "sleeper.ts"), SLEEPER_FILE);
    writeFile(join(root, "SPAWNME_spawner.test.ts"), SPAWNER_FILE);
    process.env.SPAWNER_SLEEPER = sleeper;
    try {
      const { io, out } = capturingIo();
      const start = Date.now();
      const rc = await main(
        [
          "--binary", ENGINE,
          "--workers", "1",
          "--timeout-ms", "400",
          join(root, "*.test.ts"),
        ],
        io,
      );
      const elapsed = Date.now() - start;
      assert.strictEquals(rc, 1, out.join("\n"));
      assert.ok(out.join("\n").includes("TIMEOUT"), out.join("\n"));
      assert.ok(
        elapsed < 5000,
        `runner must return promptly after the tree kill, took ${elapsed}ms`,
      );
    } finally {
      delete process.env.SPAWNER_SLEEPER;
    }
  });
}, { timeout: 60000 });

test("main: --list-plan needs no binary and exits 0", async () => {
  await withTempRoot(async (root) => {
    writeFile(join(root, "a.test.js"), OK_FILE);
    writeFile(join(root, "b.test.js"), OK_FILE);
    const { io, out } = capturingIo();
    const rc = await main(["--list-plan", "--workers", "2", join(root, "*.test.js")], io);
    assert.strictEquals(rc, 0);
    assert.ok(out.join("\n").includes("plan: 2 files in 2 worker"), out.join("\n"));
  });
});

test("main: missing binary is exit 2", async () => {
  await withTempRoot(async (root) => {
    writeFile(join(root, "a.test.js"), OK_FILE);
    const { io, err } = capturingIo();
    const rc = await main(
      ["--binary", join(root, "nope_bin_xyz"), join(root, "*.test.js")],
      io,
    );
    assert.strictEquals(rc, 2);
    assert.ok(err.join("\n").includes("binary not found"), err.join("\n"));
  });
});

test("main: no positional pattern is exit 2 even with --extra (senior-devops #1)", async () => {
  await withTempRoot(async (root) => {
    const extra = writeFile(join(root, "wpt_url.test.js"), OK_FILE);
    const { io, err } = capturingIo();
    const rc = await main(
      ["--binary", ENGINE, "--extra", extra],
      io,
    );
    assert.strictEquals(rc, 2);
    assert.ok(err.join("\n").includes("at least one positional"), err.join("\n"));
  });
});

test("main: one empty glob among several is exit 2 even with --extra present", async () => {
  await withTempRoot(async (root) => {
    writeFile(join(root, "a.test.js"), OK_FILE);
    const extra = writeFile(join(root, "wpt_url.test.js"), OK_FILE);
    const { io, err } = capturingIo();
    const rc = await main(
      [
        "--binary", ENGINE,
        "--workers", "2",
        "--extra", extra,
        join(root, "*.test.js"),
        join(root, "*.test.ts"),
      ],
      io,
    );
    assert.strictEquals(rc, 2);
    assert.ok(err.join("\n").includes("*.test.ts"), err.join("\n"));
  });
});

// --- CLI execution of the thin entrypoint (eng/run-js-tests-parallel.ts) ---
//
// Regression coverage for senior-devops #1: the entrypoint must run
// `main()` unconditionally. If a path/URL guard ever silently skipped the
// run again, the no-args invocation below would exit 0 with no output
// instead of exit 2 with the positional-pattern error.

async function runEntrypoint(args: string[]): Promise<{ code: number | null; output: string }> {
  const entrypoint = join(process.cwd(), "eng", "run-js-tests-parallel.ts");
  try {
    const out = await exec(ENGINE, [entrypoint, ...args], { timeoutMs: 60000 });
    return { code: out.code, output: out.text() + out.errorText() };
  } catch (err) {
    const rec = err as {
      exitCode?: unknown;
      output?: { text?: () => string; errorText?: () => string };
    };
    let output = "";
    try {
      output = (rec.output?.text?.() ?? "") + (rec.output?.errorText?.() ?? "");
    } catch {
      output = "";
    }
    if (output.length === 0) output = err instanceof Error ? err.message : String(err);
    return {
      code: typeof rec.exitCode === "number" ? rec.exitCode : null,
      output,
    };
  }
}

test("cli: entrypoint --list-plan runs and exits 0", async () => {
  await withTempRoot(async (root) => {
    writeFile(join(root, "a.test.js"), OK_FILE);
    writeFile(join(root, "b.test.js"), OK_FILE);
    const { code, output } = await runEntrypoint([
      "--list-plan",
      "--workers", "2",
      join(root, "*.test.js"),
    ]);
    assert.strictEquals(code, 0, output);
    assert.ok(output.includes("plan: 2 files in 2 worker"), output);
  });
}, { timeout: 60000 });

test("cli: entrypoint with no positional pattern exits 2 (never a silent no-op)", async () => {
  const { code, output } = await runEntrypoint([]);
  assert.strictEquals(code, 2, output);
  assert.ok(output.includes("at least one positional"), output);
}, { timeout: 60000 });
