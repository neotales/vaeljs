#!/usr/bin/env node
// npm-compat runner: exercises a curated manifest of real npm packages through
// the vaeljs (`vjs`, V8) and vaeljs-lite (`vjs-lite`, QuickJS) CLIs.
//
// Zero dependencies. Runs under Node.js (>= 20) and Bun. Node built-ins only.
//
// The manifest stores readable bare imports. At execution time the runner
// rewrites the package specifier to explicit `npm:<pkg>[/<subpath>]` so the
// npm resolver is exercised directly. The real vaeljs command is `vjs <file>`
// (there is no `run` subcommand); `--allow-remote` enables network fetches and
// `--no-config` disables vael.jsonc / project .npmrc discovery without disabling
// package.json resolution.
//
// The environment is scrubbed for the child process (no host tokens or registry
// credentials, `HOME`/`USERPROFILE` redirected to the throwaway per-package
// workspace so no `~/.npmrc` is read). This is NOT an OS/kernel sandbox: the
// tested package can still see the host `PATH` and absolute filesystem paths.

import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..", "..");
const DEFAULT_MANIFEST = join(SCRIPT_DIR, "packages.json");
const DEFAULT_VJS = join(REPO_ROOT, "target", "debug", "vjs");
const DEFAULT_LITE = join(REPO_ROOT, "target", "debug", "vjs-lite");

const ALLOWED_FORMATS = new Set(["esm", "dual", "cjs"]);
const ALLOWED_RUNTIMES = new Set(["both", "vjs", "vjs-lite"]);
const OUTPUT_CAP_BYTES = 256 * 1024;
// The curated manifest is a fixed 100-package scorecard. Dry-run and normal
// manifest validation fail closed when it drifts, so a shrinking list cannot
// silently inflate the pass rate.
const EXPECTED_PACKAGE_COUNT = 100;
// setTimeout stores its delay in a signed 32-bit integer.
const MAX_TIMER_MS = 2_147_483_647;
const MAX_TIMEOUT_SECONDS = 3600;
const DEFAULT_TIMEOUT_SECONDS = 60;

// The tested package executes arbitrary code. Give it only the environment a
// runtime needs: never inherit host tokens, registry credentials, or CI secrets.
// `HOME`/`USERPROFILE` are deliberately absent; they are replaced per run.
const ENV_ALLOWLIST = [
  "PATH",
  "SYSTEMROOT",
  "WINDIR",
  "TMPDIR",
  "TEMP",
  "TMP",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "SHELL",
];

// `npm` and friends read these; vaeljs resolves `~/.npmrc` from HOME/USERPROFILE.
// Point them at nothing so no host user config can be picked up.
const SCRUBBED_USERCONFIG_VARS = ["NPM_CONFIG_USERCONFIG", "npm_config_userconfig"];

const USAGE = `Usage: node eng/npm-compat/run.mjs [options]

Options:
  --vjs <path>              Path to the vjs binary (default: target/debug/vjs)
  --lite <path>             Path to the vjs-lite binary (default: target/debug/vjs-lite)
  --runtime <mode>          both | vjs | vjs-lite (default: both)
  --filter <csv>            Comma-separated package names or categories (default: all)
  --limit <n>               Maximum number of packages to run (default: 100)
  --timeout <sec>           Per-package timeout in seconds (default: ${DEFAULT_TIMEOUT_SECONDS}, maximum: ${MAX_TIMEOUT_SECONDS})
  --node-globals            Forward --node-globals to vjs / vjs-lite (default: off)
  --packages <path>         Manifest path (default: eng/npm-compat/packages.json)
  --out-json <path>         Write the JSON report to this path
  --out-md <path>           Write the Markdown scorecard to this path (else stdout)
  --dry-run                 Validate the manifest, npm rewrites, and snippet syntax only
  --fail-on-failures        Exit non-zero when any package fails (default: exit 0)
  --keep-temp               Keep the temporary workspace directory
  -h, --help                Show this help
`;

function fail(message, code = 2) {
  console.error(`npm-compat: ${message}`);
  process.exit(code);
}

function parseTimeout(value) {
  const parsed = Number.parseFloat(value);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    throw new Error(`--timeout must be a positive number of seconds, got ${JSON.stringify(value)}`);
  }
  if (parsed > MAX_TIMEOUT_SECONDS || parsed * 1000 > MAX_TIMER_MS) {
    throw new Error(
      `--timeout must be at most ${MAX_TIMEOUT_SECONDS} seconds (${MAX_TIMER_MS} ms timer limit), got ${JSON.stringify(value)}`,
    );
  }
  return parsed;
}

export function cliArgs(entryFile, nodeGlobals) {
  const args = ["--allow-remote", "--no-config"];
  if (nodeGlobals) args.push("--node-globals");
  args.push(entryFile);
  return args;
}

