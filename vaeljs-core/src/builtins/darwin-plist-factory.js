// The portable `vael:darwin/plist` built-in module factory, evaluated
// inside `vael.js` only when the `vael-darwin-plist` Cargo feature is
// enabled without the full `vael-darwin` host bindings (DARWIN-19). In
// full builds the `darwin.js` factory provides the same `plist` module
// object. Intrinsics are bootstrap-injected by the lazy-factory
// wrapper; never shadow them with mutable `Object.*` reads.
function createVaelDarwinPlist(deps) {
    "use strict";

    const ops = deps.ops;

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function freezeNullMod(entries) {
        const mod = objectCreate(null);
        for (let i = 0; i < entries.length; i += 1) {
            const pair = entries[i];
            defineOwn(mod, pair[0], pair[1], true, false);
        }
        return freeze(mod);
    }

    function throwOutcome(outcome) {
        let error;
        if (outcome.name === "TypeError") {
            error = new makeTypeError(outcome.message);
        } else if (outcome.name === "RangeError") {
            error = new makeRangeError(outcome.message);
        } else {
            error = new makeError(outcome.message);
        }
        if (hasOwn(outcome, "code") && outcome.code !== undefined) {
            defineOwn(error, "code", outcome.code, true, true);
        }
        throw error;
    }

    function unwrap(outcome) {
        if (!outcome.ok) {
            throwOutcome(outcome);
        }
        return outcome.value;
    }

    function avail(op) {
        return function isAvailable() {
            if (arguments.length !== 0) {
                throw new makeTypeError("isAvailable takes no arguments");
            }
            return op();
        };
    }

    function sync1(op, name) {
        return function (a) {
            if (arguments.length !== 1) {
                throw new makeTypeError(name + " takes 1 argument");
            }
            return unwrap(op(a));
        };
    }

    function async1(op, name) {
        return async function (a) {
            if (arguments.length !== 1) {
                throw new makeTypeError(name + " takes 1 argument");
            }
            return unwrap(await op(a));
        };
    }

    function sync2(op, name) {
        return function (a, b) {
            if (arguments.length !== 2) {
                throw new makeTypeError(name + " takes 2 arguments");
            }
            return unwrap(op(a, b));
        };
    }

    function async2(op, name) {
        return async function (a, b) {
            if (arguments.length !== 2) {
                throw new makeTypeError(name + " takes 2 arguments");
            }
            return unwrap(await op(a, b));
        };
    }

    const plistMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_darwin_plist_is_available)],
        ["parse", sync1(ops.op_vael_darwin_plist_parse, "parse")],
        ["parseXml", sync1(ops.op_vael_darwin_plist_parse_xml, "parseXml")],
        ["parseBinary", sync1(ops.op_vael_darwin_plist_parse_binary, "parseBinary")],
        ["stringifyXml", sync1(ops.op_vael_darwin_plist_stringify_xml, "stringifyXml")],
        ["encodeBinary", sync1(ops.op_vael_darwin_plist_encode_binary, "encodeBinary")],
        ["readFile", async1(ops.op_vael_darwin_plist_read_file, "readFile")],
        ["readFileSync", sync1(ops.op_vael_darwin_plist_read_file_sync, "readFileSync")],
        ["writeXmlFile", async2(ops.op_vael_darwin_plist_write_xml_file, "writeXmlFile")],
        ["writeXmlFileSync", sync2(ops.op_vael_darwin_plist_write_xml_file_sync, "writeXmlFileSync")],
        ["writeBinaryFile", async2(ops.op_vael_darwin_plist_write_binary_file, "writeBinaryFile")],
        ["writeBinaryFileSync", sync2(ops.op_vael_darwin_plist_write_binary_file_sync, "writeBinaryFileSync")],
    ]);

    return freezeNullMod([["plist", plistMod]]);
}
