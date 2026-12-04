# vaeljs-builtins

Engine-independent implementations of Vael built-in modules shared by the V8
runtime (`vaeljs-core`) and the QuickJS runtime (`vaeljs-lite-core`).

The crate contains Rust logic, shared ECMAScript factory/wrapper sources, and
metadata only. It has no `deno_core` dependency, no `rquickjs` dependency, and
performs no I/O, so it can sit in both dependency graphs without moving an
engine across the separation boundary.

```sh
cargo test -p vaeljs-builtins --all-features
cargo test -p vaeljs-builtins
cargo tree -p vaeljs-builtins --all-features -e normal
```

## What is shared

Each module contributes a `BuiltinModule` descriptor with its canonical `vael:`
specifier, exact export names, and `Backend` (`Backend::Rust` or
`Backend::Ecmascript`):

* **`Backend::Rust` (`chars`, `os`, `strings`, `uuid`)**: pure Rust
  implementations with total predicates, target constants, or explicit error
  results. V8 binds native V8 function objects or host ops; QuickJS exports
  native QuickJS values and functions from native modules.
* **`Backend::Ecmascript` (`ansi`, `assert`, `console`, `fmt`, `path`, `slices`, `test`)**:
  shared ECMAScript factory functions (`ansi.js`, `assert.js`, `console.js`,
  `fmt.js`, `path.js`, `slices.js`, `test.js`) and `.esm.js` re-export wrappers
  parameterized by engine-supplied host hooks (`getEnv`, `isStdoutTty`,
  `writeStdout`, `isNativePromise`, `observePromise`, `print`, `isWindows`,
  `readCwd`, `chars` case mappers, rejection tracking, job/event-loop checks,
  and optional timers).

In both engines, the registry entry and the ES module exports share function and
class identity while the ES module namespace remains a distinct object (for
`vael:console`, the registry entry is the live mutable `globalThis.console`
object).

## Module selection

Every shared module has its own Cargo feature: `ansi`, `assert`, `chars`,
`console`, `fmt`, `os`, `path`, `slices`, `strings`, `test`, and `uuid` (`fmt`
registers `vael:fmt`, `vael:fmt/printf`, `vael:fmt/inspect`,
`vael:fmt/strip-ansi-code`, `vael:fmt/bytes`, and `vael:fmt/duration`; `uuid`
registers `vael:uuid`, `vael:uuid/v4`, and `vael:uuid/v7`; `slices` implies
`chars`).

* `vaeljs-core` enables `assert`, `console`, `os`, `path`, `test`, and `uuid`
  unconditionally and `ansi`, `chars`, `fmt`, `slices`, and `strings` in its
  default feature set. `vael-slices` implies `vael-chars` because `CharSlice`
  captures the native `chars.toUpper` and `chars.toLower` functions.
* `vaeljs-lite-core` enables `vael-ansi`, `vael-assert`, `vael-chars`,
  `vael-console`, `vael-fmt`, `vael-os`, `vael-path`, `vael-slices`,
  `vael-strings`, `vael-test`, and `vael-uuid` from this crate in its default
  feature set. `default-features = false` removes the
  `vaeljs-builtins` dependency (and transitive `getrandom`/`uuid`), the registry
  entries, the loader entries, and the introspection list entries.
* `vaeljs-builtins` itself has no default module features. A build without a
  module has no descriptor and no implementation code for it.

Cargo features are additive and unify across the dependency graph. Module
selection is compile-time surface selection, not a sandbox.

## `vael:ansi`

The canonical specifier and registry key is `vael:ansi` (`ansi` feature). It
exports 100 frozen, primordial-safe symbols (constants `BEL`, `CSI`, `ESC`,
`OSC`, `RESET`, `ST`, frozen `ColorLevel` and `CursorShape` enums, SGR
modifiers and 16/256/24-bit/hex color helpers, `style`, cursor/erase/scroll/DEC
sequences, sanitized `setTitle` and `hyperlink`, `syncOutput*`, `beep`,
`detectColorLevel`, `isColorEnabled`, `stripAnsi`, `visibleWidth`, `truncate`,
and `wrap`). Host hooks are optional `{ getEnv(name), isStdoutTty() }`, falling
back to `undefined` and `false` when omitted.

## `vael:fmt`

Canonical specifiers and registry keys (`fmt` feature): `vael:fmt` (`echo`,
`echof`, `errorf`, `inspect`, `print`, `printf`, `setNoColor`, `sprintf`,
`stripAnsiCode`), `vael:fmt/printf` (`echo`, `echof`, `errorf`, `print`,
`printf`, `setNoColor`, `sprintf`), `vael:fmt/inspect` (`inspect`),
`vael:fmt/strip-ansi-code` (`stripAnsiCode`), `vael:fmt/bytes` (`format`), and
`vael:fmt/duration` (`format`). Matches `@neotales/fmt@0.0.0` formatting and
parsing behavior with primordial-safe ECMAScript and optional host hooks
`{ writeStdout(text), getEnv(name) }`.