export function parseArgs(argv) {
  const options = {
    runtime: "both",
    filter: "",
    limit: "100",
    timeout: DEFAULT_TIMEOUT_SECONDS,
    nodeGlobals: false,
    manifest: DEFAULT_MANIFEST,
    outJson: null,
    outMd: null,
    dryRun: false,
    failOnFailures: false,
    keepTemp: false,
    help: false,
    vjs: DEFAULT_VJS,
    lite: DEFAULT_LITE,
  };
  const takesValue = new Set([
    "--vjs",
    "--lite",
    "--runtime",
    "--filter",
    "--limit",
    "--timeout",
    "--packages",
    "--out-json",
    "--out-md",
  ]);
  const flags = new Set([
    "--dry-run",
    "--fail-on-failures",
    "--keep-temp",
    "--node-globals",
    "-h",
    "--help",
  ]);

  for (let i = 0; i < argv.length; i += 1) {
    let token = argv[i];
    let inline = null;
    if (token.includes("=")) {
      const at = token.indexOf("=");
      inline = token.slice(at + 1);
      token = token.slice(0, at);
    }
    if (flags.has(token)) {
      if (token === "-h" || token === "--help") options.help = true;
      if (token === "--dry-run") options.dryRun = true;
      if (token === "--fail-on-failures") options.failOnFailures = true;
      if (token === "--keep-temp") options.keepTemp = true;
      if (token === "--node-globals") options.nodeGlobals = true;
      continue;
    }
    if (!takesValue.has(token)) {
      throw new Error(`unknown argument: ${token}`);
    }
    const value = inline ?? argv[(i += 1)];
    if (value === undefined) {
      throw new Error(`missing value for ${token}`);
    }
    switch (token) {
      case "--vjs":
        options.vjs = resolve(value);
        break;
      case "--lite":
        options.lite = resolve(value);
        break;
      case "--runtime":
        options.runtime = value;
        break;
      case "--filter":
        options.filter = value;
        break;
      case "--limit":
        options.limit = value;
        break;
      case "--timeout":
        options.timeout = parseTimeout(value);
        break;
      case "--packages":
        options.manifest = resolve(value);
        break;
      case "--out-json":
        options.outJson = resolve(value);
        break;
      case "--out-md":
        options.outMd = resolve(value);
        break;
      default:
        break;
    }
  }
  return options;
}

function loadManifest(path) {
  let raw;
  try {
    raw = readFileSync(path, "utf8");
  } catch (err) {
    fail(`cannot read manifest ${path}: ${err.message}`);
  }
  try {
    return JSON.parse(raw);
  } catch (err) {
    fail(`manifest ${path} is not valid JSON: ${err.message}`);
  }
}

export function validateManifest(document) {
  const errors = [];
  const packages = Array.isArray(document)
    ? document
    : Array.isArray(document?.packages)
      ? document.packages
      : null;
  if (!packages) {
    return { packages: null, errors: ["manifest must be a JSON array or { packages: [] }"] };
  }
  if (packages.length !== EXPECTED_PACKAGE_COUNT) {
    errors.push(
      `manifest must contain exactly ${EXPECTED_PACKAGE_COUNT} packages, found ${packages.length}`,
    );
  }
  const seen = new Set();
  packages.forEach((entry, index) => {
    const at = `entry[${index}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      errors.push(`${at} must be an object`);
      return;
    }
    const name = entry.name;
    if (typeof name !== "string" || name.trim() === "") {
      errors.push(`${at}.name must be a non-empty string`);
    } else {
      if (seen.has(name)) errors.push(`${at}.name duplicate: ${name}`);
      seen.add(name);
      if (/\s/.test(name)) errors.push(`${at}.name must not contain whitespace: ${name}`);
    }
    if (typeof entry.category !== "string" || entry.category.trim() === "") {
      errors.push(`${at}.category must be a non-empty string`);
    }
    if (!ALLOWED_FORMATS.has(entry.format)) {
      errors.push(`${at}.format must be one of ${[...ALLOWED_FORMATS].join(", ")}`);
    }
    if (typeof entry.smoke !== "string" || entry.smoke.trim() === "") {
      errors.push(`${at}.smoke must be a non-empty string`);
    } else if (typeof name === "string" && name !== "") {
      if (!entry.smoke.includes(name)) {
        errors.push(`${at}.smoke does not reference the package name ${JSON.stringify(name)}`);
      } else {
        const rewritten = toNpmSpecifierSource(entry.smoke, entry);
        if (!rewritten.includes(`npm:${name}`)) {
          errors.push(
            `${at}.smoke does not rewrite to an \`npm:${name}\` specifier; the harness needs a bare import of the package`,
          );
        }
      }
    }
    if (entry.expect_node_builtins !== undefined) {
      if (!Array.isArray(entry.expect_node_builtins)) {
        errors.push(`${at}.expect_node_builtins must be an array when present`);
      } else {
        for (const builtin of entry.expect_node_builtins) {
          if (typeof builtin !== "string" || !builtin.startsWith("node:")) {
            errors.push(`${at}.expect_node_builtins entries must be "node:*" strings`);
          }
        }
      }
    }
  });
  return { packages, errors };
}

