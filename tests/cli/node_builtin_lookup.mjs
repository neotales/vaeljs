const lookup = (name) => Vael.getBuiltInModule(name);
const nodeProcess = lookup("node:process");
const args = nodeProcess?.argv ?? [];
const lane = args[2] ?? "N";
const names = ["node:fs", "node:assert", "node:crypto", "node:process", "node:does-not-exist"];

for (const name of names) {
    const value = lookup(name);
    console.log(`${name} ${typeof value}`);
    if (lane === "N" || name === "node:does-not-exist") {
        if (value !== undefined) throw new Error(`${name} unexpectedly available`);
    } else if (value === undefined || value !== (await import(name)).default
        || value !== nodeProcess.getBuiltinModule(name)) {
        throw new Error(`${name} lookup differs from the enabled built-in`);
    }
}
if ((typeof globalThis.process !== "undefined") !== (lane === "G")) {
    throw new Error("wrong Node globals profile");
}
