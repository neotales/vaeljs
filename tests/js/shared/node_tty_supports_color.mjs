import assert from "node:assert/strict";
import process from "node:process";
import { isatty } from "node:tty";

function checkTty(expectedTty) {
    assert.equal(Object.prototype.toString.call(process), "[object process]");
    assert.equal(process[Symbol.toStringTag], "process");
    assert.equal(globalThis.Deno, undefined);
    assert.ok(Array.isArray(process.argv));

    for (const stream of [process.stdout, process.stderr]) {
        assert.equal(isatty(stream.fd), expectedTty);
        assert.equal(stream.isTTY, expectedTty);
        if (expectedTty) {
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