function safeName(name) {
  return name.replace(/[^A-Za-z0-9._-]/g, "_");
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

// Rewrites `from "<name>[/sub]"` and `import("<name>[/sub]")` to explicit
// `npm:<name>[@version][/sub]` specifiers. Package names are matched as a
// prefix followed by a quote or slash so `ms` never matches `ms-foo`.
export function toNpmSpecifierSource(smoke, entry) {
  const base = entry.version ? `${entry.name}@${entry.version}` : entry.name;
  const escaped = escapeRegExp(entry.name);
  const from = new RegExp(`(\\bfrom\\s*["'])${escaped}(?=["'/])`, "g");
  const dynamic = new RegExp(`(\\bimport\\s*\\(\\s*["'])${escaped}(?=["'/])`, "g");
  return smoke.replace(from, `$1npm:${base}`).replace(dynamic, `$1npm:${base}`);
}

function isBunRuntime() {
  return typeof globalThis.Bun !== "undefined" && typeof globalThis.Bun.Transpiler === "function";
}

function checkSyntax(smoke, entry, tmpDir) {
  if (isBunRuntime()) {
    // Bun parses the snippet without resolving imports.
    new globalThis.Bun.Transpiler({ loader: "js" }).transformSync(smoke);
    return;
  }
  const file = join(tmpDir, `${safeName(entry.name)}.mjs`);
  writeFileSync(file, smoke, "utf8");
  const result = spawnSync(process.execPath, ["--check", file], { encoding: "utf8" });
  if (result.error) {
    throw new Error(result.error.message);
  }
  if (result.status !== 0) {
    throw new Error((result.stderr || "").trim() || `node --check exited ${result.status}`);
  }
}

function validateSyntax(packages) {
  const tmpDir = mkdtempSync(join(tmpdir(), "vaeljs-npm-compat-syntax-"));
  const errors = [];
  try {
    for (const entry of packages) {
      try {
        checkSyntax(toNpmSpecifierSource(entry.smoke, entry), entry, tmpDir);
      } catch (err) {
        errors.push(`${entry.name}: ${err.message.split("\n")[0]}`);
      }
    }
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
  return errors;
}

function parseInteger(value, label, min) {
  const parsed = Number.parseInt(value, 10);
  if (!Number.isFinite(parsed) || `${parsed}` !== `${value}`.trim() || parsed < min) {
    throw new Error(`${label} must be an integer >= ${min}, got ${JSON.stringify(value)}`);
  }
  return parsed;
}

// Builds the child environment for one package run.
//
// - Only allowlisted host variables survive; tokens, registry creds and CI
//   secrets are dropped.
// - `HOME` and `USERPROFILE` point at the per-package workspace, which has no
//   `.npmrc`, so `~/.npmrc` can never be read (vaeljs-core reads HOME first).
// - `NPM_CONFIG_USERCONFIG`/`npm_config_userconfig` are blanked for tools that
//   honor them.
//
// This is environment scrubbing, not a sandbox: the child still inherits the
// host `PATH` and can open absolute paths.
export function buildScrubbedEnv(hostEnv, { workspace, cacheDir }) {
  const env = {};
  for (const key of ENV_ALLOWLIST) {
    if (hostEnv?.[key] !== undefined) env[key] = hostEnv[key];
  }
  env.HOME = workspace;
  env.USERPROFILE = workspace;
  for (const key of SCRUBBED_USERCONFIG_VARS) env[key] = "";
  env.XDG_CACHE_HOME = cacheDir;
  env.NO_COLOR = "1";
  env.FORCE_COLOR = "0";
  return env;
}

function selectedPackages(packages, filter, limit) {
  const tokens = filter
    .split(",")
    .map((token) => token.trim().toLowerCase())
    .filter(Boolean);
  const matched = packages.filter((entry) => {
    if (tokens.length === 0) return true;
    const name = entry.name.toLowerCase();
    const category = entry.category.toLowerCase();
    return tokens.some(
      (token) => name === token || category === token || name.includes(token) || category.includes(token),
    );
  });
  return matched.slice(0, limit);
}

function runtimesFor(mode) {
  if (mode === "both") return ["vjs", "vjs-lite"];
  return [mode];
}

// On Windows the shipped binary carries `.exe`; accept the unsuffixed path and
// resolve the real executable when only the suffixed file exists.
function resolveBinaryPath(path) {
  if (process.platform === "win32" && !existsSync(path) && existsSync(`${path}.exe`)) {
    return `${path}.exe`;
  }
  return path;
}

function binaryFor(mode, options) {
  return resolveBinaryPath(mode === "vjs" ? options.vjs : options.lite);
}

const ACTIVE_CHILDREN = new Set();
let signalsInstalled = false;

function killProcessTree(pid) {
  if (pid === undefined) return;
  if (process.platform === "win32") {
    try {
      spawnSync("taskkill", ["/pid", String(pid), "/T", "/F"], {
        stdio: "ignore",
        windowsHide: true,
      });
    } catch {
      // Process already exited or taskkill unavailable.
    }
    return;
  }
  // `detached: true` made the child a process-group leader, so -pid targets it
  // and every descendant still in the group.
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Process already exited.
    }
  }
}

// Installs SIGINT/SIGTERM handlers that flush the partial report, kill every
// in-flight child process tree, and exit. Idempotent.
function installSignalHandlers(onSignal) {
  if (signalsInstalled) return;
  signalsInstalled = true;
  for (const [signal, code] of [
    ["SIGINT", 130],
    ["SIGTERM", 143],
  ]) {
    process.once(signal, () => {
      try {
        // The only caller passes a function, and it does not take the signal
        // name. The exit status below already records which signal fired.
        onSignal();
      } catch {
        // Reporting is best effort during shutdown.
      }
      for (const pid of ACTIVE_CHILDREN) killProcessTree(pid);
      ACTIVE_CHILDREN.clear();
      process.exit(code);
    });
  }
}