## `vael:assert` and `vael:test`

* `vael:assert` (`assert` feature): callable `assert` / `ok`, `equals`,
  `notEquals`, `strictEquals`, `notStrictEquals`, `fail`, `throws`,
  `doesNotThrow`, `rejects`, `doesNotReject`, and `AssertionError` (`code:
  "VAEL_ASSERT"`). Native Promises are checked and observed through engine hooks
  without consulting user `.then` or `Symbol.species`.
* `vael:test` (`test` feature): `test`, `run`, `MAX_TESTS`, and
  `TestFailureError` (`code: "VAEL_TEST_FAILURES"`). When host timers are
  unavailable (QuickJS), `test(..., { timeout })` is rejected explicitly with
  `VAEL_TEST_NO_TIMER`, and `run({ settle: true })` drains the bounded job queue.

The shared JavaScript contract suite in `tests/js/shared/*.test.js` runs under
both engines:

```sh
cargo run -p vaeljs --bin vjs -- test 'tests/js/shared/*.test.js'
cargo run -p vaeljs-lite --bin vjs-lite -- test 'tests/js/shared/*.test.js'
```

## `vael:chars`

The canonical specifier and registry key is `vael:chars`.

| Export | Contract |
| --- | --- |
| `isChar` | True for a Unicode scalar value (integer `0..=0x10FFFF`, excluding surrogates). |
| `isAscii` | True for a scalar value `0..=0x7F`. |
| `isLatin1` | True for a scalar value `0..=0xFF`. |
| `isControl` | Unicode category `Cc`. |
| `isDigit` | Unicode category `Nd`; other numerals are false. |
| `isLetter` | Unicode category `L`. |
| `isLetterOrDigit` | Category `L` or `Nd`. |
| `isLower` | Unicode category `Ll`. |
| `isUpper` | Unicode category `Lu`. |
| `isPunc` | Unicode category `P`. |
| `isSpace` | ASCII `\t\n\v\f\r`, space, U+0085, categories `Zs`, `Zl`, and `Zp`. U+FEFF and U+200B are false. |
| `isSymbol` | Unicode category `S`, including emoji. |
| `toLower` | One-code-point lowercase mapping (Unicode 16.0); expanding mappings return the input. |
| `toUpper` | One-code-point uppercase mapping (Unicode 16.0); expanding mappings return the input. |

All predicates are total: a non-number, a non-integer, a surrogate, an
out-of-range value, or `NaN` returns `false`. `toLower` and `toUpper` throw
`TypeError` for a non-number and `RangeError` for a non-scalar number.

The module calls no host op, reads no environment or file, and adds no
capability. It is not a sandbox.

## `vael:os`

The canonical specifier and registry key is `vael:os`.

| Export | Contract |
| --- | --- |
| `platform` | Deno-compatible build-target OS name (e.g. `"darwin"`, `"linux"`, `"windows"`). |
| `arch` | Normalized build-target CPU architecture (e.g. `"amd64"`, `"arm64"`, `"386"`, `"arm"`, `"riscv64"`, `"ppc64le"`, `"ppc64"`, `"s390x"`, `"loong64"`). |

`platform` uses Deno's `Deno.build.os` target vocabulary rather than Rust's
`"macos"` or Node's `"win32"`. `arch` uses clean OCI/Go-style short names rather
than Rust's `"x86_64"` / `"aarch64"` or Node's `"x64"` / `"ia32"`. Performs no
host probe, reads no environment variable or file, and installs no global.

## `vael:uuid`

Canonical specifiers and registry keys: `vael:uuid` (exports `v4`, `v7`),
`vael:uuid/v4` (named `v4` and `default`), and `vael:uuid/v7` (named `v7` and
`default`). Both engines share one function object per version across all
specifiers.

| Export | Contract |
| --- | --- |
| `v4` | Synchronous RFC 9562 version 4 UUID (36-char lowercase hyphenated text) from OS CSPRNG via fallible `getrandom::fill` + `uuid::Builder`. |
| `v7` | Synchronous RFC 9562 version 7 UUID (48-bit Unix ms timestamp + 74 random bits from OS CSPRNG). Refuses times outside `0..2^48` ms with `VAEL_UUID_CLOCK`. |

Both reject any arguments with `TypeError`, have no insecure fallback, never
panic on CSPRNG failure (returning `Error` with `code: "VAEL_UUID_RANDOM"` and a
fixed non-secret `cause`), and promise no monotonicity.

## `vael:strings`

The canonical specifier and registry key is `vael:strings`.

