import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { isContext, runInContext } from "node:vm";

const dom = new JSDOM("<p>hello</p>", { runScripts: "outside-only" });
const { window } = dom;
try {
    const context = dom.getInternalVMContext();
    assert.ok(isContext(context));
    assert.equal(window.eval("window"), window);
    assert.equal(runInContext("window", context), window);
    assert.equal(runInContext("document.querySelector('p').textContent", context), "hello");
    assert.notEqual(window.Array, Array);
    assert.equal(window.eval("[]") instanceof window.Array, true);
    console.log("jsdom outside-only Window and Array identities verified");
} finally {
    window.close();
}