function runProcess(bin, args, { cwd, env, timeoutMs }) {
  return new Promise((resolvePromise) => {
    let stdout = "";
    let stderr = "";
    let timedOut = false;
    const append = (current, chunk) => {
      const next = current + chunk.toString("utf8");
      return next.length > OUTPUT_CAP_BYTES ? next.slice(next.length - OUTPUT_CAP_BYTES) : next;
    };
    let child;
    try {
      child = spawn(bin, args, {
        cwd,
        env,
        stdio: ["ignore", "pipe", "pipe"],
        detached: process.platform !== "win32",
      });
    } catch (err) {
      resolvePromise({ code: null, signal: null, timedOut: false, stdout, stderr: err.message });
      return;
    }
    const pid = child.pid;
    if (pid !== undefined) ACTIVE_CHILDREN.add(pid);
    const release = () => {
      if (pid !== undefined) ACTIVE_CHILDREN.delete(pid);
    };
    child.stdout.on("data", (chunk) => {
      stdout = append(stdout, chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr = append(stderr, chunk);
    });
    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(pid);
    }, timeoutMs);
    child.on("error", (err) => {
      clearTimeout(timer);
      release();
      resolvePromise({
        code: null,
        signal: null,
        timedOut,
        stdout,
        stderr: `${stderr}\nspawn error: ${err.message}`.trim(),
      });
    });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      release();
      resolvePromise({ code, signal, timedOut, stdout, stderr });
    });
  });
}

// Explicit `node:*` rejection messages emitted by vaeljs (V8) and vaeljs-lite
// (QuickJS), plus Node's own missing-builtin wording. A stack frame that merely
// mentions `node:fs` must never satisfy these.
const NODE_BUILTIN_REJECTIONS = [
  /node\.js built-in modules are not implemented/i,
  /node\.js built-in modules are disabled/i,
  /the requested `node:` module is not implemented in vaeljs-lite/i,
  /the `node:` scheme is not implemented in vaeljs-lite/i,
  /unknown built-?in module/i,
  /no such built-?in module/i,
  /ERR_UNKNOWN_BUILTIN_MODULE/i,
  /cannot find (?:module|package) ['"`]?node:/i,
  /unsupported\s+node:\s*specifier/i,
];

// Module-policy rejection phrasing from `vaeljs-module-policy` (surfaced via
// `unsupported module \`<path>\` in package \`<pkg>\`: <reason>`) and classic
// CommonJS-at-runtime ReferenceErrors. No bare `.cjs` / `require` matching.
const CJS_PATTERNS = [
  /\.cjs extension is not supported/i,
  /commonjs (?:modules|typescript|\.cts)[^\n]*not supported/i,
  /unsupported module `[^`]+` in package `[^`]+`: [^\n]*(?:commonjs|\.cjs|ecmascript modules)/i,
  /vaeljs runs ECMAScript modules/i,
  /\brequire is not defined\b/,
  /\bmodule is not defined\b/,
  /\bexports is not defined\b/,
  /\bERR_REQUIRE_ESM\b/,
];

// Registry/resolution phrasing from `vaeljs-npm` (`registry error for \`pkg\``,
// `no version of ... matches`, SRI/tarball/CAS failures) and peer/export errors.
// No bare `integrity`, `sha512`, `tarball`, `TLS`, or `certificate`.
const RESOLVE_PATTERNS = [
  /registry error for `[^`]+`/i,
  /no version of `[^`]+` matches `[^`]+`/i,
  /does not export subpath `/i,
  /does not define import `/i,
  /npm tarball missing required sha512 sri integrity digest/i,
  /tarball sri mismatch/i,
  /unsupported or weak tarball integrity/i,
  /malformed tarball sri integrity/i,
  /tarball compressed size|tarball uncompressed stream|tarball file .* size|tarball entry count/i,
  /malformed tar archive|unsafe tarball path|disallowed tar entry type|duplicate path .* in tarball|tarball top-level directory mismatch|tarball does not contain a root package\.json|invalid root package\.json in tarball/i,
  /cas sha-256 integrity mismatch/i,
  /cas size mismatch/i,
  /integrity mismatch for `/i,
  /invalid integrity digest for `/i,
  /disallowed import `/i,
  /requires peer `/i,
  /packument exceeds|invalid packument json|invalid npm specifier|invalid npm package name/i,
  /missing target file `/i,
  /native binary `/i,
];
const API_PATTERNS = [
  /([A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*)\s+is not a (?:function|constructor)/i,
  /([A-Za-z_$][\w$]*)\s+is not defined/i,
  /Cannot read properties of (?:undefined|null) \(reading ['"]([^'"]+)['"]\)/i,
];

function uniqueMatches(text, patterns) {
  const found = new Set();
  for (const pattern of patterns) {
    const regex = new RegExp(pattern.source, pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`);
    let match;
    while ((match = regex.exec(text)) !== null) {
      if (match[1]) found.add(match[1]);
      if (match[0] === "") regex.lastIndex += 1;
    }
  }
  return found;
}

