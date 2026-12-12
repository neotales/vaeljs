const sync = require("@fixture/dep/entry.js");
if (sync.value !== 42 || !sync.url.includes("/@fixture/dep/")) {
  throw Error("require did not load the resolved dependency instance");
}

let rejected;
try {
  require("@fixture/dep/async.js");
} catch (error) {
  rejected = error;
}
if (rejected?.code !== "ERR_REQUIRE_ASYNC_MODULE" ||
    !rejected.message.includes("/@fixture/dep/") ||
    !rejected.message.includes("/async-leaf.js")) {
  throw Error("missing transitive TLA diagnostic for the dependency: " + rejected);
}
if (globalThis.asyncLeafRan || globalThis.asyncEntryRan) {
  throw Error("require executed part of the rejected async graph");
}
module.exports = sync;
