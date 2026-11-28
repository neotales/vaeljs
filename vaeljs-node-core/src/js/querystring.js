    // -------------------------------------------------------------------------
    // node:querystring
    // -------------------------------------------------------------------------
    function qsEscape(str) {
        const s = typeof str === "string" ? str : String(str);
        return encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
    }

    function qsUnescape(str) {
        const s = typeof str === "string" ? str : String(str);
        const withSpaces = s.replace(/\+/g, " ");
        try {
            return decodeURIComponent(withSpaces);
        } catch {
            // Fallback byte-safe replacement on malformed percent sequences.
            return withSpaces.replace(/%[0-9A-Fa-f]{2}/g, (m) => {
                try {
                    return decodeURIComponent(m);
                } catch {
                    return m;
                }
            });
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

        const parts = str.split(delimiter);
        const limit = maxKeys > 0 ? Math.min(parts.length, maxKeys) : parts.length;
        for (let i = 0; i < limit; i++) {
            const part = parts[i];
            if (part.length === 0) continue;
            const eqIdx = part.indexOf(assignment);
            let rawK;
            let rawV;
            if (eqIdx === -1) {
                rawK = part;
                rawV = "";
            } else {
                rawK = part.slice(0, eqIdx);
                rawV = part.slice(eqIdx + assignment.length);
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