// Extracts `node:*` specifiers only from lines that carry an explicit
// missing/unsupported builtin rejection. Returns `matched` so a rejection with
// no named specifier still classifies correctly.
function extractMissingNodeBuiltins(text) {
  const found = new Set();
  let matched = false;
  for (const line of String(text || "").split(/\r?\n/)) {
    if (!NODE_BUILTIN_REJECTIONS.some((pattern) => pattern.test(line))) continue;
    matched = true;
    const regex = /node:[a-z0-9_./-]+/gi;
    let match;
    while ((match = regex.exec(line)) !== null) {
      const specifier = match[0].replace(/[.,;:)\]}]+$/, "").toLowerCase();
      if (specifier.length > "node:".length) found.add(specifier);
    }
  }
  return { matched, builtins: [...found] };
}

export function classifyFailure(text, timedOut = false) {
  if (timedOut) {
    return { failureClass: "timeout", missingNodeBuiltins: [], missingApis: [] };
  }
  const body = String(text || "");
  const builtins = extractMissingNodeBuiltins(body);
  if (builtins.matched) {
    return {
      failureClass: "missing-node-builtin",
      missingNodeBuiltins: builtins.builtins,
      missingApis: [],
    };
  }
  if (CJS_PATTERNS.some((pattern) => pattern.test(body))) {
    return { failureClass: "cjs-unsupported", missingNodeBuiltins: [], missingApis: [] };
  }
  if (RESOLVE_PATTERNS.some((pattern) => pattern.test(body))) {
    return { failureClass: "npm-resolve-error", missingNodeBuiltins: [], missingApis: [] };
  }
  const missingApis = [...uniqueMatches(body, API_PATTERNS)];
  if (missingApis.length > 0) {
    return { failureClass: "missing-api", missingNodeBuiltins: [], missingApis };
  }
  return { failureClass: "runtime-error", missingNodeBuiltins: [], missingApis: [] };
}

function tail(text, limit = 2000) {
  const trimmed = (text || "").trimEnd();
  return trimmed.length > limit ? trimmed.slice(trimmed.length - limit) : trimmed;
}

function firstLine(text) {
  const line = (text || "").split("\n").find((candidate) => candidate.trim() !== "") || "";
  return line.trim();
}

function percentage(part, total) {
  return total === 0 ? 0 : (part / total) * 100;
}

function formatPercent(value) {
  return `${value.toFixed(1)}%`;
}

function sortedCounts(map, limit = 25) {
  return [...map.entries()]
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .slice(0, limit)
    .map(([name, count]) => ({ name, count }));
}

function aggregate(results, runtimeList) {
  const summary = {
    results: results.length,
    passed: 0,
    failed: 0,
    timedOut: 0,
    passRate: 0,
    byRuntime: {},
    byCategory: {},
    failureTaxonomy: {},
    topMissingNodeBuiltins: [],
    expectedNodeBuiltinGaps: [],
    surpriseNodeBuiltinGaps: [],
    topMissingApis: [],
  };
  const builtinCounts = new Map();
  const expectedGapCounts = new Map();
  const surpriseGapCounts = new Map();
  const apiCounts = new Map();
  const categoryKeys = new Set();
  for (const runtime of runtimeList) {
    summary.byRuntime[runtime] = { passed: 0, failed: 0, total: 0, passRate: 0 };
  }
  for (const result of results) {
    categoryKeys.add(result.category);
    if (!summary.byCategory[result.category]) {
      summary.byCategory[result.category] = { passed: 0, failed: 0, total: 0, passRate: 0 };
    }
    summary.byCategory[result.category].total += 1;
    summary.byRuntime[result.runtime].total += 1;
    if (result.status === "pass") {
      summary.passed += 1;
      summary.byCategory[result.category].passed += 1;
      summary.byRuntime[result.runtime].passed += 1;
    } else {
      summary.failed += 1;
      if (result.status === "timeout") summary.timedOut += 1;
      summary.byCategory[result.category].failed += 1;
      summary.byRuntime[result.runtime].failed += 1;
      const failureClass = result.failureClass || "runtime-error";
      summary.failureTaxonomy[failureClass] = (summary.failureTaxonomy[failureClass] || 0) + 1;
      for (const builtin of result.missingNodeBuiltins || []) {
        builtinCounts.set(builtin, (builtinCounts.get(builtin) || 0) + 1);
      }
      for (const builtin of result.expectedMissingNodeBuiltins || []) {
        expectedGapCounts.set(builtin, (expectedGapCounts.get(builtin) || 0) + 1);
      }
      for (const builtin of result.surpriseMissingNodeBuiltins || []) {
        surpriseGapCounts.set(builtin, (surpriseGapCounts.get(builtin) || 0) + 1);
      }
      for (const api of result.missingApis || []) {
        apiCounts.set(api, (apiCounts.get(api) || 0) + 1);
      }
    }
  }
  summary.passRate = percentage(summary.passed, summary.results);
  for (const stats of Object.values(summary.byRuntime)) {
    stats.passRate = percentage(stats.passed, stats.total);
  }
  for (const stats of Object.values(summary.byCategory)) {
    stats.passRate = percentage(stats.passed, stats.total);
  }
  summary.topMissingNodeBuiltins = sortedCounts(builtinCounts);
  summary.expectedNodeBuiltinGaps = sortedCounts(expectedGapCounts);
  summary.surpriseNodeBuiltinGaps = sortedCounts(surpriseGapCounts);
  summary.topMissingApis = sortedCounts(apiCounts);
  summary.categories = [...categoryKeys].sort();
  return summary;
}

