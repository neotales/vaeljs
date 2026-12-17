import * as streams from "vael:stdio";
import { MAX_BYTES, stdin, stdout, stderr, Readable, Writable } from "vael:stdio";

function check(condition, message) {
    if (!condition) throw new Error(message);
}

function expect(code, call, message) {
    try {
        call();
    } catch (error) {
        if (code === TypeError ? error instanceof TypeError
            : error.name === "StdioError" && error.code === code) {
            if (message !== undefined) check(error.message === message, `unexpected message: ${error.message}`);
            return;
        }
        throw new Error(`unexpected ${error.name}: ${error.code}`, { cause: error });
    }
    throw new Error(`expected ${code}`);
}

const registry = Vael.getBuiltInModule("vael:stdio");
const dynamic = await import("vael:stdio");
check(Object.isFrozen(registry), "registry frozen");
check(Vael.getBuiltInModulesList().includes("vael:stdio"), "listed");
const names = "MAX_BYTES,Readable,StdioError,Writable,stderr,stdin,stdout";
check(Object.keys(streams).sort().join(",") === names, "module exports");
check(Object.keys(registry).sort().join(",") === names, "registry exports");
for (const name of Object.keys(streams)) {
    check(streams[name] === registry[name] && streams[name] === dynamic[name], `identity ${name}`);
}
check(MAX_BYTES === 8388608, "byte limit");
check(!stdin.closed && !("remaining" in stdin), "not a snapshot");
expect(TypeError, () => stdin.readSync("x"), "readSync target must be an attached, nonempty Uint8Array");
expect(TypeError, () => stdin.readSync());
expect(TypeError, () => stdin.readSync(new Uint8Array(1), 0));
expect(TypeError, () => stdin.readSync(new Proxy(new Uint8Array(1), {})));
expect(TypeError, () => stdin.readSync(new Int8Array(1)));
expect(TypeError, () => stdin.readSync.call({}, new Uint8Array(1)));
expect(TypeError, () => new stdin.constructor());
expect("VAEL_STDIO_ARGUMENT", () => stdin.readSync(new Uint8Array(0)));
expect("VAEL_STDIO_LIMIT", () => stdin.readSync(new Uint8Array(MAX_BYTES + 1)));
const detached = new Uint8Array(1);
detached.buffer.transfer();
expect("VAEL_STDIO_DETACHED", () => stdin.readSync(detached));

// Public prototype hooks must not see any private snapshots or scratch bytes.
Object.defineProperty(Uint8Array, Symbol.species, {
    get() { throw new Error("unexpected species"); },
});
const bytes = new Uint8Array([10, 20, 30]);
const reader = new Readable(bytes);
bytes[0] = 0;
const copy = new Uint8Array(3);
check(reader.readSync(copy) === 3 && copy[0] === 10 && reader.remaining === 0, "snapshot");
reader.close();
const writer = new Writable();
expect(TypeError, () => writer.writeSync(0), "argument must be an attached Uint8Array or a string");
check(writer.writeSync(copy) === 3 && writer.writeSync("é") === 2, "memory write");
writer.end();
const saved = writer.toUint8Array();
saved[0] = 0;
check(writer.toUint8Array().join(",") === "10,20,30,195,169", "memory ownership");
expect("VAEL_STDIO_ENDED", () => writer.writeSync(""));
writer.close();
expect("VAEL_STDIO_CLOSED", () => writer.toUint8Array());

const data = new Uint8Array([99, 88, 88, 77]);
for (const stream of [stdout, stderr]) {
    check(Object.isFrozen(stream), `${stream.kind} instance frozen`);
    expect(TypeError, () => { stream.writeSync = () => 0; });
}
expect(TypeError, () => { Writable.prototype.writeSync = () => 0; });
const target = new Uint8Array(data.buffer, 1, 2);
const counts = [];
while (true) {
    data[1] = data[2] = 88;
    const count = stdin.readSync(target);
    counts.push(count);
    check(data[0] === 99 && data[3] === 77, "out-of-view bytes touched");
    for (let i = count; i < target.length; ++i) check(target[i] === 88, "read tail touched");
    if (count === 0) break;
    check(stdout.writeSync(new Uint8Array(data.buffer, 1, count)) === count, "stdout write count");
}
check(stderr.writeSync("é") === 2, "stderr UTF-8 count");
stdout.end();
check(registry.stdout.ended && !registry.stdout.closed, "end visible across import paths");
expect("VAEL_STDIO_ENDED", () => stdout.writeSync(""));
stderr.close();
check(dynamic.stderr.closed && dynamic.stderr.ended, "close visible across import paths");
expect("VAEL_STDIO_CLOSED", () => stderr.writeSync(""));
expect(TypeError, () => stdin.close(0));
stdin.close();
dynamic.stdin.close();
check(registry.stdin.closed, "close visible across import paths");
expect("VAEL_STDIO_CLOSED", () => stdin.readSync(target));