| Export | Contract |
| --- | --- |
| `equalFold` | Compare two strings under simple case folding. |
| `startsWithFold` | True when the text begins with the prefix under folding. |
| `endsWithFold` | True when the text ends with the suffix under folding. |
| `indexOfFold` | First folded occurrence as a UTF-16 code unit index, or `-1`. |
| `lastIndexOfFold` | Last folded occurrence at or before an optional limit, or `-1`. |
| `trim` | Remove leading and trailing code points in an optional set; with no set, exactly `String.prototype.trim`. |
| `trimStart` | Remove leading code points; with no set, exactly `String.prototype.trimStart`. |
| `trimEnd` | Remove trailing code points; with no set, exactly `String.prototype.trimEnd`. |

The functions operate on UTF-16 code units. A lone surrogate is compared as
itself and never matches half of a surrogate pair; indices are code unit
offsets, not code point offsets. Folding is Unicode 16.0 simple case folding
from a generated table, so `"K"` equals U+212A KELVIN SIGN, `"s"` equals
U+017F LONG S, `"I"` does not equal U+0131 DOTLESS I, and `"ss"` does not equal
`"ß"`. Non-string arguments throw `TypeError`; a non-integer index throws
`RangeError`, while `Infinity` and `-Infinity` clamp. `indexOfFold` and
`lastIndexOfFold` stream through a fixed 1024-code-unit engine window instead
of copying the whole text; a small `fromIndex` reads only the prefix the scan
needs. The binding bounds copied units and retained window memory; it does not
claim a time bound for V8's internal rope traversal inside `write_v2`. The
module calls no host op and adds no capability.

## Precise limits

* **Category and case-mapping data are pinned to Unicode 16.0.**
  Classification uses the Unicode 16.0 General_Category tables from
  `unicode-general-category`. `toLower` and `toUpper` use generated lookup
  tables from the pinned Unicode 16.0 `UnicodeData.txt` and `SpecialCasing.txt`
  artifacts (omitting expanding mappings such as `U+0130` lowercase -> `0069 0307`
  so they return the input unchanged), so both engines and every compiler
  release classify and map the same input identically.
  `isSpace` is intentionally Go's `unicode.IsSpace` contract, not JavaScript
  `\s`: U+FEFF is not whitespace.
* **Folding and case mapping are both pinned to Unicode 16.0.** Both
  `vael:strings` (`CaseFolding.txt`) and `vael:chars` (`UnicodeData.txt` +
  `SpecialCasing.txt`) use generated tables pinned to Unicode 16.0, independent
  of the Rust compiler's stdlib Unicode release.
* **Captured native functions.** The engine creates the function objects once,
  before user code runs. Replacing a JavaScript intrinsic afterwards does not
  change the module. Code that replaces a realm intrinsic before the runtime is
  constructed is not defended against.
* **One module instance per realm.** The registry object is frozen and cached.
  The ES module namespace is a distinct object whose named exports are the same
  function objects as the registry properties.
* **Rust signatures are internal.** The public contract is the JavaScript
  module behavior. The crate's exact Rust signatures are not a stable ABI.

## Case-folding data

`vael:strings` folds with a generated table from the exact official Unicode 16.0
`CaseFolding.txt` artifact. The source URL, version header, SHA-256, selection
rules, and Unicode License V3 notice are in
[`data/unicode/README.md`](data/unicode/README.md) and
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

```sh
python3 scripts/generate_case_fold.py
python3 scripts/generate_case_fold.py --check
```

The generator refuses a mismatched hash or version header. A unit test
independently hashes the pinned artifact and compares every Unicode code point
and every lone surrogate unit against `simple_fold`, without using the
generator.

## Cross-engine tests

`tests/fixtures/chars_contract.js` and `tests/fixtures/strings_contract.js` are
run by both `vaeljs-core` and `vaeljs-lite-core`. Each test replaces two tokens with its adapter's specifier and
registry key. The fixture covers Unicode boundaries, scalar and category edge
cases, expanding case mappings, error classes, captured intrinsics, and module
import identity. Engine-specific tests additionally assert that every export is
a native function (`Function.prototype.toString` contains `[native code]`).

## V8 native module registration

`vael:chars`, `vael:strings`, and the `node:*` compatibility modules are backed
by native V8 function objects / host ops and registered eagerly during runtime
assembly using stock `deno_core`'s `JsRuntime::lazy_load_es_module_with_code`.
Each built-in exposes an eagerly evaluated ESM facade whose bindings capture
the exact underlying objects before user code executes, and any temporary
bootstrap global is removed before user code runs. The V8 loader serves only an
empty deduplication sentinel for `vael:chars` and `vael:strings`, and the
module map reuses the eagerly evaluated module.

## Artifact checks

The engine test suites include artifact scans. The V8 scan looks for the Rust
`chars` and `strings` error texts, which only link when the module is compiled
in, and for distinctive byte sequences from the still-JavaScript `slices`
implementation. The QuickJS scan looks for the Rust `chars` error text. A disabled build must not
contain the corresponding sequences, and an enabled build must. A control string
from the always-present `Vael` surface proves the scan is reading real bytes. The
sequences are decoded from hex at runtime, so the test source cannot satisfy its
own scan.
