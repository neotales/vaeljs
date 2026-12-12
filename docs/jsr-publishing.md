# Publish a JSR package that supports VaelJS

`deno publish` rejects static imports such as `import { platform } from "vael:os"`
with `invalid-external-import`. For packages such as `@neotales/*` that publish to
JSR and support multiple runtimes, look up optional Vael modules at runtime with
`Vael.getBuiltInModule("vael:…")`. Guard both `Vael` and the method so the
package still loads outside VaelJS. Do not put a static `vael:` import in the
published dependency graph.

Use the same lookup for optional Node built-ins in VaelJS:
`globalThis.Vael?.getBuiltInModule?.("node:fs")` works in both native engines
with Node compatibility enabled, even without `--node-globals`. A missing,
disabled, or unknown module returns `undefined`. `--no-node-compat` disables
all `node:*` lookups. If Node compatibility is required rather than optional,
use a normal `node:*` import. On hosts with a `process` global,
`process.getBuiltinModule` is another optional lookup.

## Copy-paste TypeScript example

This example reports the platform when available and returns `undefined`
instead of guessing on an unsupported runtime. It uses `"windows"` for Windows
on all hosts, including those where `node:os` returns `"win32"`. The small
structural types keep the package independent of VaelJS and Node ambient
declarations.

```ts
type VaelOs = { platform: string };
type NodeOs = { platform(): string };
type RuntimeGlobals = {
  Vael?: { getBuiltInModule?(name: string): unknown };
  process?: { getBuiltinModule?(name: string): unknown };
};

export function runtimePlatform(): string | undefined {
  const host = globalThis as typeof globalThis & RuntimeGlobals;
  const os = host.Vael?.getBuiltInModule?.("vael:os") as VaelOs | undefined;
  if (typeof os?.platform === "string") return os.platform;

  const nodeOs = (host.Vael?.getBuiltInModule?.("node:os") ??
    host.process?.getBuiltinModule?.("node:os")) as NodeOs | undefined;
  const platform = typeof nodeOs?.platform === "function" ? nodeOs.platform() : undefined;
  return platform === "win32" ? "windows" : platform;
}
```

Run `deno publish --dry-run` from the package root before publishing.