// Escape `\` before `|`. Doing the pipe first would let a following backslash
// pass double-escape the inserted slash, and a raw `\` before `|` would
// unescape the pipe. CR, LF, and CRLF are flattened so a cell cannot break the row.
export function escapeCell(value) {
  return String(value)
    .replace(/\\/g, "\\\\")
    .replace(/\|/g, "\\|")
    .replace(/[\r\n]+/g, " ")
    .trim();
}

function renderMarkdown(report) {
  const { metadata, summary, results } = report;
  const lines = [];
  lines.push("# npm compatibility scorecard");
  lines.push("");
  lines.push(`Generated: ${metadata.generatedAt}`);
  lines.push("");
  lines.push(
    `Manifest: \`${metadata.manifest}\` (${metadata.manifestCount}/${metadata.expectedManifestCount} packages) · ` +
      `Runtimes: ${metadata.runtimes.join(", ")} · ` +
      `Filter: ${metadata.filter ? `\`${metadata.filter}\`` : "none"} · ` +
      `Limit: ${metadata.limit} · Timeout: ${metadata.timeoutSeconds}s · ` +
      `node-globals: ${metadata.nodeGlobals ? "on" : "off"}`,
  );
  lines.push("");
  lines.push("## Overall");
  lines.push("");
  lines.push("| Runtime | Packages | Passed | Failed | Pass rate |");
  lines.push("| --- | ---: | ---: | ---: | ---: |");
  for (const runtime of metadata.runtimes) {
    const stats = summary.byRuntime[runtime];
    lines.push(
      `| ${runtime} | ${stats.total} | ${stats.passed} | ${stats.failed} | ${formatPercent(stats.passRate)} |`,
    );
  }
  lines.push(
    `| **all** | ${summary.results} | ${summary.passed} | ${summary.failed} | **${formatPercent(summary.passRate)}** |`,
  );
  lines.push("");
  lines.push(`Selected packages: ${metadata.selectedCount}. Timed out: ${summary.timedOut}.`);
  lines.push("");
  lines.push("## By category");
  lines.push("");
  lines.push("| Category | Passed | Failed | Pass rate |");
  lines.push("| --- | ---: | ---: | ---: |");
  for (const category of summary.categories) {
    const stats = summary.byCategory[category];
    lines.push(
      `| ${category} | ${stats.passed} | ${stats.failed} | ${formatPercent(stats.passRate)} |`,
    );
  }
  lines.push("");
  lines.push("## Failure taxonomy");
  lines.push("");
  lines.push("| Failure class | Count | Share of failures |");
  lines.push("| --- | ---: | ---: |");
  const taxonomy = Object.entries(summary.failureTaxonomy).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  if (taxonomy.length === 0) {
    lines.push("| none | 0 | 0.0% |");
  }
  for (const [name, count] of taxonomy) {
    lines.push(`| ${name} | ${count} | ${formatPercent(percentage(count, summary.failed))} |`);
  }
  lines.push("");
  lines.push("## Node builtin gaps (expected vs surprise)");
  lines.push("");
  lines.push(
    `Expected gaps are \`node:*\` specifiers declared in \`expect_node_builtins\`; ` +
      `surprises are observed gaps that were not declared, and are the more actionable signal.`,
  );
  lines.push("");
  if (summary.expectedNodeBuiltinGaps.length === 0 && summary.surpriseNodeBuiltinGaps.length === 0) {
    lines.push("No missing `node:*` builtins observed.");
  } else {
    lines.push("### Expected gaps");
    lines.push("");
    if (summary.expectedNodeBuiltinGaps.length === 0) {
      lines.push("None.");
    } else {
      lines.push("| Builtin | Failing runs |");
      lines.push("| --- | ---: |");
      for (const item of summary.expectedNodeBuiltinGaps) {
        lines.push(`| \`${item.name}\` | ${item.count} |`);
      }
    }
    lines.push("");
    lines.push("### Surprise gaps");
    lines.push("");
    if (summary.surpriseNodeBuiltinGaps.length === 0) {
      lines.push("None — every observed gap was expected.");
    } else {
      lines.push("| Builtin | Failing runs |");
      lines.push("| --- | ---: |");
      for (const item of summary.surpriseNodeBuiltinGaps) {
        lines.push(`| \`${item.name}\` | ${item.count} |`);
      }
    }
  }
  lines.push("");
  lines.push("## Top missing APIs");
  lines.push("");
  if (summary.topMissingApis.length === 0) {
    lines.push("No missing APIs observed.");
  } else {
    lines.push("| API | Failing runs |");
    lines.push("| --- | ---: |");
    for (const item of summary.topMissingApis) {
      lines.push(`| \`${item.name}\` | ${item.count} |`);
    }
  }
  lines.push("");
  lines.push("## Per-package results");
  lines.push("");
  lines.push(
    "| Runtime | Package | Category | Format | Resolved | Status | Failure | ms | Builtins | Detail |",
  );
  lines.push("| --- | --- | --- | --- | --- | --- | --- | ---: | --- | --- |");
  const ordered = [...results].sort((a, b) => {
    if (a.runtime !== b.runtime) return a.runtime.localeCompare(b.runtime);
    if (a.status !== b.status) return a.status === "pass" ? 1 : -1;
    if (a.category !== b.category) return a.category.localeCompare(b.category);
    return a.package.localeCompare(b.package);
  });
  for (const result of ordered) {
    const detail = result.status === "pass" ? "" : firstLine(result.stderrTail || result.stdoutTail || "");
    const builtins = (result.missingNodeBuiltins || []).join(", ");
    lines.push(
      `| ${result.runtime} | \`${escapeCell(result.package)}\` | ${escapeCell(result.category)} | ` +
        `${result.format} | ${result.resolvedVersion || "unknown"} | ${result.status} | ` +
        `${result.failureClass || ""} | ${result.durationMs} | ${escapeCell(builtins)} | ` +
        `${escapeCell(detail.slice(0, 160))} |`,
    );
  }
  lines.push("");
  lines.push("### Taxonomy definitions");
  lines.push("");
  lines.push("- `missing-node-builtin`: the package needs a `node:*` module the runtime does not implement.");
  lines.push("- `cjs-unsupported`: CommonJS `require`/`module.exports`/`.cjs` code that the strict-ESM runtime rejects.");
  lines.push("- `npm-resolve-error`: registry fetch, tarball/integrity, version, or peer-dependency resolution failure.");
  lines.push("- `missing-api`: a global or object member is absent (`x is not a function` / `x is not defined`).");
  lines.push("- `timeout`: the package exceeded the per-package timeout.");
  lines.push("- `runtime-error`: any other uncaught exception.");
  lines.push("");
  return `${lines.join("\n")}\n`;
}

