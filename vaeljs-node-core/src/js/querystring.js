    // -------------------------------------------------------------------------
    // node:querystring
    // -------------------------------------------------------------------------
    function qsEscape(str) {
        const s = typeof str === "string" ? str : String(str);
        return encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
    }

    function qsHexValue(code) {
        if (code >= 48 && code <= 57) return code - 48;
        if (code >= 65 && code <= 70) return code - 55;
        if (code >= 97 && code <= 102) return code - 87;
        return -1;
    }

    function qsDecodeMalformedPercent(s) {
        // Single-pass fallback for malformed percent sequences: decode each
        // ASCII %XX token inline instead of running a callback + exception per
        // token over the whole string.
        let out = "";
        let i = 0;
        const len = s.length;
        while (i < len) {
            const code = bootStringCharCodeAt(s, i);
            if (code === 37 && i + 2 < len) {
                const hi = qsHexValue(bootStringCharCodeAt(s, i + 1));
                const lo = qsHexValue(bootStringCharCodeAt(s, i + 2));
                if (hi >= 0 && lo >= 0) {
                    const byte = hi * 16 + lo;
                    if (byte < 0x80) {
                        out += stringFromCharCode(byte);
                    } else {
                        out += stringSlice(s, i, i + 3);
                    }
                    i += 3;
                    continue;
                }
            }
            out += stringSlice(s, i, i + 1);
            i += 1;
        }
        return out;
    }

    function qsUnescape(str) {
        const s = typeof str === "string" ? str : String(str);
        if (stringIndexOf(s, "%") === -1 && stringIndexOf(s, "+") === -1) return s;
        const withSpaces = stringIndexOf(s, "+") === -1 ? s : stringReplace(s, /\+/g, " ");
        try {
            return decodeURIComponent(withSpaces);
        } catch {
            return qsDecodeMalformedPercent(withSpaces);
        }
    }

    function qsParse(str, sep = "&", eq = "=", options) {
        const out = objectCreate(null);
        if (typeof str !== "string" || str.length === 0) return out;
        const delimiter = sep ? String(sep) : "&";
        const assignment = eq ? String(eq) : "=";
        const opts = options && typeof options === "object" ? options : {};
        const maxKeys = opts.maxKeys === undefined ? 1000 : Number(opts.maxKeys);
        const decodeFn = typeof opts.decodeURIComponent === "function" ? opts.decodeURIComponent : qsUnescape;

        const delimiterLength = delimiter.length === 0 ? 1 : delimiter.length;
        const len = str.length;
        let pos = 0;
        let partIndex = 0;
        while (pos <= len) {
            if (maxKeys > 0 && partIndex >= maxKeys) break;
            let end;
            if (delimiter.length === 0) {
                end = pos < len ? pos + 1 : len;
            } else {
                end = stringIndexOf(str, delimiter, pos);
                if (end === -1) end = len;
            }
            const part = stringSlice(str, pos, end);
            partIndex += 1;
            if (part.length !== 0) {
                const eqIdx = stringIndexOf(part, assignment, 0);
                let rawK;
                let rawV;
                if (eqIdx === -1) {
                    rawK = part;
                    rawV = "";
                } else {
                    rawK = stringSlice(part, 0, eqIdx);
                    rawV = stringSlice(part, eqIdx + assignment.length);
                }
                const k = decodeFn(rawK);
                const v = decodeFn(rawV);
                if (!hasOwn(out, k)) {
                    out[k] = v;
                } else if (arrayIsArray(out[k])) {
                    out[k].push(v);
                } else {
                    out[k] = [out[k], v];
                }
            }
            if (end >= len) break;
            pos = end + delimiterLength;
        }
        return out;
    }

    function qsPrimitive(v) {
        switch (typeof v) {
            case "string":
                return v;
            case "boolean":
                return v ? "true" : "false";
            case "number":
                return numberIsFinite(v) ? String(v) : "";
            default:
                return "";
        }
    }

    function qsStringify(obj, sep = "&", eq = "=", options) {
        if (obj === null || typeof obj !== "object") return "";
        const delimiter = sep === undefined ? "&" : String(sep);
        const assignment = eq === undefined ? "=" : String(eq);
        const opts = options && typeof options === "object" ? options : {};
        const encodeFn = typeof opts.encodeURIComponent === "function" ? opts.encodeURIComponent : qsEscape;

        const keys = objectKeys(obj);
        const pairs = [];
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const encKey = encodeFn(key);
            const val = obj[key];
            if (arrayIsArray(val)) {
                for (let j = 0; j < val.length; j++) {
                    pairs.push(`${encKey}${assignment}${encodeFn(qsPrimitive(val[j]))}`);
                }
            } else {
                pairs.push(`${encKey}${assignment}${encodeFn(qsPrimitive(val))}`);
            }
        }
        return pairs.join(delimiter);
    }

    const querystringMod = Object.freeze({
        parse: qsParse,
        stringify: qsStringify,
        escape: qsEscape,
        unescape: qsUnescape,
        decode: qsParse,
        encode: qsStringify,
    });
