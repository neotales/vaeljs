    // -------------------------------------------------------------------------
    // node:querystring
    //
    // Port of Node v26 `lib/querystring.js` semantics (single-pass scanners,
    // byte-oriented `unescapeBuffer`, Node-shaped option/decoder contracts),
    // adapted to boot-captured intrinsics so global/prototype tampering
    // after bootstrap cannot change parsing or serialization (NQS-01/02/04-18).
    // -------------------------------------------------------------------------

    // Bounded field / percent-expansion / output budgets (16 MiB): every
    // public entry point checks lengths before scanning or encoding.
    const QS_MAX_LENGTH = 16 * 1024 * 1024;

    function qsAssertLength(length) {
        if (length > QS_MAX_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `input exceeds maximum length of ${QS_MAX_LENGTH} bytes`,
            );
        }
    }

    function qsHexValue(code) {
        if (code >= 48 && code <= 57) return code - 48;
        if (code >= 65 && code <= 70) return code - 55;
        if (code >= 97 && code <= 102) return code - 87;
        return -1;
    }

    // Boot-captured boxed-String brand check (`bootStringValueOf`, captured
    // in node_compat.js at core bootstrap, before any user code runs), so
    // tampering with the global `String` constructor or
    // `String.prototype.valueOf` — even before this lazy module is first
    // imported — cannot forge or hide a boxed String. Never references
    // the mutable global `String` at call time.
    function qsBoxedStringValue(s) {
        if (typeof bootStringValueOf !== "function" || s === null || typeof s !== "object") return undefined;
        try {
            return bootStringValueOf(s);
        } catch {
            return undefined;
        }
    }

    // Byte length of any ArrayBufferView (TypedArray or DataView)
    // without copying it. `taTagOf` returns `undefined` for DataViews
    // (and non-TypedArrays), which routes to the DataView getter;
    // incompatible receivers throw and yield `undefined`.
    function qsViewByteLength(s) {
        try {
            return taTagOf(s) !== undefined ? taByteLengthOf(s) : dvByteLengthOf(s);
        } catch {
            return undefined;
        }
    }

    function qsUnescapeBuffer(s, decodeSpaces) {
        const type = typeof s;
        if (type === "number" || type === "boolean" || type === "bigint") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object.${formatArgTypeReceived(s)}`,
            );
        }
        if (s !== null && type === "object") {
            const boxed = qsBoxedStringValue(s);
            if (boxed !== undefined) {
                // Boxed `new String(...)`: measure the primitive value
                // boundedly before any slicing/allocation below.
                qsAssertLength(boxed.length);
                s = boxed;
            } else if (s instanceof Buffer) {
                // Length-check the raw bytes BEFORE the latin1 expansion
                // allocates a string of the same size.
                qsAssertLength(taByteLengthOf(s));
                s = bootBufferToString(s, "latin1");
            } else if (typeof bootArrayBufferIsView === "function" && bootArrayBufferIsView(s)) {
                // Length-check the view's byte length BEFORE
                // `new makeUint8Array(s)` copies it (covers TypedArrays
                // and DataViews alike without an unbounded copy).
                const viewLength = qsViewByteLength(s);
                if (viewLength !== undefined) qsAssertLength(viewLength);
                let tag;
                try {
                    tag = taTagOf(s);
                } catch {
                    tag = undefined;
                }
                if (tag === undefined && viewLength !== undefined) {
                    // DataView: `new Uint8Array(dataView)` would yield an
                    // empty array (DataViews are not array-like), so view
                    // the raw bytes over its buffer/offset instead. The
                    // length was already budgeted above.
                    return toBuffer(new makeUint8Array(dvBufferOf(s), dvByteOffsetOf(s), viewLength));
                }
                return toBuffer(new makeUint8Array(s));
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object.${formatArgTypeReceived(s)}`,
                );
            }
        }
        // `stringSlice` on null/undefined/Symbol throws a TypeError, matching
        // Node's `String.prototype.indexOf` precheck on those values.
        const str = stringSlice(s, 0);
        qsAssertLength(str.length);
        if (stringIndexOf(str, "%") === -1 && (!decodeSpaces || stringIndexOf(str, "+") === -1)) {
            const latin1 = new makeUint8Array(str.length);
            for (let i = 0; i < str.length; i += 1) {
                latin1[i] = bootStringCharCodeAt(str, i) & 0xff;
            }
            return toBuffer(latin1);
        }
        const out = new makeUint8Array(str.length);
        let index = 0;
        let outIndex = 0;
        let hasHex = false;
        const maxLength = str.length - 2;
        while (index < str.length) {
            let currentChar = bootStringCharCodeAt(str, index);
            if (currentChar === 43 /* '+' */ && decodeSpaces) {
                out[outIndex] = 32;
                outIndex += 1;
                index += 1;
                continue;
            }
            if (currentChar === 37 /* '%' */ && index < maxLength) {
                currentChar = bootStringCharCodeAt(str, (index += 1));
                const hexHigh = qsHexValue(currentChar);
                if (hexHigh < 0) {
                    out[outIndex] = 37;
                    outIndex += 1;
                    continue;
                }
                const nextChar = bootStringCharCodeAt(str, (index += 1));
                const hexLow = qsHexValue(nextChar);
                if (hexLow < 0) {
                    out[outIndex] = 37;
                    outIndex += 1;
                    index -= 1;
                } else {
                    hasHex = true;
                    currentChar = hexHigh * 16 + hexLow;
                }
            }
            out[outIndex] = currentChar;
            outIndex += 1;
            index += 1;
        }
        return toBuffer(hasHex ? typedArraySubarray(out, 0, outIndex) : out);
    }

    function qsUnescape(s, decodeSpaces) {
        // Length-check at entry, before `decodeURIComponent` (or its
        // coercion of a Buffer) can expand or copy an oversized input.
        // Covers EVERY input type that could be copied/coerced:
        // primitive strings, Buffers, non-Buffer ArrayBufferViews
        // (TypedArray / DataView), and boxed `new String(...)` — so
        // e.g. `qs.unescape(new Uint8Array(20_000_000))` and
        // `qs.unescape(new String("a".repeat(20_000_000)))` reject
        // immediately with `ERR_OUT_OF_RANGE` instead of materializing
        // a huge coerced string. Other inputs keep the existing
        // fallback behavior (type errors for numbers/Symbols, etc.).
        if (typeof s === "string") {
            qsAssertLength(s.length);
        } else if (s !== null && typeof s === "object") {
            const boxed = qsBoxedStringValue(s);
            if (boxed !== undefined) {
                qsAssertLength(boxed.length);
            } else if (s instanceof Buffer) {
                qsAssertLength(taByteLengthOf(s));
            } else if (typeof bootArrayBufferIsView === "function" && bootArrayBufferIsView(s)) {
                const viewLength = qsViewByteLength(s);
                if (viewLength !== undefined) qsAssertLength(viewLength);
            }
        }
        try {
            return bootDecodeURIComponent(s);
        } catch {
            return bootBufferToString(qsUnescapeBuffer(s, decodeSpaces));
        }
    }

    function qsEscape(str) {
        let s;
        if (typeof str === "string") {
            s = str;
        } else if (typeof str === "object") {
            s = stringCoerce(str);
        } else {
            // Symbol throws here, matching Node's `str += ''`.
            s = str + "";
        }
        qsAssertLength(s.length);
        let encoded;
        try {
            encoded = bootEncodeURIComponent(s);
        } catch {
            const err = new bootURIError("URI malformed");
            defineDataProp(err, "code", "ERR_INVALID_URI");
            throw err;
        }
        qsAssertLength(encoded.length);
        return encoded;
    }

    function qsStringifyPrimitive(v) {
        switch (typeof v) {
            case "string":
                return v;
            case "number":
                return numberIsFinite(v) ? stringCoerce(v) : "";
            case "bigint":
                return stringCoerce(v);
            case "boolean":
                return v ? "true" : "false";
            default:
                return "";
        }
    }

    function qsEncodeStringified(v, encode) {
        if (typeof v === "string") return v.length > 0 ? encode(v) : "";
        if (typeof v === "number" && numberIsFinite(v)) {
            // Numbers >= 1e21 use exponent notation containing '+', which
            // must be percent-encoded.
            return v < 1e21 && v > -1e21 ? stringCoerce(v) : encode(stringCoerce(v));
        }
        if (typeof v === "bigint") return stringCoerce(v);
        if (typeof v === "boolean") return v ? "true" : "false";
        return "";
    }

    function qsEncodeStringifiedCustom(v, encode) {
        return encode(qsStringifyPrimitive(v));
    }

    function qsStringify(obj, sep, eq, options) {
        sep ||= "&";
        eq ||= "=";

        let encode = querystringMod.escape;
        // Own property, read exactly once: prototype pollution and
        // TOCTOU getters cannot change the encoder mid-stringify.
        const optEncode = options ? ownOpt(options, "encodeURIComponent") : undefined;
        if (typeof optEncode === "function") {
            encode = optEncode;
        }
        const convert = encode === qsEscape ? qsEncodeStringified : qsEncodeStringifiedCustom;

        if (obj !== null && typeof obj === "object") {
            const keys = objectKeys(obj);
            let fields = "";
            for (let i = 0; i < keys.length; i += 1) {
                const k = keys[i];
                const v = obj[k];
                let ks = convert(k, encode);
                ks += eq;
                if (arrayIsArray(v)) {
                    const vlen = v.length;
                    if (vlen === 0) continue;
                    if (fields) fields += sep;
                    for (let j = 0; j < vlen; ++j) {
                        if (j) fields += sep;
                        fields += ks;
                        fields += convert(v[j], encode);
                        qsAssertLength(fields.length);
                    }
                } else {
                    if (fields) fields += sep;
                    fields += ks;
                    fields += convert(v, encode);
                    qsAssertLength(fields.length);
                }
            }
            return fields;
        }
        return "";
    }

    function qsCharCodes(str) {
        if (str.length === 0) return [];
        if (str.length === 1) return [bootStringCharCodeAt(str, 0)];
        const ret = [];
        for (let i = 0; i < str.length; ++i) {
            defineDataProp(ret, ret.length, bootStringCharCodeAt(str, i));
        }
        return ret;
    }

    const qsDefSepCodes = [38]; // &
    const qsDefEqCodes = [61]; // =

    function qsDecodeStr(s, decoder) {
        try {
            return decoder(s);
        } catch {
            return querystringMod.unescape(s, true);
        }
    }

    function qsAddKeyVal(obj, key, value, keyEncoded, valEncoded, decode) {
        if (key.length > 0 && keyEncoded) key = qsDecodeStr(key, decode);
        if (value.length > 0 && valEncoded) value = qsDecodeStr(value, decode);

        if (obj[key] === undefined) {
            defineDataProp(obj, key, value);
        } else {
            const curValue = obj[key];
            if (arrayIsArray(curValue)) {
                defineDataProp(curValue, curValue.length, value);
            } else {
                defineDataProp(obj, key, [curValue, value]);
            }
        }
    }

    // Default '&' / '=' / unescape fast path: single-character scanner with
    // a decrementing pair budget, so bounded `maxKeys` never materializes
    // the whole input (NQS-05/07).
    function qsParseAmpEq(qs, obj) {
        let pairs = 1000;
        let lastPos = 0;
        let eqPos = -1;
        let key = "";
        let value = "";
        let keyEncoded = false;
        let valEncoded = false;
        let encodeCheck = 0;
        const plusChar = " ";
        const len = qs.length;

        for (let i = 0; i < len; ++i) {
            const code = bootStringCharCodeAt(qs, i);

            if (code === 38) { // '&'
                const end = i;
                if (eqPos === -1) {
                    if (lastPos < end) {
                        key += stringSlice(qs, lastPos, end);
                    } else if (key.length === 0) {
                        if ((pairs -= 1) === 0) return obj;
                        lastPos = i + 1;
                        encodeCheck = 0;
                        continue;
                    }
                } else if (lastPos < end) {
                    value += stringSlice(qs, lastPos, end);
                }

                qsAddKeyVal(obj, key, value, keyEncoded, valEncoded, qsUnescape);

                if ((pairs -= 1) === 0) return obj;
                keyEncoded = false;
                valEncoded = false;
                key = "";
                value = "";
                encodeCheck = 0;
                lastPos = i + 1;
                eqPos = -1;
                continue;
            }

            if (eqPos === -1) {
                if (code === 61) { // '='
                    if (lastPos < i) key += stringSlice(qs, lastPos, i);
                    encodeCheck = 0;
                    lastPos = i + 1;
                    eqPos = i;
                    continue;
                }
                if (!keyEncoded) {
                    if (code === 37) {
                        encodeCheck = 1;
                    } else if (encodeCheck > 0) {
                        if (qsHexValue(code) >= 0) {
                            if ((encodeCheck += 1) === 3) keyEncoded = true;
                        } else {
                            encodeCheck = 0;
                        }
                    }
                }
                if (code === 43) {
                    if (lastPos < i) key += stringSlice(qs, lastPos, i);
                    key += plusChar;
                    lastPos = i + 1;
                }
                continue;
            }

            if (code === 43) {
                if (lastPos < i) value += stringSlice(qs, lastPos, i);
                value += plusChar;
                lastPos = i + 1;
            } else if (!valEncoded) {
                if (code === 37) {
                    encodeCheck = 1;
                } else if (encodeCheck > 0) {
                    if (qsHexValue(code) >= 0) {
                        if ((encodeCheck += 1) === 3) valEncoded = true;
                    } else {
                        encodeCheck = 0;
                    }
                }
            }
        }

        if (lastPos < len) {
            if (eqPos === -1) key += stringSlice(qs, lastPos);
            else value += stringSlice(qs, lastPos);
        } else if (eqPos === -1 && key.length === 0) {
            return obj;
        }

        qsAddKeyVal(obj, key, value, keyEncoded, valEncoded, qsUnescape);
        return obj;
    }

    function qsParse(str, sep, eq, options) {
        const obj = objectCreate(null);

        if (typeof str !== "string" || str.length === 0) {
            return obj;
        }
        qsAssertLength(str.length);

        // Own properties, each read exactly once: values inherited from
        // a polluted `Object.prototype` are ignored, and a getter that
        // changes its answer between reads cannot steer the parse.
        const optMaxKeys = options ? ownOpt(options, "maxKeys") : undefined;
        const optDecodeURIComponent = options ? ownOpt(options, "decodeURIComponent") : undefined;

        if ((sep === undefined || sep === "&")
            && (eq === undefined || eq === "=")
            && querystringMod.unescape === qsUnescape
            && optMaxKeys === undefined && optDecodeURIComponent === undefined) {
            return qsParseAmpEq(str, obj);
        }

        const sepCodes = !sep ? qsDefSepCodes : qsCharCodes(stringCoerce(sep));
        const eqCodes = !eq ? qsDefEqCodes : qsCharCodes(stringCoerce(eq));
        const sepLen = sepCodes.length;
        const eqLen = eqCodes.length;

        let pairs = 1000;
        if (typeof optMaxKeys === "number") {
            pairs = optMaxKeys > 0 ? optMaxKeys : -1;
        }

        let decode = querystringMod.unescape;
        if (typeof optDecodeURIComponent === "function") {
            decode = optDecodeURIComponent;
        }
        const customDecode = decode !== qsUnescape;

        let lastPos = 0;
        let sepIdx = 0;
        let eqIdx = 0;
        let key = "";
        let value = "";
        let keyEncoded = customDecode;
        let valEncoded = customDecode;
        const plusChar = customDecode ? "%20" : " ";
        let encodeCheck = 0;
        for (let i = 0; i < str.length; ++i) {
            const code = bootStringCharCodeAt(str, i);

            if (code === sepCodes[sepIdx]) {
                if ((sepIdx += 1) === sepLen) {
                    const end = i - sepIdx + 1;
                    if (eqIdx < eqLen) {
                        if (lastPos < end) {
                            key += stringSlice(str, lastPos, end);
                        } else if (key.length === 0) {
                            if ((pairs -= 1) === 0) return obj;
                            lastPos = i + 1;
                            sepIdx = 0;
                            eqIdx = 0;
                            continue;
                        }
                    } else if (lastPos < end) {
                        value += stringSlice(str, lastPos, end);
                    }

                    qsAddKeyVal(obj, key, value, keyEncoded, valEncoded, decode);

                    if ((pairs -= 1) === 0) return obj;
                    keyEncoded = customDecode;
                    valEncoded = customDecode;
                    key = "";
                    value = "";
                    encodeCheck = 0;
                    lastPos = i + 1;
                    sepIdx = 0;
                    eqIdx = 0;
                }
            } else {
                sepIdx = 0;
                if (eqIdx < eqLen) {
                    if (code === eqCodes[eqIdx]) {
                        if ((eqIdx += 1) === eqLen) {
                            const end = i - eqIdx + 1;
                            if (lastPos < end) key += stringSlice(str, lastPos, end);
                            encodeCheck = 0;
                            lastPos = i + 1;
                        }
                        continue;
                    }
                    eqIdx = 0;
                    if (!keyEncoded) {
                        if (code === 37) {
                            encodeCheck = 1;
                            continue;
                        } else if (encodeCheck > 0) {
                            if (qsHexValue(code) >= 0) {
                                if ((encodeCheck += 1) === 3) keyEncoded = true;
                                continue;
                            }
                            encodeCheck = 0;
                        }
                    }
                    if (code === 43) {
                        if (lastPos < i) key += stringSlice(str, lastPos, i);
                        key += plusChar;
                        lastPos = i + 1;
                    }
                    continue;
                }
                if (code === 43) {
                    if (lastPos < i) value += stringSlice(str, lastPos, i);
                    value += plusChar;
                    lastPos = i + 1;
                } else if (!valEncoded) {
                    if (code === 37) {
                        encodeCheck = 1;
                    } else if (encodeCheck > 0) {
                        if (qsHexValue(code) >= 0) {
                            if ((encodeCheck += 1) === 3) valEncoded = true;
                        } else {
                            encodeCheck = 0;
                        }
                    }
                }
            }
        }

        if (lastPos < str.length) {
            if (eqIdx < eqLen) {
                key += stringSlice(str, lastPos);
            } else if (sepIdx < sepLen) {
                value += stringSlice(str, lastPos);
            }
        } else if (eqIdx === 0 && key.length === 0) {
            return obj;
        }

        qsAddKeyVal(obj, key, value, keyEncoded, valEncoded, decode);
        return obj;
    }

    // Node's exports object is deliberately mutable: replacing
    // `querystring.unescape` / `.escape` changes the default codec used by
    // `parse` / `stringify` (NQS-13).
    const querystringMod = {
        unescapeBuffer: qsUnescapeBuffer,
        unescape: qsUnescape,
        escape: qsEscape,
        stringify: qsStringify,
        encode: qsStringify,
        parse: qsParse,
        decode: qsParse,
    };
