import { test } from "node:test";
import assert from "node:assert/strict";

import {
  buildScrubbedEnv,
  classifyFailure,
  cliArgs,
  escapeCell,
  parseArgs,
  toNpmSpecifierSource,
  validateManifest,
} from "./run.mjs";

test("toNpmSpecifierSource rewrites subpath imports", () => {
  const entry = { name: "csv-parse" };
  const source = 'import { parse } from "csv-parse/sync";';
  assert.equal(
    toNpmSpecifierSource(source, entry),
    'import { parse } from "npm:csv-parse/sync";',
  );
});

test("toNpmSpecifierSource does not rewrite a longer package name", () => {
  const entry = { name: "ms" };
  const source = 'import ms from "ms";\nimport other from "ms-foo";';
  const rewritten = toNpmSpecifierSource(source, entry);
  assert.match(rewritten, /from "npm:ms"/);
  assert.match(rewritten, /from "ms-foo"/);
  assert.doesNotMatch(rewritten, /npm:ms-foo/);
});

test("toNpmSpecifierSource rewrites scoped packages", () => {
  const entry = { name: "@babel/parser" };
  const source = 'import { parse } from "@babel/parser";';
  assert.equal(
    toNpmSpecifierSource(source, entry),
    'import { parse } from "npm:@babel/parser";',
  );
});

test("toNpmSpecifierSource rewrites dynamic imports and pins versions", () => {
  const source = 'const m = await import("ms");';
  assert.equal(toNpmSpecifierSource(source, { name: "ms" }), 'const m = await import("npm:ms");');
  assert.equal(
    toNpmSpecifierSource(source, { name: "ms", version: "2.1.3" }),
    'const m = await import("npm:ms@2.1.3");',
  );
});

test("classifyFailure ignores node:* specifiers in stack frames", () => {
  const text = [
    "TypeError: boom",
    "    at Object.<anonymous> (/app/node_modules/foo/index.js:1:1)",
    "    at node:fs:1:1",
    "    at node:url:1:1",
  ].join("\n");
  assert.notEqual(classifyFailure(text).failureClass, "missing-node-builtin");
});

test("classifyFailure does not treat a .cjs stack frame as CommonJS rejection", () => {
  const text = "Error: boom\n    at Object.<anonymous> (/app/node_modules/foo/index.cjs:1:1)";
  assert.notEqual(classifyFailure(text).failureClass, "cjs-unsupported");
});

test("classifyFailure does not treat crypto errors as npm resolution failures", () => {
  const digest = classifyFailure("Error: Digest method not supported: sha512");
  assert.notEqual(digest.failureClass, "npm-resolve-error");
  const certificate = classifyFailure(
    "Error: self-signed certificate in certificate chain",
  );
  assert.notEqual(certificate.failureClass, "npm-resolve-error");
});

test("classifyFailure recognizes a real missing node:http2 rejection", () => {
  const v8 = classifyFailure(
    "cannot resolve `node:http2`: Node.js built-in modules are not implemented for this specifier",
  );
  assert.equal(v8.failureClass, "missing-node-builtin");
  assert.deepEqual(v8.missingNodeBuiltins, ["node:http2"]);

  const lite = classifyFailure(
    "Error resolving module 'node:http2' from 'npm://registry.npmjs.org/undici': the requested `node:` module is not implemented in vaeljs-lite",
  );
  assert.equal(lite.failureClass, "missing-node-builtin");
  assert.deepEqual(lite.missingNodeBuiltins, ["node:http2"]);
});

test("classifyFailure recognizes module-policy and registry errors", () => {
  const cjs = classifyFailure(
    'unsupported module `lib/index.js` in package `foo`: CommonJS modules (.js without "type": "module") are not supported; vaeljs runs ECMAScript modules',
  );
  assert.equal(cjs.failureClass, "cjs-unsupported");

  const resolve = classifyFailure(
    "cannot resolve `npm:left-pad`: registry error for `left-pad`: HTTP 404 from https://registry.npmjs.org/left-pad",
  );
  assert.equal(resolve.failureClass, "npm-resolve-error");
});

test("buildScrubbedEnv isolates HOME and strips secrets", () => {
  const workspace = "/tmp/vaeljs-npm-compat-workspace";
  const cacheDir = "/tmp/vaeljs-npm-compat-cache";
  const hostEnv = {
    PATH: "/usr/bin:/bin",
    HOME: "/home/someone",
    USERPROFILE: "C:\\Users\\someone",
    GITHUB_TOKEN: "ghs_secret",
    NPM_TOKEN: "npm_secret",
    LANG: "en_US.UTF-8",
  };
  const env = buildScrubbedEnv(hostEnv, { workspace, cacheDir });

  assert.equal(env.HOME, workspace);
  assert.equal(env.USERPROFILE, workspace);
  assert.notEqual(env.HOME, hostEnv.HOME);
  assert.notEqual(env.USERPROFILE, hostEnv.USERPROFILE);
  assert.equal(env.NPM_CONFIG_USERCONFIG, "");
  assert.equal(env.npm_config_userconfig, "");
  assert.equal(env.XDG_CACHE_HOME, cacheDir);
  assert.equal(env.PATH, hostEnv.PATH);
  assert.equal(env.LANG, hostEnv.LANG);
  assert.equal("GITHUB_TOKEN" in env, false);
  assert.equal("NPM_TOKEN" in env, false);
});

test("parseArgs defaults to 60s and leaves node-globals off", () => {
  const options = parseArgs([]);
  assert.equal(options.timeout, 60);
  assert.equal(options.nodeGlobals, false);
  assert.equal(parseArgs(["--node-globals"]).nodeGlobals, true);
});

test("cliArgs forwards --node-globals only when requested", () => {
  assert.deepEqual(cliArgs("/tmp/entry.mjs", false), [
    "--allow-remote",
    "--no-config",
    "/tmp/entry.mjs",
  ]);
  assert.deepEqual(cliArgs("/tmp/entry.mjs", true), [
    "--allow-remote",
    "--no-config",
    "--node-globals",
    "/tmp/entry.mjs",
  ]);
});

test("parseArgs rejects a timeout above the 3600 second cap", () => {
  assert.throws(() => parseArgs(["--timeout", "4000"]), /3600/);
  assert.throws(() => parseArgs(["--timeout=2147484"]), /3600/);
  assert.equal(parseArgs(["--timeout", "20"]).timeout, 20);
  assert.equal(parseArgs(["--timeout=3600"]).timeout, 3600);
});

test("escapeCell escapes backslash before pipe and flattens newlines", () => {
  assert.equal(escapeCell("a|b"), "a\\|b");
  assert.equal(escapeCell("a\\b"), "a\\\\b");
  // A raw backslash must not unescape the following pipe.
  assert.equal(escapeCell("a\\|b"), "a\\\\\\|b");
  assert.equal(escapeCell("a\r\nb\rc\n"), "a b c");
  assert.equal(escapeCell("  x  "), "x");
});

test("validateManifest enforces the 100-package count", () => {
  const single = [
    {
      name: "ms",
      category: "utilities",
      format: "esm",
      smoke: 'import ms from "ms";',
    },
  ];
  const { errors } = validateManifest(single);
  assert.ok(errors.some((error) => error.includes("exactly 100 packages")));
});