// Reads the resolved version that vaeljs pinned into `vael.lock` in the
// per-package workspace. This is the version actually loaded, not a re-query.
function readResolvedVersion(workspace, entry) {
  const lockPath = join(workspace, "vael.lock");
  if (!existsSync(lockPath)) return null;
  try {
    const lock = JSON.parse(readFileSync(lockPath, "utf8"));
    const constraint = entry.version || "latest";
    const target = lock.specifiers?.[`${entry.name}@${constraint}`];
    if (typeof target === "string") {
      const at = target.lastIndexOf("@");
      if (at > 0) return target.slice(at + 1).split("~")[0];
    }
    for (const [key, value] of Object.entries(lock.packages || {})) {
      if (key.startsWith(`${entry.name}@`)) {
        if (value && typeof value.version === "string") return value.version;
        return key.slice(entry.name.length + 1).split("~")[0];
      }
    }
  } catch {
    // A malformed or partially written lockfile just means "unknown".
  }
  return null;
}

async function main() {
  let options;
  let limit;
  try {
    options = parseArgs(process.argv.slice(2));
    if (options.help) {
      process.stdout.write(USAGE);
      return;
    }
    if (!ALLOWED_RUNTIMES.has(options.runtime)) {
      throw new Error(`--runtime must be one of ${[...ALLOWED_RUNTIMES].join(", ")}, got ${options.runtime}`);
    }
    limit = parseInteger(options.limit, "--limit", 1);
  } catch (err) {
    fail(err.message);
  }
  const timeoutSeconds = options.timeout;

  const document = loadManifest(options.manifest);
  const { packages, errors } = validateManifest(document);
  if (!packages || errors.length > 0) {
    for (const error of errors) console.error(`  - ${error}`);
    fail(`manifest validation failed (${errors.length} error${errors.length === 1 ? "" : "s"})`);
  }

  const syntaxErrors = validateSyntax(packages);
  if (syntaxErrors.length > 0) {
    for (const error of syntaxErrors) console.error(`  - ${error}`);
    fail(`smoke snippet syntax check failed (${syntaxErrors.length} error${syntaxErrors.length === 1 ? "" : "s"})`);
  }

  const categories = [...new Set(packages.map((entry) => entry.category))].sort();
  console.log(
    `Manifest: ${packages.length} packages, ${categories.length} categories, ${packages.length} unique names.`,
  );
  console.log(`Syntax: ${packages.length}/${packages.length} smoke snippets parsed successfully.`);
  console.log(`npm rewrite: ${packages.length}/${packages.length} entries produce an npm: specifier.`);

  if (options.dryRun) {
    console.log("Dry run OK.");
    return;
  }

  const runtimeList = runtimesFor(options.runtime);
  for (const runtime of runtimeList) {
    const bin = binaryFor(runtime, options);
    if (!existsSync(bin)) {
      fail(`binary does not exist: ${bin} (build it or pass --${runtime === "vjs" ? "vjs" : "lite"} <path>)`);
    }
  }

  const selected = selectedPackages(packages, options.filter, limit);
  if (selected.length === 0) {
    fail(`no packages matched --filter ${JSON.stringify(options.filter)}`);
  }

  const baseDir = mkdtempSync(join(tmpdir(), "vaeljs-npm-compat-"));
  const cacheRoot = join(baseDir, "cache");
  mkdirSync(cacheRoot, { recursive: true });
  const startedAt = new Date();
  const results = [];

  console.log(
    `Live run: ${selected.length} package(s) × ${runtimeList.length} runtime(s), timeout ${timeoutSeconds}s.`,
  );

  // Builds and flushes the report. Called after every row so an interrupted or
  // timed-out run still leaves the partial scorecard on disk.
  const flushReport = () => {
    const summary = aggregate(results, runtimeList);
    const report = {
      schemaVersion: 1,
      metadata: {
        generatedAt: new Date().toISOString(),
        startedAt: startedAt.toISOString(),
        manifest: options.manifest,
        manifestCount: packages.length,
        expectedManifestCount: EXPECTED_PACKAGE_COUNT,
        selectedCount: selected.length,
        runtimes: runtimeList,
        filter: options.filter,
        limit,
        timeoutSeconds,
        nodeGlobals: options.nodeGlobals === true,
        mode: "live",
      },
      summary,
      results: [...results],
    };
    if (options.outJson) {
      mkdirSync(dirname(options.outJson), { recursive: true });
      writeFileSync(options.outJson, `${JSON.stringify(report, null, 2)}\n`, "utf8");
    }
    if (options.outMd) {
      mkdirSync(dirname(options.outMd), { recursive: true });
      writeFileSync(options.outMd, renderMarkdown(report), "utf8");
    }
    return report;
  };

  installSignalHandlers(() => {
    flushReport();
  });

  try {
    for (const entry of selected) {
      for (const runtime of runtimeList) {
        const bin = binaryFor(runtime, options);
        const workspace = join(baseDir, runtime, safeName(entry.name));
        const cacheDir = join(cacheRoot, runtime);
        mkdirSync(workspace, { recursive: true });
        mkdirSync(cacheDir, { recursive: true });
        writeFileSync(
          join(workspace, "package.json"),
          `${JSON.stringify(
            {
              name: "vaeljs-npm-compat-probe",
              private: true,
              type: "module",
              dependencies: { [entry.name]: entry.version || "latest" },
            },
            null,
            2,
          )}\n`,
          "utf8",
        );
        const source = toNpmSpecifierSource(entry.smoke, entry);
        const entryFile = join(workspace, "entry.mjs");
        writeFileSync(entryFile, `${source.trimEnd()}\n`, "utf8");

        const started = Date.now();
        const outcome = await runProcess(bin, cliArgs(entryFile, options.nodeGlobals), {
          cwd: workspace,
          env: buildScrubbedEnv(process.env, { workspace, cacheDir }),
          timeoutMs: timeoutSeconds * 1000,
        });
        const durationMs = Date.now() - started;
        const passed = !outcome.timedOut && outcome.code === 0;
        const text = `${outcome.stdout}\n${outcome.stderr}`;
        const classification = passed
          ? { failureClass: null, missingNodeBuiltins: [], missingApis: [] }
          : classifyFailure(text, outcome.timedOut);
        const expectedNodeBuiltins = entry.expect_node_builtins || [];
        const missingNodeBuiltins = classification.missingNodeBuiltins;
        const result = {
          runtime,
          package: entry.name,
          category: entry.category,
          format: entry.format,
          resolvedVersion: readResolvedVersion(workspace, entry),
          expectNodeBuiltins: expectedNodeBuiltins,
          status: passed ? "pass" : outcome.timedOut ? "timeout" : "fail",
          exitCode: outcome.code,
          signal: outcome.signal,
          durationMs,
          failureClass: classification.failureClass,
          missingNodeBuiltins,
          expectedMissingNodeBuiltins: missingNodeBuiltins.filter((builtin) =>
            expectedNodeBuiltins.includes(builtin),
          ),
          surpriseMissingNodeBuiltins: missingNodeBuiltins.filter(
            (builtin) => !expectedNodeBuiltins.includes(builtin),
          ),
          missingApis: classification.missingApis,
          stdoutTail: tail(outcome.stdout),
          stderrTail: tail(outcome.stderr),
        };
        results.push(result);
        const label = passed ? "PASS" : `FAIL(${result.failureClass})`;
        console.log(
          `[${results.length}/${selected.length * runtimeList.length}] ${runtime} ${entry.name}: ${label} (${durationMs}ms)`,
        );
        flushReport();
      }
    }
  } finally {
    if (options.keepTemp) {
      console.log(`Temporary workspace kept at ${baseDir}`);
    } else {
      rmSync(baseDir, { recursive: true, force: true });
    }
  }

  const report = flushReport();
  const { summary } = report;
  if (options.outJson) {
    console.log(`JSON report: ${options.outJson}`);
  }
  if (options.outMd) {
    console.log(`Markdown report: ${options.outMd}`);
  } else if (!options.outJson) {
    process.stdout.write(`\n${renderMarkdown(report)}`);
  }

  console.log(
    `Result: ${summary.passed} passed, ${summary.failed} failed (${formatPercent(summary.passRate)} pass rate).`,
  );
  if (summary.surpriseNodeBuiltinGaps.length > 0) {
    console.log(
      `Surprise node builtin gaps: ${summary.surpriseNodeBuiltinGaps.map((gap) => gap.name).join(", ")}`,
    );
  }
  if (options.failOnFailures && summary.failed > 0) {
    process.exitCode = 1;
  }
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : "";
if (invokedPath === fileURLToPath(import.meta.url)) {
  await main();
}
