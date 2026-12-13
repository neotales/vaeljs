import assert from "node:assert/strict";
import process from "node:process";
import tty, { isatty, WriteStream } from "node:tty";

function checkTty(expectedTty) {
    assert.equal(Object.prototype.toString.call(process), "[object process]");
    assert.equal(process[Symbol.toStringTag], "process");
    assert.equal(globalThis.Deno, undefined);
    assert.ok(Array.isArray(process.argv));

    delete process.env.NO_COLOR;
    delete process.env.FORCE_COLOR;
    delete process.env.COLORTERM;
    process.env.TERM = "xterm-256color";

    assert.equal(tty.WriteStream, WriteStream);
    const writer = new tty.WriteStream(1);
    assert.equal(writer.isTTY, expectedTty);
    assert.equal(writer.hasColors(), expectedTty);
    assert.equal(writer.hasColors(16), expectedTty);
    assert.equal(writer.hasColors({ FORCE_COLOR: "3" }), true);
    assert.equal(writer.hasColors(2 ** 24, { FORCE_COLOR: "3" }), true);
    assert.equal(writer.getColorDepth(), expectedTty ? 8 : 1);
    assert.throws(() => writer.hasColors(1), { code: "ERR_OUT_OF_RANGE" });
    writer.destroy();

    for (const stream of [process.stdout, process.stderr]) {
        assert.equal(isatty(stream.fd), expectedTty);
        assert.equal(stream.isTTY, expectedTty);
        if (expectedTty) {
            assert.equal(stream.getColorDepth(), writer.getColorDepth());
            assert.equal(stream.hasColors(), writer.hasColors());
            assert.equal(stream.hasColors(16), writer.hasColors(16));
            assert.equal(stream.hasColors({ FORCE_COLOR: "3" }), true);
            assert.throws(() => stream.hasColors(1), { code: "ERR_OUT_OF_RANGE" });
            assert.equal(stream.getColorDepth({ TERM: "xterm-256color" }), 8);
            assert.equal(stream.getColorDepth({ COLORTERM: "truecolor" }), 24);
            assert.equal(stream.getColorDepth({ NO_COLOR: "1" }), 1);
            assert.equal(stream.hasColors(256, { TERM: "xterm-256color" }), true);
            assert.equal(stream.hasColors(256, { NO_COLOR: "1" }), false);
            assert.equal(stream.hasColors({ TERM: "dumb" }), false);
        } else {
            assert.equal(stream.getColorDepth, undefined);
            assert.equal(stream.hasColors, undefined);
        }
    }
}
