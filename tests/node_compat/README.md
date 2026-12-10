# Node compatibility and upstream vectors

`run.mjs` executes the JSONC manifest in isolated per-test temporary roots. Set `VJS_BIN` and/or
`VJS_LITE_BIN` to select engines; `NODE_COMPAT_FILTER` filters by test key/module, `NODE_COMPAT_JSON`
writes a scorecard, and `NODE_COMPAT_VERIFY_LOCK=1` verifies every file under `vendor/` against
`UPSTREAM.lock`. Per-entry `flags` precede the test path. Each child receives a dedicated per-test
root containing both its working directory and shim temp files, exposed as
`TMPDIR`/`VAEL_COMPAT_TMPDIR`; that root is removed in `finally`, and cleanup failures are logged
with the path.

`NODE_COMPAT_STRICT_SKIPS=1` executes declared skips as an audit. Every declared skip carries an
`expectedError` diagnostic substring (or per-engine `vjsExpectedError`/`vjsLiteExpectedError` when
the engines fail differently). A declared skip whose failure output matches that substring counts as
`expectedSkipFailed` and passes the audit; an unexpected pass (`staleSkips`) fails loudly, and so
does a failure whose output does not match the declared diagnostic (a `SyntaxError`, an unrelated
crash, or a missing `expectedError`). Infrastructure errors, runtime self-skips, and an audit that
executes zero declared skips or observes zero expected failures also fail.

Vendor changes must record SHA-256 digests in `UPSTREAM.lock`; verification rejects missing,
modified, and unlisted files. `vendor/node/LICENSE` covers the adapted Node `parallel/` tests,
`vendor/wpt/LICENSE.md` covers the WPT WebCrypto and structured-clone copies, and
`vendor/unicode/LICENSE.txt` covers the Unicode data files. Keep those notices with the vendored
sources.

## Adapting Node tests

Use the supported Bun or Deno runtimes:

```sh
bun eng/node-compat/adapt.mjs <upstream-file> <destination>
deno run --allow-read --allow-write eng/node-compat/adapt.mjs <upstream-file> <destination>
bun eng/node-compat/adapt.mjs --self-test
deno run --allow-read --allow-write eng/node-compat/adapt.mjs --self-test
```

The fixed destination layout is `tests/node_compat/vendor/node/parallel/<name>.mjs`; generated
imports resolve `../../../shims/common.mjs` and `../../../shims/fixtures.mjs` from there. Generated
adaptations are pinned to Node v22.14.0 and must not be hand-edited.

Accepted CommonJS forms:

- `const common = require('../common')`
- `const fixtures = require('../common/fixtures')`
- `const tmpdir = require('../common/tmpdir')`
- `const fs = require('node:fs')`
- `const { readFileSync, writeFileSync: write } = require('node:fs')` (aliases become `as`)

Nested, computed, rest, and default-value destructuring are rejected before writing. Relative
non-common specifiers and any remaining `require()` call are rejected. Require-like text inside
comments, strings, and template-literal *text* is left untouched; a `require()` inside a `${...}`
interpolation is code and is rejected.

## Baseline policy

Report passes, skips, and failures by engine/module. Skips require a truthful category and reason;
`strict-skips` is the stale-skip audit. Unicode grapheme vectors are exact; word/sentence vectors
fail any unlisted mismatch and fail when a recorded V8 ICU tailoring starts passing. WebCrypto and
structured-clone runners accept only the narrowly recorded divergences and fail unexpected
resolutions, setup failures, arbitrary errors, and stale successes. Tests use no external network.

## Post-wave-2 status promotions

Three manifest entries are still measured against the alpha.12 release binaries and carry a
`TODO(post-wave2-build)` note: `test-process-features` (both engines), Lite
`test-async-hooks-enable-disable`, and Lite `unicode_segmenter`. Flip them to `pass` once Wave 2
merges and fresh `dev` binaries are built.
