import data from "npm:json-root@1.0.0";
import required from "npm:json-root@1.0.0/check";
import typed from "npm:json-root@1.0.0/index.json" with { type: "json" };
import fallback from "npm:json-fallback@1.0.0";
import main from "npm:json-main@1.0.0";
import typedRoot from "npm:json-root@1.0.0" with { type: "json" };

if (data !== required || typed.answer !== 42 || fallback.answer !== 42 ||
    main.answer !== 42 || typedRoot.answer !== 42) {
    throw new Error("JSON root exports or CommonJS cache identity differ");
}
if (!Object.hasOwn(data, "__proto__") || Object.getPrototypeOf(data) !== Object.prototype) {
    throw new Error("JSON root must be parsed, not emitted as an object literal");
}
for (const load of [
    () => import("npm:json-root@1.0.0/index.json"),
    () => import("npm:json-root@1.0.0/relative"),
    () => import("npm:json-esm@1.0.0"),
]) {
    try {
        await load();
        throw new Error("plain JSON import was accepted");
    } catch (error) {
        if (!String(error).includes('type: "json"')) throw error;
    }
}
