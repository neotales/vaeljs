# `@neotales/types-vaeljs`

Official TypeScript declaration (`.d.ts`) package for the [VaelJS](https://vaeljs.com) (`vjs` and `vjs-lite`) JavaScript and TypeScript runtime, generated directly from `vaeljs-dts` as an ESM package (`"type": "module"`).

Includes both ambient profile entry points and per-module ECMAScript Module (ESM) type re-exports for:

- **`vjs`** (V8 runtime): globals (`Vael`, `console`, and default Web / WinterCG globals such as `fetch`, `Request`, `Response`, `Headers`, `AbortController`, `EventTarget`, `crypto`, `URL`, `ReadableStream`, `Blob`, `File`, `FormData`, `TextEncoder`/`TextDecoder`, `structuredClone`, timers, `queueMicrotask`; opt-in Node-specific globals like `Buffer`/`process`/`global`/`setImmediate` require `--node-globals`) plus **80** built-in modules (**41** `vael:*` + **39** `node:*`)
- **`vjs-lite`** (QuickJS runtime): globals (`Vael`, `console`, and default Web / WinterCG globals; opt-in Node-specific globals require `--node-globals`) plus **62** built-in modules (**32** `vael:*` + **30** `node:*`)

By default, Node compatibility adds Web/WinterCG globals and extended WebCrypto. With `--no-node-compat`, the native text codecs and the native WebCrypto subset remain available in both CLI builds. Node-specific globals (`Buffer`, `process`, `global`, `setImmediate`, `clearImmediate`) remain opt-in behind `--node-globals`; core runtime APIs are also exposed via `vael:*` and `node:*` built-in modules.

## Install

```bash
# Stable releases
npm install -D @neotales/types-vaeljs
# or with Bun
bun add -d @neotales/types-vaeljs

# Prerelease builds (e.g. alpha)
npm install -D @neotales/types-vaeljs@alpha
# or with Bun
bun add -d @neotales/types-vaeljs@alpha
```

## Entry Points

### Ambient Profiles (`tsconfig.json` `"types"` / triple-slash references)

| Entry point | Runtime profile | Included declarations |
| :--- | :--- | :--- |
| `@neotales/types-vaeljs` | `vjs` (V8) | Full `vjs` globals (`Vael`, `console`, default Web/WinterCG globals) + `vael:*` + `node:*` |
| `@neotales/types-vaeljs/v8` | `vjs` (V8) | Full `vjs` globals (`Vael`, `console`, default Web/WinterCG globals) + `vael:*` + `node:*` |
| `@neotales/types-vaeljs/lite` | `vjs-lite` (QuickJS) | `vjs-lite` globals (`Vael`, `console`, default Web/WinterCG globals) + `vael:*` + `node:*` |
| `@neotales/types-vaeljs/vael` | `vjs` (V8) | `vjs` globals (`Vael`, `console`) + `vael:*` (omits `node:*` and Web globals; still declares `VaelConsole` — set `"lib": ["ESNext"]` and do not pair with `@types/node` or `bun-types`) |
| `@neotales/types-vaeljs/v8/vael` | `vjs` (V8) | Explicit `vjs` globals (`Vael`, `console`) + `vael:*` (omits `node:*` and Web globals; still declares `VaelConsole`) |
| `@neotales/types-vaeljs/lite/vael` | `vjs-lite` (QuickJS) | `vjs-lite` globals (`Vael`, `console`) + `vael:*` (omits `node:*` and Web globals; still declares `VaelConsole`) |
| `@neotales/types-vaeljs/vael/modules` | `vjs` (V8) | Ambient `vael:*` modules **only** (no `Vael`/`console` globals and no `node:*` — conflict-free alongside `@types/node`, `bun-types`, and DOM `lib`) |
| `@neotales/types-vaeljs/v8/vael/modules` | `vjs` (V8) | Explicit V8 ambient `vael:*` modules **only** |
| `@neotales/types-vaeljs/lite/vael/modules` | `vjs-lite` (QuickJS) | QuickJS (`vjs-lite`) ambient `vael:*` modules **only** |

### ESM Module & Globals Type Exports (`import type { ... }`)

Every built-in module and globals interface is also exported as an individual ESM declaration module (preserving nominal type identity with `declare module "vael:*"` / `"node:*"`):

| Entry point | Target | Description |
| :--- | :--- | :--- |
| `@neotales/types-vaeljs/globals` | `esm/v8/globals.d.ts` | Exports `VaelBuiltInModuleMap`, `VaelConsole`, `VaelGlobal` (V8, zero `node:*` imports) |
| `@neotales/types-vaeljs/v8/globals` | `esm/v8/globals.d.ts` | Explicit V8 globals type export |
| `@neotales/types-vaeljs/lite/globals` | `esm/lite/globals.d.ts` | QuickJS (`vjs-lite`) globals type export |
| `@neotales/types-vaeljs/vael/<mod>` | `esm/v8/vael/<mod>.d.ts` | V8 `vael:<mod>` ESM type re-export (e.g. `vael/exec`, `vael/fs/acl`) |
| `@neotales/types-vaeljs/node/<mod>` | `esm/v8/node/<mod>.d.ts` | V8 `node:<mod>` ESM type re-export (e.g. `node/fs/promises`) |
| `@neotales/types-vaeljs/v8/vael/<mod>` | `esm/v8/vael/<mod>.d.ts` | Explicit V8 `vael:<mod>` ESM type re-export |
| `@neotales/types-vaeljs/v8/node/<mod>` | `esm/v8/node/<mod>.d.ts` | Explicit V8 `node:<mod>` ESM type re-export |
| `@neotales/types-vaeljs/lite/vael/<mod>` | `esm/lite/vael/<mod>.d.ts` | QuickJS (`vjs-lite`) `vael:<mod>` ESM type re-export |
| `@neotales/types-vaeljs/lite/node/<mod>` | `esm/lite/node/<mod>.d.ts` | QuickJS (`vjs-lite`) `node:<mod>` ESM type re-export |
| `@neotales/types-vaeljs/{v8,lite,esm}/*.d.ts` | Raw `.d.ts` files | Direct access to individual declaration files |

## Usage in TypeScript

### ESM `import type` (building libraries & wrappers on top of VaelJS types)

ESM subpath imports (`@neotales/types-vaeljs/globals`, `@neotales/types-vaeljs/vael/*`, `@neotales/types-vaeljs/lite/vael/*`, etc.) do **not** inject ambient `console`, `Vael`, or `node:*` globals, so they compose cleanly inside DOM, Node, Bun, Vite, Astro, and library projects (such as `vaelhearth`) with zero ambient `console`/`node:*` collisions:

```ts
import type { Command, Output } from "@neotales/types-vaeljs/vael/exec";
import type { VaelGlobal, VaelConsole, VaelBuiltInModuleMap } from "@neotales/types-vaeljs/globals";
import type { FetchOptions } from "@neotales/types-vaeljs/lite/vael/fetch";
```

### `tsconfig.json` (ambient `vjs` / `vjs-lite` runtime types)

Standalone VaelJS projects using ambient globals (`"types": ["@neotales/types-vaeljs"]`, `"@neotales/types-vaeljs/lite"`, or `"@neotales/types-vaeljs/vael"`) declare `Vael`, `console` (`VaelConsole`), and `vael:*` (while `./vael`, `./v8/vael`, and `./lite/vael` omit `node:*`). Because `VaelConsole` still declares global `console`, set `"lib": ["ESNext"]` (omitting `DOM`) and do **not** pair those subpaths with `@types/node` or `bun-types`:

```json
{
  "compilerOptions": {
    "lib": ["ESNext"],
    "types": ["@neotales/types-vaeljs"]
  }
}
```

To pair ambient `vael:*` module declarations with `@types/node`, `bun-types`, or DOM `lib` without `VaelConsole` or `node:*` collisions, use `./vael/modules` (`./v8/vael/modules` or `./lite/vael/modules`), which declare **only** ambient `vael:*` modules (no `Vael`/`console` globals and no `node:*`):

```json
{
  "compilerOptions": {
    "types": ["@neotales/types-vaeljs/vael/modules", "@types/node"]
  }
}
```

### Triple-slash reference directives

For individual files or projects without `"types"` in `tsconfig.json`:

```ts
/// <reference types="@neotales/types-vaeljs/lite" />
```

Or for ambient `vael:*` modules only (safe alongside `@types/node`, `bun-types`, and DOM `lib`):

```ts
/// <reference types="@neotales/types-vaeljs/vael/modules" />
```

## Links

- Website: <https://vaeljs.com>
- Repository: <https://github.com/neotales/vaeljs>
- Issues: <https://github.com/neotales/vaeljs/issues>
