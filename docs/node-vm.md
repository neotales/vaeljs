# `node:vm` capabilities and limits

`node:vm` is not a security sandbox. Main-realm scripts deliberately see the
sanitized runtime global. A fresh QuickJS realm has its own ECMAScript
intrinsics and does not receive VaelJS host APIs, Node globals or a module
loader. Objects, prototypes, accessors and functions passed to that realm keep
their identities and can carry authority. Use a separate restricted process
with a data-only interface to run hostile code.

```js
import { compileFunction, Script } from "node:vm";

new Script("40 + 2").runInThisContext({ timeout: 100 }); // 42
compileFunction("return n + 1", ["n"])(41);             // 42
```

| Feature | V8 | Native QuickJS |
| --- | --- | --- |
| `Script`, `runInThisContext`, `compileFunction` | Yes | Yes |
| `createContext`, `runInContext`, `runInNewContext`, `DONT_CONTEXTIFY` | `ERR_NOT_IMPLEMENTED` | Yes |
| `compileFunction` with ordered `contextExtensions` | Ordinary objects | Empty only |
| `compileFunction` with `parsingContext` | `ERR_NOT_IMPLEMENTED` | Yes |
| Synchronous execution deadline | Yes | Yes |
| `afterEvaluate`, disabled code generation | `ERR_NOT_IMPLEMENTED` | `ERR_NOT_IMPLEMENTED` |
| `breakOnSigint: true` | Interrupts with `ERR_SCRIPT_EXECUTION_INTERRUPTED` | Interrupts with `ERR_SCRIPT_EXECUTION_INTERRUPTED`; on wasm32, or if the OS SIGINT subscription fails, throws `ERR_NOT_IMPLEMENTED` |
| `measureMemory` | Rejects `ERR_NOT_IMPLEMENTED` | Rejects `ERR_NOT_IMPLEMENTED` |

On QuickJS, `createContext(sandbox)` returns the same object. Own properties
are synchronized at `runInContext` boundaries, including on ordinary throws.
Configurable properties are forwarded through guest accessors; descriptors of
those forwarded properties on the guest global are not identical to those of the
sandbox. Lexical bindings stay in the realm. Use `DONT_CONTEXTIFY` if you need the
actual guest global and exact global object descriptors. Successful allocations
hold strong roots until runtime teardown, including contexts allocated by
`runInNewContext`. The limit is 128 per runtime, not 128 concurrent calls.
Context `name`/`origin` options are retained on the realm and used to label
script origins in diagnostics.

Options are read through the prototype chain as data properties (accessors
are never invoked), matching Node: an inherited `timeout`, `parsingContext`,
`breakOnSigint`, or code-generation restriction applies instead of being
silently dropped. One-shot `runIn*Context` helpers compile once; `Script`
construction compiles eagerly and each run recompiles (no code cache).

Scripts accept up to 1 MiB of UTF-8 source (including `compileFunction`
parameters), 256 parameter names and 4,096 keys on bridged QuickJS sandboxes.
Plain guest globals created with `DONT_CONTEXTIFY` have no sandbox bridge and
are not subject to that key limit. Metadata strings are
limited to 4,096 UTF-8 bytes. `timeout` is an integer in milliseconds from 1 to
4,294,967,295. The earliest nested deadline wins; a timeout is not a rollback and
does not cover blocking host calls or promise work that runs later. QuickJS
skips sandbox reconciliation while unwinding an uncatchable interrupt.

VM code does not get a dynamic import callback, even when passed
`USE_MAIN_CONTEXT_DEFAULT_LOADER`. On QuickJS, `compileFunction` bodies
carry `vael-vm:` origins, and every `eval`/`Function`-created script --
from VM code, asynchronously, or from a returned closure -- carries
QuickJS's untrusted `<input>` referrer; both are always denied dynamic
import. Legitimate host code therefore carries a real filename: module
entrypoints are modules, and CJS module bodies are compiled under
their own module filename (tracked by the CJS policy set, regardless
of `.js`/`.cjs` extension), so they may dynamically import subject to
`require(esm)` confinement. On V8, host `eval`/`Function` outside VM
runs keeps Node's behavior. Caller authorization uses engine
resource identities rather than `filename` or `sourceURL`. Diagnostic
`error.vmLocation` is separate from the engine stack. It carries the display
filename and adjusted source coordinates when the runtime can identify a VM
frame on a thrown native error. `displayErrors: false` omits that metadata.

V8 guest realms remain disabled with `deno_core` 0.414.0. The
isolate-wide promise-rejection callback unconditionally reads the current
context's Deno state slot before tracking the rejection. A bare V8 context
doesn't have that slot. Tagging script imports with Deno's native VM option
does not make promise rejection, stack handling, or other isolate-wide guest
callbacks safe. This implementation only compiles and runs in the initialized
main context and does not replace Deno callbacks.
V8's buffered WebAssembly APIs remain available. VaelJS registers a rejection
handler for `compileStreaming` and `instantiateStreaming`, which would
otherwise abort the runtime when Deno's native hook finds no JS handler.

## REPL closure identity (V8 vs Lite)

The `node:repl` evaluator differs between engines in closure
identity. On V8, the REPL is turn-local: a closure captures the
bindings of the turn that created it by value, so a later
reassignment is not observed by an earlier closure:

```js
> let x = 1; function f() { return x; }
> x = 2
> f() // 1 on V8 (turn-local), 2 on Lite (persistent guest realm)
```

V8 sees `1` because it has no separate persistent guest contexts under
`deno_core` 0.414 (each turn layers declarations over the main
realm instead of running in a persistent guest realm). On Lite
(QuickJS), the REPL context is a native guest realm with true
lexical closure identity: the same sequence returns `2`
(`f() === 2`), because the closure shares the persisted lexical
binding that the later turn reassigns. Code that relies on
cross-turn closure identity therefore behaves differently on V8
and Lite; do not assume V8 REPL closures observe later
reassignments of `let` bindings.

## Locked package probes

Copy `tests/js/fixtures/node_vm_packages/` to a disposable project. Pin and
cache `npm:jiti@2.4.2`, `npm:tailwindcss@3.4.17`, and `npm:jsdom@26.1.0` with
`vjs add`, then run `jiti-wrapper.mjs`, `tailwind-config.mjs`, and
`jsdom-window.mjs` with each CLI's `--offline --frozen-lockfile --node-globals`.
These are behavioral probes, not promises of compatibility: jiti and Tailwind
hit the CommonJS caller policy on both engines. jsdom stops at guest creation
on V8 and at the missing guest `Intl` on Lite.
