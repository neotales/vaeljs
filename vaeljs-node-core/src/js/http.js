    // -------------------------------------------------------------------------
    // node:http
    // -------------------------------------------------------------------------
    let httpMod = null;
    let attachHttpConnection = null;
    // Boot-captured WeakSet/Set intrinsics (captured before guest code runs):
    // a polluted `WeakSet.prototype.has/add` or `Set.prototype.values`
    // iterator can never forge upgrade ownership or hide live sockets
    // from closeAllConnections().
    const httpTopBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
    const httpTopWeakSetCtor = httpTopBootProtos && typeof httpTopBootProtos.NativeWeakSet === "function"
        ? httpTopBootProtos.NativeWeakSet
        : WeakSet;
    const httpTopWeakMapCtor = httpTopBootProtos && typeof httpTopBootProtos.NativeWeakMap === "function"
        ? httpTopBootProtos.NativeWeakMap
        : WeakMap;
    const httpTopWeakSetHas = httpTopBootProtos && typeof httpTopBootProtos.weakSetHasBound === "function"
        ? httpTopBootProtos.weakSetHasBound
        : fnCallBind(WeakSet.prototype.has);
    const httpTopWeakSetAdd = httpTopBootProtos && typeof httpTopBootProtos.weakSetAddBound === "function"
        ? httpTopBootProtos.weakSetAddBound
        : fnCallBind(WeakSet.prototype.add);
    const httpTopSetValues = httpTopBootProtos && typeof httpTopBootProtos.setValuesIntrinsic === "function"
        ? httpTopBootProtos.setValuesIntrinsic
        : fnCallBind(Set.prototype.values);
    const httpTopSetIterNext = httpTopBootProtos && typeof httpTopBootProtos.setIterProtoNext === "function"
        ? httpTopBootProtos.setIterProtoNext
        : null;
    const httpUpgradedSockets = new httpTopWeakSetCtor();
    // Internal transport brand for Agent/HttpsAgent. A mutable public
    // `agent.protocol` label can never turn an HTTP agent into TLS or back.
    const httpAgentTransports = new httpTopWeakMapCtor();

    function httpTopSetForEach(set, fn) {
        if (!set) return;
        if (httpTopSetIterNext !== null) {
            const iter = httpTopSetValues(set);
            for (;;) {
                const step = httpTopSetIterNext(iter);
                if (step.done) break;
                fn(step.value);
            }
            return;
        }
        const iter = httpTopSetValues(set);
        for (;;) {
            const step = iter.next();
            if (step.done) break;
            fn(step.value);
        }
    }

    function closeAllHttpConnections(server) {
        // The transport still accounts for upgraded sockets until they close,
        // but only the upgrade owner may close them.
        httpTopSetForEach(server._connections, (socket) => {
            if (!httpTopWeakSetHas(httpUpgradedSockets, socket)) socket.destroy();
        });
    }

    function closeIdleHttpConnections(server) {
        httpTopSetForEach(server._connections, (socket) => {
            if (socket._httpIdle && !httpTopWeakSetHas(httpUpgradedSockets, socket)) socket.destroy();
        });
    }

    if (typeof host.netTcpConnect === "function" && netMod !== null) {
        const HTTP_MAX_HEADER_SIZE = 16384;
        const HTTP_COALESCE_MAX_BYTES = 64 * 1024;
        const HTTP_MAX_CHUNK_BYTES = 64 * 1024 * 1024;
        const HTTP_MAX_PENDING_PIPELINE_BYTES = 1024 * 1024;
        const HTTP_MAX_PENDING_PIPELINE_CHUNKS = 256;
        // Security-relevant framing/header validators are hand-rolled
        // charCode parsers over boot-captured intrinsics (R2-H1/H3): no
        // live `RegExp.prototype.test`/`exec`, `Math.floor`, `Number`,
        // `String.prototype.charCodeAt`, or `Symbol.match` lookup can
        // disable CRLF, header-name, path, Content-Length,
        // Transfer-Encoding, or chunk-size validation.
        const httpBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
        const httpStringSplit = httpBootProtos && typeof httpBootProtos.stringSplitIntrinsic === "function"
            ? httpBootProtos.stringSplitIntrinsic
            : null;
        const httpArrayJoin = httpBootProtos && typeof httpBootProtos.arrayJoinIntrinsic === "function"
            ? httpBootProtos.arrayJoinIntrinsic
            : null;
        const httpNumberCoerce = typeof numberCoerce === "function" ? numberCoerce : Number;
        const httpMapGet = httpBootProtos && typeof httpBootProtos.mapGetIntrinsic === "function"
            ? httpBootProtos.mapGetIntrinsic
            : fnCallBind(Map.prototype.get);
        const httpMapSet = httpBootProtos && typeof httpBootProtos.mapSetIntrinsic === "function"
            ? httpBootProtos.mapSetIntrinsic
            : fnCallBind(Map.prototype.set);
        const httpMapHas = httpBootProtos && typeof httpBootProtos.mapHasIntrinsic === "function"
            ? httpBootProtos.mapHasIntrinsic
            : fnCallBind(Map.prototype.has);
        const httpMapDelete = httpBootProtos && typeof httpBootProtos.mapDeleteIntrinsic === "function"
            ? httpBootProtos.mapDeleteIntrinsic
            : fnCallBind(Map.prototype.delete);
        const httpMapEntries = httpBootProtos && typeof httpBootProtos.mapEntriesIntrinsic === "function"
            ? httpBootProtos.mapEntriesIntrinsic
            : fnCallBind(Map.prototype.entries);
        const httpMapValues = httpBootProtos && typeof httpBootProtos.mapValuesIntrinsic === "function"
            ? httpBootProtos.mapValuesIntrinsic
            : fnCallBind(Map.prototype.values);
        const httpMapSizeGet = httpBootProtos && typeof httpBootProtos.mapSizeGet === "function"
            ? httpBootProtos.mapSizeGet
            : null;
        const httpMapIterNext = httpBootProtos && typeof httpBootProtos.mapIterProtoNext === "function"
            ? httpBootProtos.mapIterProtoNext
            : null;
        const httpArraySliceIntrinsic = httpBootProtos && typeof httpBootProtos.arraySliceIntrinsic === "function"
            ? httpBootProtos.arraySliceIntrinsic
            : fnCallBind(Array.prototype.slice);
        const httpWeakSetCtor = httpBootProtos && typeof httpBootProtos.NativeWeakSet === "function"
            ? httpBootProtos.NativeWeakSet
            : WeakSet;
        const httpWeakSetHas = httpBootProtos && typeof httpBootProtos.weakSetHasBound === "function"
            ? httpBootProtos.weakSetHasBound
            : fnCallBind(WeakSet.prototype.has);
        const httpWeakSetAdd = httpBootProtos && typeof httpBootProtos.weakSetAddBound === "function"
            ? httpBootProtos.weakSetAddBound
            : fnCallBind(WeakSet.prototype.add);
        const httpWeakSetDelete = httpBootProtos && typeof httpBootProtos.weakSetDeleteBound === "function"
            ? httpBootProtos.weakSetDeleteBound
            : fnCallBind(WeakSet.prototype.delete);
        const httpWeakMapDelete = httpBootProtos && typeof httpBootProtos.weakMapDelete === "function"
            ? fnCallBind(httpBootProtos.weakMapDelete)
            : fnCallBind(WeakMap.prototype.delete);
        const httpSetValuesIntrinsic = httpBootProtos && typeof httpBootProtos.setValuesIntrinsic === "function"
            ? httpBootProtos.setValuesIntrinsic
            : fnCallBind(Set.prototype.values);
        const httpSetIterNext = httpBootProtos && typeof httpBootProtos.setIterProtoNext === "function"
            ? httpBootProtos.setIterProtoNext
            : null;
        // Boot-captured free-list removal: live `.shift()`/`.pop()` can
        // be poisoned on Array.prototype (or via a species trick), so
        // FIFO takes the front and LIFO takes the back exclusively
        // through these captured intrinsics.
        const httpArrayShiftIntrinsic = httpBootProtos && typeof httpBootProtos.arrayShiftIntrinsic === "function"
            ? httpBootProtos.arrayShiftIntrinsic
            : fnCallBind(Array.prototype.shift);
        const httpArrayPopIntrinsic = httpBootProtos && typeof httpBootProtos.arrayPop === "function"
            ? httpBootProtos.arrayPop
            : fnCallBind(Array.prototype.pop);

        function httpMapSize(map) {
            if (httpMapSizeGet !== null) {
                try { return httpMapSizeGet(map); } catch { /* fall through */ }
            }
            return map.size;
        }

        function httpMapEntryList(map) {
            const out = [];
            const iter = httpMapEntries(map);
            if (httpMapIterNext !== null) {
                for (;;) {
                    const step = httpMapIterNext(iter);
                    if (step.done) break;
                    out.push(step.value);
                }
            } else {
                for (;;) {
                    const step = iter.next();
                    if (step.done) break;
                    out.push(step.value);
                }
            }
            return out;
        }

        function httpMapValueList(map) {
            const out = [];
            const iter = httpMapValues(map);
            if (httpMapIterNext !== null) {
                for (;;) {
                    const step = httpMapIterNext(iter);
                    if (step.done) break;
                    out.push(step.value);
                }
            } else {
                for (;;) {
                    const step = iter.next();
                    if (step.done) break;
                    out.push(step.value);
                }
            }
            return out;
        }

        function httpSetForEach(set, fn) {
            if (!set) return;
            const iter = httpSetValuesIntrinsic(set);
            if (httpSetIterNext !== null) {
                for (;;) {
                    const step = httpSetIterNext(iter);
                    if (step.done) break;
                    fn(step.value);
                }
            } else {
                for (;;) {
                    const step = iter.next();
                    if (step.done) break;
                    fn(step.value);
                }
            }
        }

        function httpIsTcharCode(code) {
            return (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122)
                || code === 33 || code === 35 || code === 36 || code === 37 || code === 38 || code === 39
                || code === 42 || code === 43 || code === 45 || code === 46 || code === 94 || code === 95
                || code === 96 || code === 124 || code === 126;
        }

        function httpIsToken(str) {
            if (typeof str !== "string" || str.length === 0) return false;
            for (let i = 0; i < str.length; i++) {
                if (!httpIsTcharCode(bootStringCharCodeAt(str, i))) return false;
            }
            return true;
        }

        function httpHeaderValueInvalid(str) {
            for (let i = 0; i < str.length; i++) {
                const code = bootStringCharCodeAt(str, i);
                if (code <= 8 || (code >= 10 && code <= 31) || code === 127 || code > 255) return true;
            }
            return false;
        }

        function httpPathInvalid(str) {
            if (typeof str !== "string") return true;
            for (let i = 0; i < str.length; i++) {
                const code = bootStringCharCodeAt(str, i);
                if (!((code >= 33 && code <= 126) || (code >= 128 && code <= 255))) return true;
            }
            return false;
        }

        function httpIsDigits(str) {
            if (typeof str !== "string" || str.length === 0) return false;
            for (let i = 0; i < str.length; i++) {
                const code = bootStringCharCodeAt(str, i);
                if (code < 48 || code > 57) return false;
            }
            return true;
        }

        function httpCopyOwnIntoNull(target, source) {
            if (source && typeof source === "object") {
                const keys = objectKeys(source);
                for (let i = 0; i < keys.length; i++) {
                    defineDataProp(target, keys[i], source[keys[i]]);
                }
            }
            return target;
        }

        function httpConnectionHasToken(value, token) {
            if (value === undefined || value === null) return false;
            const parts = httpSplit(stringCoerce(value), ",");
            for (let i = 0; i < parts.length; i++) {
                if (stringToLowerCase(httpTrimOws(parts[i])) === token) return true;
            }
            return false;
        }

        function httpSplit(str, separator) {
            if (httpStringSplit !== null) return httpStringSplit(str, separator);
            const out = [];
            let start = 0;
            for (;;) {
                const idx = stringIndexOf(str, separator, start);
                if (idx === -1) {
                    out.push(stringSlice(str, start));
                    return out;
                }
                out.push(stringSlice(str, start, idx));
                start = idx + separator.length;
            }
        }

        function httpJoin(parts, separator) {
            if (httpArrayJoin !== null) return httpArrayJoin(parts, separator);
            let out = "";
            for (let i = 0; i < parts.length; i++) {
                if (i > 0) out += separator;
                out += parts[i];
            }
            return out;
        }

        // RFC 9110 OWS only: SP / HTAB. Never NBSP, VT, FF, CR, or LF —
        // those bytes must survive trimming and fail framing validation.
        function httpTrimOws(value) {
            let start = 0;
            let end = value.length;
            while (start < end && (bootStringCharCodeAt(value, start) === 32 || bootStringCharCodeAt(value, start) === 9)) start++;
            while (end > start && (bootStringCharCodeAt(value, end - 1) === 32 || bootStringCharCodeAt(value, end - 1) === 9)) end--;
            return stringSlice(value, start, end);
        }

        function httpToHexLower(value) {
            if (value === 0) return "0";
            let out = "";
            let n = value;
            while (n > 0) {
                const digit = n % 16;
                out = stringFromCharCode(digit < 10 ? 48 + digit : 87 + digit) + out;
                n = mathFloor(n / 16);
            }
            return out;
        }

        function httpContains(haystack, needle) {
            return stringIndexOf(haystack, needle) !== -1;
        }

        function httpStripBrackets(hostValue) {
            const text = stringCoerce(hostValue);
            if (text.length >= 2 && bootStringCharCodeAt(text, 0) === 91 && bootStringCharCodeAt(text, text.length - 1) === 93) {
                return stringSlice(text, 1, text.length - 1);
            }
            return text;
        }

        function httpFormatHostHeader(hostValue, portValue, protocolValue) {
            const bare = httpStripBrackets(hostValue);
            const authority = httpContains(bare, ":") ? `[${bare}]` : bare;
            const isDefaultPort = (protocolValue === "http:" && portValue === 80)
                || (protocolValue === "https:" && portValue === 443);
            return isDefaultPort ? authority : `${authority}:${portValue}`;
        }

        // HTTP-date strings repeat once per second; cache by whole second
        // instead of formatting a fresh Date for every response (NHTTP-13).
        let httpDateCacheSecond = -1;
        let httpDateCacheText = "";
        function httpDateString() {
            const nowMs = Date.now();
            const second = mathFloor(nowMs / 1000);
            if (second !== httpDateCacheSecond) {
                httpDateCacheSecond = second;
                httpDateCacheText = new Date(nowMs).toUTCString();
            }
            return httpDateCacheText;
        }

        function latin1HeadBytes(text) {
            return host.bufferDecode(text, "latin1");
        }

        // Strict RFC 9112 chunk-size line parser over raw bytes (the
        // terminating CRLF is already stripped by the caller):
        //   chunk-size [ chunk-ext ] ; chunk-size = 1*HEXDIG (no OWS),
        //   chunk-ext = *( BWS ";" BWS chunk-ext-name
        //                    [ BWS "=" BWS ( token / quoted-string ) ] )
        // BWS is OWS (SP / HTAB) only. CTLs (other than HTAB inside a
        // quoted-string / quoted-pair), DEL, and bytes > 0x7E outside a
        // quoted-string (obs-text is quoted-string-only) are rejected.
        // Returns the chunk size, or -1 on any violation.
        function httpParseChunkSizeLine(bytes) {
            const len = bytes.length;
            let semi = -1;
            for (let i = 0; i < len; i++) {
                if (bytes[i] === 59) { semi = i; break; }
            }
            let hexEnd = semi === -1 ? len : semi;
            if (semi !== -1) {
                while (hexEnd > 0 && (bytes[hexEnd - 1] === 32 || bytes[hexEnd - 1] === 9)) hexEnd--;
            }
            if (hexEnd === 0 || hexEnd > 12) return -1;
            let size = 0;
            for (let i = 0; i < hexEnd; i++) {
                const c = bytes[i];
                let digit = -1;
                if (c >= 48 && c <= 57) digit = c - 48;
                else if (c >= 65 && c <= 70) digit = c - 55;
                else if (c >= 97 && c <= 102) digit = c - 87;
                else return -1;
                size = size * 16 + digit;
            }
            if (semi === -1) return size;
            let i = semi;
            while (i < len) {
                while (i < len && (bytes[i] === 32 || bytes[i] === 9)) i++;
                if (i >= len || bytes[i] !== 59) return -1;
                i++;
                while (i < len && (bytes[i] === 32 || bytes[i] === 9)) i++;
                const nameStart = i;
                while (i < len && httpIsTcharCode(bytes[i])) i++;
                if (i === nameStart) return -1;
                {
                    const nameWsStart = i;
                    while (i < len && (bytes[i] === 32 || bytes[i] === 9)) i++;
                    // BWS after a chunk-ext name is only valid before
                    // "=" or ";": trailing OWS at end-of-line (e.g.
                    // "1;x \r\n") is rejected, never silently accepted.
                    if (i > nameWsStart && (i >= len || (bytes[i] !== 61 && bytes[i] !== 59))) return -1;
                }
                if (i < len && bytes[i] === 61) {
                    i++;
                    while (i < len && (bytes[i] === 32 || bytes[i] === 9)) i++;
                    if (i >= len) return -1;
                    if (bytes[i] === 34) {
                        i++;
                        let closed = false;
                        while (i < len) {
                            const c = bytes[i++];
                            if (c === 34) { closed = true; break; }
                            if (c === 92) {
                                if (i >= len) return -1;
                                const nc = bytes[i++];
                                if (!(nc === 9 || nc === 32 || (nc >= 33 && nc <= 126) || nc >= 128)) return -1;
                            } else if (c === 9 || c === 32 || c === 33 || (c >= 35 && c <= 91) || (c >= 93 && c <= 126) || c >= 128) {
                                // qdtext (incl. obs-text)
                            } else {
                                return -1;
                            }
                        }
                        if (!closed) return -1;
                    } else {
                        const valueStart = i;
                        while (i < len && httpIsTcharCode(bytes[i])) i++;
                        if (i === valueStart) return -1;
                    }
                    {
                        const valueWsStart = i;
                        while (i < len && (bytes[i] === 32 || bytes[i] === 9)) i++;
                        // BWS after a chunk-ext value is only valid
                        // before ";": trailing OWS at end-of-line
                        // (e.g. "1;x=y \r\n") is rejected.
                        if (i > valueWsStart && (i >= len || bytes[i] !== 59)) return -1;
                    }
                }
            }
            return size;
        }

        // Strict request-line parser: token SP target SP version with
        // exactly single SP separators, a VCHAR-only target, and a
        // single-digit HTTP/1.0 or HTTP/1.1 version (no HTTP/01.1).
        function httpParseRequestLine(line) {
            const sp1 = stringIndexOf(line, " ", 0);
            if (sp1 <= 0) return null;
            const sp2 = stringIndexOf(line, " ", sp1 + 1);
            if (sp2 === -1) return null;
            if (stringIndexOf(line, " ", sp2 + 1) !== -1) return null;
            const method = stringSlice(line, 0, sp1);
            if (!httpIsToken(method)) return null;
            const target = stringSlice(line, sp1 + 1, sp2);
            if (target.length === 0) return null;
            for (let i = 0; i < target.length; i++) {
                const code = bootStringCharCodeAt(target, i);
                if (code < 33 || code > 126) return null;
            }
            const version = stringSlice(line, sp2 + 1);
            if (version === "HTTP/1.0") return { method, target, major: 1, minor: 0 };
            if (version === "HTTP/1.1") return { method, target, major: 1, minor: 1 };
            return null;
        }

        // Response status-line parser: HTTP/digits.digits SP 3digits
        // [SP reason], reason free of CR/LF/NUL.
        function httpParseStatusLine(line) {
            if (!stringStartsWith(line, "HTTP/")) return null;
            let i = 5;
            const majorStart = i;
            while (i < line.length) {
                const code = bootStringCharCodeAt(line, i);
                if (code < 48 || code > 57) break;
                i++;
            }
            if (i === majorStart) return null;
            const major = stringSlice(line, majorStart, i);
            // Exact single-digit HTTP/1.x only, matching the request
            // line: HTTP/01.1, HTTP/1.01, HTTP/2.0 are all rejected.
            if (i - majorStart !== 1 || major !== "1") return null;
            if (i >= line.length || bootStringCharCodeAt(line, i) !== 46) return null;
            i++;
            const minorStart = i;
            while (i < line.length) {
                const code = bootStringCharCodeAt(line, i);
                if (code < 48 || code > 57) break;
                i++;
            }
            if (i === minorStart) return null;
            const minor = stringSlice(line, minorStart, i);
            if (i - minorStart !== 1 || (minor !== "0" && minor !== "1")) return null;
            if (i >= line.length || bootStringCharCodeAt(line, i) !== 32) return null;
            i++;
            if (i + 3 > line.length) return null;
            let statusCode = 0;
            for (let j = 0; j < 3; j++) {
                const code = bootStringCharCodeAt(line, i + j);
                if (code < 48 || code > 57) return null;
                statusCode = statusCode * 10 + (code - 48);
            }
            i += 3;
            let reason = "";
            if (i < line.length) {
                if (bootStringCharCodeAt(line, i) !== 32) return null;
                i++;
                reason = stringSlice(line, i);
                for (let j = 0; j < reason.length; j++) {
                    const code = bootStringCharCodeAt(reason, j);
                    if (code === 0 || code === 10 || code === 13) return null;
                }
            }
            return { major, minor, statusCode, reason };
        }

        const HTTP_METHODS = objectFreeze([
            "ACL",
            "BIND",
            "CHECKOUT",
            "CONNECT",
            "COPY",
            "DELETE",
            "GET",
            "HEAD",
            "LINK",
            "LOCK",
            "M-SEARCH",
            "MERGE",
            "MKACTIVITY",
            "MKCALENDAR",
            "MKCOL",
            "MOVE",
            "NOTIFY",
            "OPTIONS",
            "PATCH",
            "POST",
            "PROPFIND",
            "PROPPATCH",
            "PURGE",
            "PUT",
            "QUERY",
            "REBIND",
            "REPORT",
            "SEARCH",
            "SOURCE",
            "SUBSCRIBE",
            "TRACE",
            "UNBIND",
            "UNLINK",
            "UNLOCK",
            "UNSUBSCRIBE",
        ]);

        const HTTP_STATUS_CODES = objectFreeze({
            100: "Continue",
            101: "Switching Protocols",
            102: "Processing",
            103: "Early Hints",
            200: "OK",
            201: "Created",
            202: "Accepted",
            203: "Non-Authoritative Information",
            204: "No Content",
            205: "Reset Content",
            206: "Partial Content",
            207: "Multi-Status",
            208: "Already Reported",
            226: "IM Used",
            300: "Multiple Choices",
            301: "Moved Permanently",
            302: "Found",
            303: "See Other",
            304: "Not Modified",
            305: "Use Proxy",
            307: "Temporary Redirect",
            308: "Permanent Redirect",
            400: "Bad Request",
            401: "Unauthorized",
            402: "Payment Required",
            403: "Forbidden",
            404: "Not Found",
            405: "Method Not Allowed",
            406: "Not Acceptable",
            407: "Proxy Authentication Required",
            408: "Request Timeout",
            409: "Conflict",
            410: "Gone",
            411: "Length Required",
            412: "Precondition Failed",
            413: "Payload Too Large",
            414: "URI Too Long",
            415: "Unsupported Media Type",
            416: "Range Not Satisfiable",
            417: "Expectation Failed",
            418: "I'm a Teapot",
            421: "Misdirected Request",
            422: "Unprocessable Entity",
            423: "Locked",
            424: "Failed Dependency",
            425: "Too Early",
            426: "Upgrade Required",
            428: "Precondition Required",
            429: "Too Many Requests",
            431: "Request Header Fields Too Large",
            451: "Unavailable For Legal Reasons",
            500: "Internal Server Error",
            501: "Not Implemented",
            502: "Bad Gateway",
            503: "Service Unavailable",
            504: "Gateway Timeout",
            505: "HTTP Version Not Supported",
            506: "Variant Also Negotiates",
            507: "Insufficient Storage",
            508: "Loop Detected",
            510: "Not Extended",
            511: "Network Authentication Required",
        });

        function validateHeaderNameFn(name, label = "Header name") {
            if (!httpIsToken(name)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_HTTP_TOKEN",
                    `${label} must be a valid HTTP token`,
                );
            }
        }

        function stringifyHeaderScalarFn(name, value) {
            if (value === undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_HTTP_INVALID_HEADER_VALUE",
                    `Invalid value "undefined" for header "${name}"`,
                );
            }
            const str = stringCoerce(value);
            if (httpHeaderValueInvalid(str)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_CHAR",
                    `Invalid character in header content ["${name}"]`,
                );
            }
            return str;
        }

        function stringifyHeaderValueFn(name, value) {
            if (arrayIsArray(value)) {
                const out = new Array(value.length);
                for (let i = 0; i < value.length; i++) {
                    // Header arrays are flat: coerce every element (including a
                    // nested array) to one validated primitive string so
                    // getHeader() can never expose nested mutable arrays.
                    out[i] = stringifyHeaderScalarFn(name, value[i]);
                }
                return out;
            }
            return stringifyHeaderScalarFn(name, value);
        }

        function validateHeaderValueFn(name, value) {
            stringifyHeaderValueFn(name, value);
        }

        // Accumulates incoming header bytes in a single geometrically growing
        // bounded scratch buffer (or keeps a zero-copy view when the first
        // chunk already contains `\r\n\r\n`). The `\r\n\r\n` terminator is
        // tracked across chunk boundaries with a 4-state automaton within
        // HTTP_MAX_HEADER_SIZE; any bytes arriving after `\r\n\r\n` are
        // preserved in arrival order in `pendingChunks` within bounded
        // pending-pipeline limits without touching `scratch`.
        function createHeaderAccumulator({ enforcePendingCap = false, maxHeaderSize = HTTP_MAX_HEADER_SIZE } = {}) {
            const headerCap = numberIsInteger(maxHeaderSize) && maxHeaderSize > 0
                ? mathMin(maxHeaderSize, 1024 * 1024)
                : HTTP_MAX_HEADER_SIZE;
            let scratch = new makeUint8Array(256);
            let fast = null;
            let length = 0;
            let state = 0;
            let end = -1;
            let pendingChunks = [];
            let pendingBytes = 0;
            let pendingChunkCount = 0;
            let pendingOverflow = false;

            function appendScratch(src) {
                const needed = length + src.length;
                if (needed > scratch.length) {
                    let capacity = scratch.length;
                    while (capacity < needed) {
                        capacity = mathMin(headerCap, capacity * 2);
                    }
                    const grown = new makeUint8Array(capacity);
                    typedArraySet(grown, uint8ViewSlice(scratch, 0, length));
                    scratch = grown;
                }
                typedArraySet(scratch, src, length);
            }

            return {
                get maxHeaderSize() {
                    return headerCap;
                },
                get length() {
                    return length;
                },
                // Offset of the final LF in the terminator, or -1 while incomplete.
                get end() {
                    return end;
                },
                get pendingBytes() {
                    return pendingBytes;
                },
                get pendingChunks() {
                    return pendingChunkCount;
                },
                get pendingOverflow() {
                    return pendingOverflow;
                },
                reset() {
                    scratch = new makeUint8Array(256);
                    fast = null;
                    pendingChunks = [];
                    pendingBytes = 0;
                    pendingChunkCount = 0;
                    pendingOverflow = false;
                    length = 0;
                    state = 0;
                    end = -1;
                },
                push(bytes) {
                    if (!bytes || bytes.length === 0 || pendingOverflow) return;
                    if (end >= 0) {
                        if (
                            enforcePendingCap &&
                            (pendingBytes + bytes.length > HTTP_MAX_PENDING_PIPELINE_BYTES ||
                                pendingChunkCount + 1 > HTTP_MAX_PENDING_PIPELINE_CHUNKS)
                        ) {
                            pendingOverflow = true;
                            return;
                        }
                        pendingChunks.push(bytes);
                        pendingBytes += bytes.length;
                        pendingChunkCount += 1;
                        length += bytes.length;
                        return;
                    }
                    const base = length;
                    if (base === 0) {
                        const scanCap = mathMin(bytes.length, headerCap);
                        for (let j = 3; j < scanCap; j++) {
                            if (bytes[j - 3] === 13 && bytes[j - 2] === 10 && bytes[j - 1] === 13 && bytes[j] === 10) {
                                const tailLen = bytes.length - (j + 1);
                                if (enforcePendingCap && tailLen > HTTP_MAX_PENDING_PIPELINE_BYTES) {
                                    // Copy only the head bytes so an oversized post-delimiter tail is not retained.
                                    appendScratch(uint8ViewSlice(bytes, 0, j + 1));
                                    end = j;
                                    length = j + 1;
                                    pendingOverflow = true;
                                    return;
                                }
                                fast = bytes;
                                length = bytes.length;
                                end = j;
                                pendingBytes = tailLen;
                                pendingChunkCount = tailLen > 0 ? 1 : 0;
                                return;
                            }
                        }
                    }
                    const scanLength = mathMin(bytes.length, headerCap - base);
                    let st = state;
                    for (let i = 0; i < scanLength; i++) {
                        const b = bytes[i];
                        if (st === 0) {
                            if (b === 13) st = 1;
                        } else if (st === 1) {
                            st = b === 10 ? 2 : (b === 13 ? 1 : 0);
                        } else if (st === 2) {
                            st = b === 13 ? 3 : 0;
                        } else if (b === 10) {
                            end = base + i;
                            appendScratch(uint8ViewSlice(bytes, 0, i + 1));
                            const tailLen = bytes.length - (i + 1);
                            if (tailLen > 0) {
                                if (enforcePendingCap && tailLen > HTTP_MAX_PENDING_PIPELINE_BYTES) {
                                    pendingOverflow = true;
                                    length = base + i + 1;
                                    state = st;
                                    return;
                                }
                                pendingChunks.push(uint8ViewSlice(bytes, i + 1));
                                pendingBytes = tailLen;
                                pendingChunkCount = 1;
                            }
                            length = base + bytes.length;
                            state = st;
                            return;
                        } else {
                            st = b === 13 ? 1 : 0;
                        }
                    }
                    state = st;
                    if (base + bytes.length > headerCap) {
                        // Overflowed header cap without terminator; keep scratch bounded
                        // and expose total length > headerCap for rejection.
                        length = base + bytes.length;
                        return;
                    }
                    appendScratch(bytes);
                    length = base + bytes.length;
                },
                join() {
                    if (end < 0) {
                        return uint8ViewSlice(scratch, 0, mathMin(length, headerCap));
                    }
                    let tailLength = 0;
                    for (let i = 0; i < pendingChunks.length; i++) {
                        tailLength += pendingChunks[i].length;
                    }
                    if (fast !== null) {
                        if (tailLength === 0) return fast;
                        const result = new makeUint8Array(fast.length + tailLength);
                        typedArraySet(result, fast, 0);
                        let offset = fast.length;
                        for (let i = 0; i < pendingChunks.length; i++) {
                            typedArraySet(result, pendingChunks[i], offset);
                            offset += pendingChunks[i].length;
                        }
                        return result;
                    }
                    const headLength = end + 1;
                    if (tailLength === 0) return uint8ViewSlice(scratch, 0, headLength);
                    const result = new makeUint8Array(headLength + tailLength);
                    typedArraySet(result, uint8ViewSlice(scratch, 0, headLength), 0);
                    let offset = headLength;
                    for (let i = 0; i < pendingChunks.length; i++) {
                        typedArraySet(result, pendingChunks[i], offset);
                        offset += pendingChunks[i].length;
                    }
                    return result;
                },
            };
        }

        function isHeaderOverflow(header) {
            const cap = header.maxHeaderSize || HTTP_MAX_HEADER_SIZE;
            return (header.end < 0 && header.length > cap) ||
                header.end + 1 > cap;
        }

        // Concatenates a latin1 head/prefix string, a body, and an optional
        // latin1 suffix into one buffer so a response or request crosses the
        // host boundary with a single socket write.
        function coalesceLatin1Write(headText, bodyBytes, tailText) {
            const bodyLen = bodyBytes === null ? 0 : bodyBytes.length;
            const tailLen = tailText ? tailText.length : 0;
            if (headText.length + bodyLen + tailLen > HTTP_COALESCE_MAX_BYTES) return null;
            const headBytes = host.bufferDecode(headText, "latin1");
            const tailBytes = tailText ? host.bufferDecode(tailText, "latin1") : null;
            const total = headBytes.length + bodyLen + (tailBytes === null ? 0 : tailBytes.length);
            if (total > HTTP_COALESCE_MAX_BYTES) return null;
            const out = new makeUint8Array(total);
            let off = 0;
            typedArraySet(out, headBytes, off);
            off += headBytes.length;
            if (bodyLen > 0) {
                typedArraySet(out, bodyBytes, off);
                off += bodyLen;
            }
            if (tailBytes !== null) typedArraySet(out, tailBytes, off);
            return out;
        }

        function parseRawHeaderLines(headerLines) {
            const headers = objectCreate(null);
            const rawHeaders = [];
            const headersDistinct = objectCreate(null);
            let duplicateContentLength = false;
            for (let i = 0; i < headerLines.length; i++) {
                const line = headerLines[i];
                const colon = stringIndexOf(line, ":");
                if (colon <= 0) {
                    throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Malformed HTTP header line");
                }
                const rawName = stringSlice(line, 0, colon);
                validateHeaderNameFn(rawName);
                let valueStart = colon + 1;
                let valueEnd = line.length;
                while (valueStart < valueEnd && (bootStringCharCodeAt(line, valueStart) === 32 || bootStringCharCodeAt(line, valueStart) === 9)) {
                    valueStart++;
                }
                while (valueEnd > valueStart && (bootStringCharCodeAt(line, valueEnd - 1) === 32 || bootStringCharCodeAt(line, valueEnd - 1) === 9)) {
                    valueEnd--;
                }
                const rawVal = stringSlice(line, valueStart, valueEnd);
                validateHeaderValueFn(rawName, rawVal);

                rawHeaders.push(rawName, rawVal);
                const lower = stringToLowerCase(rawName);
                if (!hasOwn(headersDistinct, lower)) {
                    defineDataProp(headersDistinct, lower, [rawVal]);
                } else {
                    headersDistinct[lower].push(rawVal);
                }
                if (lower === "content-length" && hasOwn(headers, lower)) {
                    duplicateContentLength = true;
                }
                if (lower === "set-cookie") {
                    if (!hasOwn(headers, lower)) defineDataProp(headers, lower, [rawVal]);
                    else headers[lower].push(rawVal);
                } else if (hasOwn(headers, lower)) {
                    defineDataProp(headers, lower, `${headers[lower]}, ${rawVal}`);
                } else {
                    defineDataProp(headers, lower, rawVal);
                }
            }
            return { headers, rawHeaders, headersDistinct, duplicateContentLength };
        }

        function applyTrailersToMessage(message, trailerLines) {
            if (!message || !trailerLines || trailerLines.length === 0) return;
            const parsed = parseRawHeaderLines(trailerLines);
            message.trailers = parsed.headers;
            message.rawTrailers = parsed.rawHeaders;
            message.trailersDistinct = parsed.headersDistinct;
        }

        function resolveFramingMode(parsed) {
            const headers = parsed.headers;
            const hasTe = hasOwn(headers, "transfer-encoding");
            const hasCl = hasOwn(headers, "content-length");
            if (hasTe && hasCl) {
                throw makeNodeError(
                    makeError,
                    "HPE_UNEXPECTED_CONTENT_LENGTH",
                    "Transfer-Encoding and Content-Length cannot both be present",
                );
            }
            if (hasTe) {
                const rawTe = stringCoerce(headers["transfer-encoding"]);
                const parts = httpSplit(rawTe, ",");
                const tokens = [];
                let chunkedCount = 0;
                for (let i = 0; i < parts.length; i++) {
                    const tok = stringToLowerCase(httpTrimOws(parts[i]));
                    if (!httpIsToken(tok)) {
                        throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Invalid Transfer-Encoding");
                    }
                    if (tok === "chunked") {
                        chunkedCount += 1;
                    } else if (tok !== "gzip" && tok !== "deflate" && tok !== "compress" && tok !== "x-gzip") {
                        throw makeNodeError(makeError, "HPE_INVALID_CONSTANT", "Unsupported Transfer-Encoding");
                    }
                    tokens.push(tok);
                }
                if (tokens.length === 0 || chunkedCount !== 1 || tokens[tokens.length - 1] !== "chunked") {
                    throw makeNodeError(
                        makeError,
                        "HPE_INVALID_CONSTANT",
                        "Transfer-Encoding must end with a single chunked coding",
                    );
                }
                return { mode: "chunked", length: 0 };
            }
            if (hasCl) {
                if (parsed.duplicateContentLength) {
                    throw makeNodeError(
                        makeError,
                        "HPE_UNEXPECTED_CONTENT_LENGTH",
                        "Duplicate Content-Length header",
                    );
                }
                const clStr = httpTrimOws(stringCoerce(headers["content-length"]));
                if (!httpIsDigits(clStr)) {
                    throw makeNodeError(makeError, "HPE_INVALID_CONTENT_LENGTH", "Invalid Content-Length");
                }
                const len = httpNumberCoerce(clStr);
                if (!bootNumberIsSafeInteger(len) || len < 0) {
                    throw makeNodeError(makeError, "HPE_INVALID_CONTENT_LENGTH", "Invalid Content-Length");
                }
                return { mode: "length", length: len };
            }
            return { mode: "none", length: 0 };
        }

        function wantsUpgrade(headers) {
            if (!hasOwn(headers, "upgrade")) return false;
            const upgradeValues = httpSplit(stringCoerce(headers.upgrade), ",");
            for (let v = 0; v < upgradeValues.length; v++) {
                const parts = httpSplit(httpTrimOws(upgradeValues[v]), "/");
                if (parts.length > 2) {
                    throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Invalid Upgrade protocol");
                }
                for (let i = 0; i < parts.length; i++) {
                    if (!httpIsToken(parts[i])) {
                        throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Invalid Upgrade protocol");
                    }
                }
            }
            if (!hasOwn(headers, "connection")) return false;
            let upgrade = false;
            const connectionValues = httpSplit(stringCoerce(headers.connection), ",");
            for (let v = 0; v < connectionValues.length; v++) {
                const token = httpTrimOws(connectionValues[v]);
                if (!httpIsToken(token)) {
                    throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Invalid Connection option");
                }
                if (stringToLowerCase(token) === "upgrade") upgrade = true;
            }
            return upgrade;
        }

        function createChunkedBodyDecoder(onChunk, onEnd, onError, maxTrailerBytes = HTTP_MAX_HEADER_SIZE) {
            // Same clamp as createHeaderAccumulator (L3): a NaN / non-positive
            // maxHeaderSize must fall back to the default cap, never disable it.
            const trailerCap = numberIsInteger(maxTrailerBytes) && maxTrailerBytes > 0
                ? mathMin(maxTrailerBytes, 1024 * 1024)
                : HTTP_MAX_HEADER_SIZE;
            let mode = "size"; // "size" | "data" | "data-cr" | "data-lf" | "trailer-start" | "trailer-line" | "done"
            let sizeLineBytes = [];
            let remaining = 0;
            let trailerBytes = 0;
            let trailerLineBytes = [];
            let sawCr = false;
            let completed = false;

            function fail(code, msg) {
                if (mode === "done") return new makeUint8Array(0);
                mode = "done";
                completed = false;
                onError(makeNodeError(makeError, code, msg));
                return new makeUint8Array(0);
            }

            return {
                get complete() {
                    return completed;
                },
                push(data) {
                    if (mode === "done" || data.length === 0) return new makeUint8Array(0);
                    let pos = 0;
                    while (pos < data.length && mode !== "done") {
                        if (mode === "size") {
                            const b = data[pos++];
                            if (b === 10 && !sawCr) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Bare LF in HTTP chunk size line");
                            }
                            if (sawCr && b !== 10) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Bare CR in HTTP chunk size line");
                            }
                            if (b === 10 && sawCr) {
                                sawCr = false;
                                // Strip trailing CR accumulated into sizeLineBytes.
                                if (sizeLineBytes.length > 0 && sizeLineBytes[sizeLineBytes.length - 1] === 13) {
                                    httpArrayPopIntrinsic(sizeLineBytes);
                                }
                                const chunkSize = httpParseChunkSizeLine(sizeLineBytes);
                                sizeLineBytes.length = 0;
                                if (chunkSize < 0 || chunkSize > HTTP_MAX_CHUNK_BYTES) {
                                    return fail("HPE_INVALID_CHUNK_SIZE", "Invalid HTTP chunk size");
                                }
                                if (chunkSize === 0) {
                                    mode = "trailer-start";
                                    trailerBytes = 0;
                                } else {
                                    remaining = chunkSize;
                                    mode = "data";
                                }
                            } else {
                                if (sizeLineBytes.length >= 64) {
                                    return fail("HPE_INVALID_CHUNK_SIZE", "Invalid chunk size line");
                                }
                                sawCr = b === 13;
                                sizeLineBytes.push(b);
                            }
                        } else if (mode === "data") {
                            const avail = data.length - pos;
                            const take = avail < remaining ? avail : remaining;
                            const slice = uint8ViewSlice(data, pos, pos + take);
                            pos += take;
                            remaining -= take;
                            if (remaining === 0) {
                                mode = "data-cr";
                            }
                            if (take > 0 && onChunk(toBuffer(slice)) === false) {
                                return uint8ViewSlice(data, pos);
                            }
                        } else if (mode === "data-cr") {
                            if (data[pos++] !== 13) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Missing CRLF after HTTP chunk");
                            }
                            mode = "data-lf";
                        } else if (mode === "data-lf") {
                            if (data[pos++] !== 10) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Missing CRLF after HTTP chunk");
                            }
                            mode = "size";
                            sawCr = false;
                        } else if (mode === "trailer-start") {
                            const b = data[pos++];
                            if (b !== 13) trailerLineBytes.push(b);
                            trailerBytes += 1;
                            if (trailerBytes > trailerCap) {
                                return fail("HPE_HEADER_OVERFLOW", "HTTP chunked trailers exceed maxHeaderSize");
                            }
                            if (b === 13) {
                                mode = "trailer-end-lf";
                            } else {
                                sawCr = false;
                                mode = "trailer-line";
                            }
                        } else if (mode === "trailer-end-lf") {
                            const b = data[pos++];
                            trailerBytes += 1;
                            if (trailerBytes > trailerCap) {
                                return fail("HPE_HEADER_OVERFLOW", "HTTP chunked trailers exceed maxHeaderSize");
                            }
                            if (b !== 10) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Invalid HTTP chunked trailer");
                            }
                            const leftover = uint8ViewSlice(data, pos);
                            let trailerLines = [];
                            if (trailerLineBytes.length > 2) {
                                const trailerBuf = new makeUint8Array(trailerLineBytes.length);
                                for (let ti = 0; ti < trailerLineBytes.length; ti++) trailerBuf[ti] = trailerLineBytes[ti];
                                const trailerText = host.bufferEncode(trailerBuf, "latin1");
                                const splitLines = httpSplit(trailerText, "\r\n");
                                for (let ti = 0; ti < splitLines.length; ti++) {
                                    if (splitLines[ti].length > 0) trailerLines.push(splitLines[ti]);
                                }
                            }
                            try {
                                if (trailerLines.length > 0) parseRawHeaderLines(trailerLines);
                            } catch (trailerErr) {
                                return fail(
                                    trailerErr && typeof trailerErr.code === "string" ? trailerErr.code : "HPE_INVALID_HEADER_TOKEN",
                                    "Invalid HTTP chunked trailer header",
                                );
                            }
                            mode = "done";
                            completed = true;
                            onEnd(leftover, trailerLines);
                            return leftover;
                        } else if (mode === "trailer-line") {
                            const b = data[pos++];
                            trailerLineBytes.push(b);
                            trailerBytes += 1;
                            if (trailerBytes > trailerCap) {
                                return fail("HPE_HEADER_OVERFLOW", "HTTP chunked trailers exceed maxHeaderSize");
                            }
                            if (b === 10 && sawCr) {
                                sawCr = false;
                                mode = "trailer-start";
                            } else {
                                sawCr = b === 13;
                            }
                        }
                    }
                    return new makeUint8Array(0);
                },
            };
        }

        const kRequestBodyRead = Symbol("requestBodyRead");
        const kResponseResume = Symbol("responseResume");
        const kResponseDestroy = Symbol("responseDestroy");

        class IncomingMessage extends Readable {
            constructor(socket) {
                super();
                this.socket = socket;
                this.httpVersion = "1.1";
                this.httpVersionMajor = 1;
                this.httpVersionMinor = 1;
                this.complete = false;
                this.aborted = false;
                this.headers = {};
                this.rawHeaders = [];
                this.headersDistinct = {};
                this.trailers = {};
                this.trailersDistinct = {};
                this.rawTrailers = [];
                this.method = null;
                this.url = "";
                this.statusCode = null;
                this.statusMessage = null;
            }

            _read() {
                this[kRequestBodyRead]?.();
                this[kResponseResume]?.();
            }

            _destroy(err, callback) {
                const hook = this[kResponseDestroy];
                this[kResponseDestroy] = undefined;
                if (typeof hook === "function") {
                    try {
                        hook(err);
                    } catch {
                        // Ignore cleanup errors while tearing down the response.
                    }
                }
                const socket = this.socket;
                if (!this.complete && socket && !httpTopWeakSetHas(httpUpgradedSockets, socket) && !socket.destroyed) {
                    try {
                        socket.destroy();
                    } catch {
                        // Ignore socket teardown errors.
                    }
                }
                callback(err);
            }

            setTimeout(msecs, cb) {
                if (this.socket && typeof this.socket.setTimeout === "function") {
                    this.socket.setTimeout(msecs, cb);
                }
                return this;
            }
        }

        class OutgoingMessage extends Writable {
            constructor() {
                super({ autoDestroy: false });
                this.socket = null;
                this.headersSent = false;
                this.sendDate = true;
                this.chunkedEncoding = false;
                this.useChunkedEncodingByDefault = false;
                this.shouldKeepAlive = true;
                this._headers = new makeMap();
                this._headerNames = new makeMap();
                this._trailers = new makeMap();
                this._bodyWritten = false;
                // Set when `end(chunk)` is the very next write, so the head,
                // body, and (for chunked) final terminator coalesce into one
                // socket write. Only armed when nothing else is in flight.
                this._endChunkPending = false;
                this._chunkTerminatorWritten = false;
            }

            _destroy(err, callback) {
                const socket = this.socket;
                if (socket && !httpTopWeakSetHas(httpUpgradedSockets, socket) && !socket.destroyed) {
                    try {
                        socket.destroy();
                    } catch {
                        // Ignore socket teardown errors.
                    }
                }
                callback(err);
            }

            end(chunkOrCb, encodingOrCb, maybeCb) {
                const ws = this._writableState;
                const hasChunk = chunkOrCb !== undefined && chunkOrCb !== null && typeof chunkOrCb !== "function";
                if (
                    hasChunk && !ws.ended && !this.headersSent && ws.queue.length === 0 && !ws.writing &&
                    ws.corked === 0
                ) {
                    this._endChunkPending = true;
                }
                try {
                    return super.end(chunkOrCb, encodingOrCb, maybeCb);
                } catch (error) {
                    this._endChunkPending = false;
                    throw error;
                }
            }

            setHeader(name, value) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot set headers after they are sent to the client");
                }
                validateHeaderNameFn(name);
                const normalized = stringifyHeaderValueFn(name, value);
                const lower = stringToLowerCase(name);
                httpMapSet(this._headers, lower, arrayIsArray(normalized) ? httpArraySliceIntrinsic(normalized) : normalized);
                httpMapSet(this._headerNames, lower, name);
                return this;
            }

            appendHeader(name, value) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot append headers after they are sent to the client");
                }
                validateHeaderNameFn(name);
                const normalized = stringifyHeaderValueFn(name, value);
                const lower = stringToLowerCase(name);
                const existing = httpMapGet(this._headers, lower);
                const incoming = arrayIsArray(normalized) ? httpArraySliceIntrinsic(normalized) : [normalized];
                if (existing === undefined) {
                    httpMapSet(this._headers, lower, incoming.length === 1 ? incoming[0] : incoming);
                    httpMapSet(this._headerNames, lower, name);
                } else {
                    const arr = arrayIsArray(existing) ? httpArraySliceIntrinsic(existing) : [existing];
                    for (let i = 0; i < incoming.length; i++) arr.push(incoming[i]);
                    httpMapSet(this._headers, lower, arr);
                }
                return this;
            }

            addTrailers(headers) {
                if (!headers || typeof headers !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "headers must be an object or array");
                }
                const appendTrailer = (name, value) => {
                    validateHeaderNameFn(name);
                    const normalized = stringifyHeaderValueFn(name, value);
                    const lower = stringToLowerCase(name);
                    const incoming = arrayIsArray(normalized) ? normalized : [normalized];
                    let entry = httpMapGet(this._trailers, lower);
                    if (entry === undefined) {
                        entry = { name, values: [] };
                        httpMapSet(this._trailers, lower, entry);
                    } else {
                        entry.name = name;
                    }
                    for (let i = 0; i < incoming.length; i++) entry.values.push(incoming[i]);
                };
                if (arrayIsArray(headers)) {
                    if (headers.length > 0 && arrayIsArray(headers[0])) {
                        for (let i = 0; i < headers.length; i++) {
                            const pair = headers[i];
                            if (!arrayIsArray(pair) || pair.length !== 2) {
                                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "trailer entries must be [name, value] pairs");
                            }
                            appendTrailer(stringCoerce(pair[0]), pair[1]);
                        }
                    } else {
                        for (let i = 0; i + 1 < headers.length; i += 2) {
                            appendTrailer(stringCoerce(headers[i]), headers[i + 1]);
                        }
                    }
                } else {
                    const keys = objectKeys(headers);
                    for (let i = 0; i < keys.length; i++) {
                        appendTrailer(keys[i], headers[keys[i]]);
                    }
                }
            }

            _trailerTerminatorText() {
                if (httpMapSize(this._trailers) === 0) return "0\r\n\r\n";
                let text = "0\r\n";
                const trailerEntries = httpMapValueList(this._trailers);
                for (let t = 0; t < trailerEntries.length; t++) {
                    const entry = trailerEntries[t];
                    validateHeaderNameFn(entry.name);
                    for (let i = 0; i < entry.values.length; i++) {
                        const safe = stringifyHeaderScalarFn(entry.name, entry.values[i]);
                        text += `${entry.name}: ${safe}\r\n`;
                    }
                }
                return text + "\r\n";
            }

            getRawHeaderNames() {
                const entries = httpMapEntryList(this._headerNames);
                const out = [];
                for (let i = 0; i < entries.length; i++) out.push(entries[i][1]);
                return out;
            }

            setTimeout(msecs, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
                if (this.socket && typeof this.socket.setTimeout === "function") {
                    this.socket.setTimeout(msecs, () => this.emit("timeout"));
                }
                return this;
            }

            getHeader(name) {
                const value = httpMapGet(this._headers, stringToLowerCase(stringCoerce(name)));
                return arrayIsArray(value) ? httpArraySliceIntrinsic(value) : value;
            }

            getHeaders() {
                const out = objectCreate(null);
                const entries = httpMapEntryList(this._headers);
                for (let i = 0; i < entries.length; i++) {
                    const k = entries[i][0];
                    const v = entries[i][1];
                    defineDataProp(out, k, arrayIsArray(v) ? httpArraySliceIntrinsic(v) : v);
                }
                return out;
            }

            getHeaderNames() {
                const entries = httpMapEntryList(this._headers);
                const out = [];
                for (let i = 0; i < entries.length; i++) out.push(entries[i][0]);
                return out;
            }

            hasHeader(name) {
                return httpMapHas(this._headers, stringToLowerCase(stringCoerce(name)));
            }

            removeHeader(name) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot remove headers after they are sent");
                }
                const lower = stringToLowerCase(stringCoerce(name));
                httpMapDelete(this._headers, lower);
                httpMapDelete(this._headerNames, lower);
            }

            _formatHeadersLines() {
                const lines = [];
                const headerEntries = httpMapEntryList(this._headers);
                for (let hi = 0; hi < headerEntries.length; hi++) {
                    const lower = headerEntries[hi][0];
                    const val = headerEntries[hi][1];
                    const name = httpMapGet(this._headerNames, lower) || lower;
                    validateHeaderNameFn(name);
                    // Revalidate on serialization so mutable header state can
                    // never place a CRLF delimiter on the wire.
                    const safe = stringifyHeaderValueFn(name, val);
                    if (arrayIsArray(safe)) {
                        for (let i = 0; i < safe.length; i++) {
                            lines.push(`${name}: ${safe[i]}`);
                        }
                    } else {
                        lines.push(`${name}: ${safe}`);
                    }
                }
                return lines;
            }

            flushHeaders() {
                if (!this.headersSent) {
                    this._sendHead();
                }
            }

            _sendHead() {
                this.headersSent = true;
            }
        }

        class ServerResponse extends OutgoingMessage {
            constructor(req) {
                super();
                this.req = req;
                this.statusCode = 200;
                this.statusMessage = undefined;
                this.socket = req.socket;
                this._continueSent = false;
                this.strictContentLength = false;
                this._strictSent = 0;
                this.useChunkedEncodingByDefault = true;
                this._hasBody = req.method !== "HEAD";
                // RFC 9112 Connection is a comma-separated token list:
                // "keep-alive, close" must close, in either position.
                if (req.httpVersionMinor === 0) {
                    // "close" wins over "keep-alive" in either order:
                    // "Connection: keep-alive, close" must close.
                    this.shouldKeepAlive = httpConnectionHasToken(req.headers.connection, "keep-alive")
                        && !httpConnectionHasToken(req.headers.connection, "close");
                } else {
                    this.shouldKeepAlive = !httpConnectionHasToken(req.headers.connection, "close");
                }
            }

            writeHead(statusCode, statusMessageOrHeaders, maybeHeaders) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot write headers after they are sent to the client");
                }
                const code = httpNumberCoerce(statusCode);
                if (!numberIsInteger(code) || code < 100 || code > 999) {
                    throw makeNodeError(makeRangeError, "ERR_HTTP_INVALID_STATUS_CODE", `Invalid status code: ${statusCode}`);
                }
                this.statusCode = code;
                let headers = maybeHeaders;
                if (typeof statusMessageOrHeaders === "string") {
                    validateHeaderValueFn("statusMessage", statusMessageOrHeaders);
                    this.statusMessage = statusMessageOrHeaders;
                } else if (statusMessageOrHeaders && typeof statusMessageOrHeaders === "object") {
                    headers = statusMessageOrHeaders;
                }
                if (headers && typeof headers === "object") {
                    if (arrayIsArray(headers)) {
                        for (let i = 0; i + 1 < headers.length; i += 2) {
                            this.setHeader(stringCoerce(headers[i]), headers[i + 1]);
                        }
                    } else {
                        const keys = objectKeys(headers);
                        for (let i = 0; i < keys.length; i++) {
                            this.setHeader(keys[i], headers[keys[i]]);
                        }
                    }
                }
                return this;
            }

            writeContinue(callback) {
                if (!this.headersSent && this.socket && !this.socket.destroyed && !this._continueSent) {
                    this._continueSent = true;
                    if (typeof callback === "function") {
                        this.socket.write("HTTP/1.1 100 Continue\r\n\r\n", callback);
                    } else {
                        this.socket.write("HTTP/1.1 100 Continue\r\n\r\n");
                    }
                } else if (typeof callback === "function") {
                    scheduleMicrotask(callback);
                }
            }

            writeProcessing() {
                if (!this.headersSent && this.socket && !this.socket.destroyed && this.socket.writable) {
                    this.socket.write(latin1HeadBytes("HTTP/1.1 102 Processing\r\n\r\n"));
                }
            }

            writeEarlyHints(hints, callback) {
                if (!this.headersSent && this.socket && !this.socket.destroyed && hints && typeof hints === "object") {
                    let msg = "HTTP/1.1 103 Early Hints\r\n";
                    const keys = objectKeys(hints);
                    for (let i = 0; i < keys.length; i++) {
                        const name = stringCoerce(keys[i]);
                        validateHeaderNameFn(name);
                        const value = stringifyHeaderValueFn(name, hints[keys[i]]);
                        if (arrayIsArray(value)) {
                            for (let j = 0; j < value.length; j++) {
                                msg += `${name}: ${value[j]}\r\n`;
                            }
                        } else {
                            msg += `${name}: ${value}\r\n`;
                        }
                    }
                    msg += "\r\n";
                    const hintsBytes = latin1HeadBytes(msg);
                    if (typeof callback === "function") this.socket.write(hintsBytes, callback);
                    else this.socket.write(hintsBytes);
                } else if (typeof callback === "function") {
                    scheduleMicrotask(callback);
                }
            }

            setTimeout(msecs, cb) {
                if (this.socket && typeof this.socket.setTimeout === "function") {
                    this.socket.setTimeout(msecs, cb);
                }
                return this;
            }

            _validateOutgoingStatus() {
                if (this.headersSent) return;
                const statusNum = httpNumberCoerce(this.statusCode);
                if (!numberIsInteger(statusNum) || statusNum < 100 || statusNum > 999) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_HTTP_INVALID_STATUS_CODE",
                        `Invalid status code: ${this.statusCode}`,
                    );
                }
            }

            _checkStrictPreflight(chunk, encoding) {
                if (!this.strictContentLength || !this._hasBody) return;
                if (chunk === undefined || chunk === null || typeof chunk === "function") return;
                const declared = this.getHeader("content-length");
                if (declared === undefined) return;
                const expected = httpNumberCoerce(declared);
                if (!numberIsInteger(expected) || expected < 0) return;
                let length;
                try {
                    length = toBytes(chunk, typeof encoding === "string" ? encoding : "utf8").length;
                } catch {
                    return;
                }
                const sent = this._strictSent + length;
                if (sent > expected) {
                    throw makeNodeError(
                        makeError,
                        "ERR_HTTP_CONTENT_LENGTH_MISMATCH",
                        `Response body's content-length of ${sent} byte(s) does not match the content-length of ${expected} byte(s) set in header`,
                    );
                }
            }

            write(chunk, encoding, callback) {
                this._validateOutgoingStatus();
                this._checkStrictPreflight(chunk, encoding);
                return super.write(chunk, encoding, callback);
            }

            end(chunk, encoding, callback) {
                this._validateOutgoingStatus();
                this._checkStrictPreflight(chunk, encoding);
                return super.end(chunk, encoding, callback);
            }

            _computeHead(bodyLenHint) {
                // Validate before marking headers sent (NHTTP-34): a caller
                // that catches ERR_HTTP_INVALID_STATUS_CODE must be able to
                // fix the status and retry instead of emitting a bodiless head.
                const statusNum = httpNumberCoerce(this.statusCode);
                if (!numberIsInteger(statusNum) || statusNum < 100 || statusNum > 999) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_HTTP_INVALID_STATUS_CODE",
                        `Invalid status code: ${this.statusCode}`,
                    );
                }
                const reason = stringCoerce(this.statusMessage ?? HTTP_STATUS_CODES[statusNum] ?? "OK");
                validateHeaderValueFn("statusMessage", reason);
                if (!this.headersSent) {
                    this.headersSent = true;
                    const onHeadersSent = this._onHeadersSent;
                    if (typeof onHeadersSent === "function") {
                        this._onHeadersSent = null;
                        onHeadersSent();
                    }
                }
                if (this.statusCode === 204 || this.statusCode === 304 || (this.statusCode >= 100 && this.statusCode < 200)) {
                    this._hasBody = false;
                }
                if (this.sendDate && !this.hasHeader("date")) {
                    httpMapSet(this._headers, "date", httpDateString());
                    httpMapSet(this._headerNames, "date", "Date");
                }
                if (!this.hasHeader("connection")) {
                    httpMapSet(this._headers, "connection", this.shouldKeepAlive ? "keep-alive" : "close");
                    httpMapSet(this._headerNames, "connection", "Connection");
                } else if (httpConnectionHasToken(this.getHeader("connection"), "close")) {
                    this.shouldKeepAlive = false;
                }
                if (this._hasBody && !this.hasHeader("content-length") && !this.hasHeader("transfer-encoding")) {
                    if (bodyLenHint !== undefined) {
                        httpMapSet(this._headers, "content-length", stringCoerce(bodyLenHint));
                        httpMapSet(this._headerNames, "content-length", "Content-Length");
                        this.chunkedEncoding = false;
                    } else if (this.useChunkedEncodingByDefault) {
                        httpMapSet(this._headers, "transfer-encoding", "chunked");
                        httpMapSet(this._headerNames, "transfer-encoding", "Transfer-Encoding");
                        this.chunkedEncoding = true;
                    }
                } else if (httpContains(stringToLowerCase(stringCoerce(this.getHeader("transfer-encoding") || "")), "chunked")) {
                    this.chunkedEncoding = true;
                }
                return `HTTP/1.1 ${statusNum} ${reason}\r\n${httpJoin(this._formatHeadersLines(), "\r\n")}\r\n\r\n`;
            }

            _sendHead(bodyLenHint) {
                if (this.headersSent) return;
                const head = this._computeHead(bodyLenHint);
                if (this.socket && !this.socket.destroyed) {
                    this.socket.write(latin1HeadBytes(head));
                }
            }

            _checkStrictLength(bytesLength) {
                const sent = this._strictSent + bytesLength;
                this._strictSent = sent;
                if (!this.strictContentLength || !this._hasBody) return;
                const declared = this.getHeader("content-length");
                if (declared === undefined) return;
                const expected = httpNumberCoerce(declared);
                if (!numberIsInteger(expected) || expected < 0) return;
                if (sent > expected) {
                    throw makeNodeError(
                        makeError,
                        "ERR_HTTP_CONTENT_LENGTH_MISMATCH",
                        `Response body's content-length of ${sent} byte(s) does not match the content-length of ${expected} byte(s) set in header`,
                    );
                }
            }

            _onSocketWriteDone(callback) {
                // A peer that disconnects mid-response must not surface as
                // an unhandled 'error' on the ServerResponse: the socket
                // layer has already torn the connection down (and the HTTP
                // parser aborted the request), so drop the failed write.
                return (err) => {
                    if (err && this.socket && (this.socket.destroyed
                        || err.code === "EPIPE" || err.code === "ECONNRESET"
                        || err.code === "ECONNABORTED" || err.code === "ERR_STREAM_DESTROYED")) {
                        callback();
                    } else {
                        callback(err);
                    }
                };
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                const endChunk = this._endChunkPending;
                this._endChunkPending = false;
                if (this._hasBody && bytes.length > 0) this._checkStrictLength(bytes.length);
                const socketCallback = this._onSocketWriteDone(callback);
                if (!this.headersSent) {
                    const head = this._computeHead(endChunk ? bytes.length : undefined);
                    if (!this._hasBody || bytes.length === 0) {
                        if (this.socket && !this.socket.destroyed && this.socket.writable) {
                            if (endChunk && this._hasBody && this.chunkedEncoding) {
                                const combined = coalesceLatin1Write(head, null, this._trailerTerminatorText());
                                if (combined) {
                                    this.socket.write(combined, socketCallback);
                                    this._chunkTerminatorWritten = true;
                                } else {
                                    this.socket.write(latin1HeadBytes(head), socketCallback);
                                }
                            } else {
                                this.socket.write(latin1HeadBytes(head), socketCallback);
                            }
                            return;
                        }
                        callback();
                        return;
                    }
                    if (!this.socket || this.socket.destroyed || !this.socket.writable) {
                        if (this.socket && this.socket.destroyed) callback();
                        else callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket is destroyed"));
                        return;
                    }
                    if (this.chunkedEncoding) {
                        const prefix = `${httpToHexLower(bytes.length)}\r\n`;
                        const combined = coalesceLatin1Write(head + prefix, bytes, endChunk ? `\r\n${this._trailerTerminatorText()}` : "\r\n");
                        if (combined) {
                            this.socket.write(combined, socketCallback);
                            if (endChunk) this._chunkTerminatorWritten = true;
                        } else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(prefix);
                            this.socket.write(bytes);
                            this.socket.write("\r\n", socketCallback);
                        }
                    } else {
                        const combined = coalesceLatin1Write(head, bytes, null);
                        if (combined) this.socket.write(combined, socketCallback);
                        else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(bytes, socketCallback);
                        }
                    }
                    return;
                }
                if (!this._hasBody || bytes.length === 0) {
                    callback();
                    return;
                }
                if (!this.socket || this.socket.destroyed) {
                    if (this.socket && this.socket.destroyed) callback();
                    else callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket is destroyed"));
                    return;
                }
                if (this.chunkedEncoding) {
                    const prefix = `${httpToHexLower(bytes.length)}\r\n`;
                    this.socket.write(prefix);
                    this.socket.write(bytes);
                    this.socket.write("\r\n", socketCallback);
                } else {
                    this.socket.write(bytes, socketCallback);
                }
            }

            _final(callback) {
                if (this.strictContentLength && this._hasBody && this.hasHeader("content-length")) {
                    const expectedStrict = httpNumberCoerce(this.getHeader("content-length"));
                    if (numberIsInteger(expectedStrict) && expectedStrict >= 0 && this._strictSent !== expectedStrict) {
                        callback(makeNodeError(
                            makeError,
                            "ERR_HTTP_CONTENT_LENGTH_MISMATCH",
                            `Response body's content-length of ${this._strictSent} byte(s) does not match the content-length of ${expectedStrict} byte(s) set in header`,
                        ));
                        return;
                    }
                }
                const canWrite = this.socket && !this.socket.destroyed && this.socket.writable;
                if (!this.headersSent) {
                    const head = this._computeHead(0);
                    if (this._hasBody && this.chunkedEncoding && canWrite) {
                        const finishEnd = () => {
                            if (!this.shouldKeepAlive && this.socket && !this.socket.destroyed) {
                                this.socket.end();
                            }
                            callback();
                        };
                        const combined = coalesceLatin1Write(head, null, this._trailerTerminatorText());
                        if (combined) {
                            this.socket.write(combined, finishEnd);
                        } else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(latin1HeadBytes(this._trailerTerminatorText()), finishEnd);
                        }
                        return;
                    }
                    if (canWrite) {
                        this.socket.write(latin1HeadBytes(head));
                    }
                    if (!this.shouldKeepAlive && this.socket && !this.socket.destroyed) {
                        this.socket.end();
                    }
                    callback();
                    return;
                }
                if (this._hasBody && this.chunkedEncoding && canWrite) {
                    if (this._chunkTerminatorWritten) {
                        this._chunkTerminatorWritten = false;
                        if (!this.shouldKeepAlive && this.socket && !this.socket.destroyed) {
                            this.socket.end();
                        }
                        callback();
                        return;
                    }
                    this.socket.write(latin1HeadBytes(this._trailerTerminatorText()), () => {
                        if (!this.shouldKeepAlive && this.socket && !this.socket.destroyed) {
                            this.socket.end();
                        }
                        callback();
                    });
                } else {
                    if (!this.shouldKeepAlive && this.socket && !this.socket.destroyed) {
                        this.socket.end();
                    }
                    callback();
                }
            }
        }

        class Agent extends EventEmitter {
            constructor(options = {}) {
                super();
                const opts = options && typeof options === "object" ? options : {};
                this.keepAlive = Boolean(ownOpt(opts, "keepAlive"));
                this.keepAliveMsecs = httpNumberCoerce(ownOpt(opts, "keepAliveMsecs") ?? 1000);
                this.maxSockets = ownOpt(opts, "maxSockets") ?? Infinity;
                this.maxTotalSockets = ownOpt(opts, "maxTotalSockets") ?? Infinity;
                this.maxFreeSockets = ownOpt(opts, "maxFreeSockets") ?? 256;
                this.timeout = ownOpt(opts, "timeout");
                const schedulingOpt = ownOpt(opts, "scheduling");
                this.scheduling = schedulingOpt === "fifo" ? "fifo" : "lifo";
                this.defaultPort = 80;
                this.protocol = "http:";
                weakMapSet(httpAgentTransports, this, "http:");
                // Null-prototype maps: a polluted Object.prototype setter
                // can never intercept a pool-key write.
                this.freeSockets = objectCreate(null);
                this.sockets = objectCreate(null);
                this.requests = objectCreate(null);
                this._idleCleanups = new makeWeakMap();
                this._queues = objectCreate(null);
                this._activeTracked = new httpWeakSetCtor();
                this._socketPoolable = new makeWeakMap();
            }

            getName(options = {}) {
                // Own properties only: a polluted Object.prototype can
                // never inject a host/port/socketPath into the pool key.
                const hostName = ownOpt(options, "host") || ownOpt(options, "hostname") || "localhost";
                const port = ownOpt(options, "port") || this.defaultPort;
                const localAddress = ownOpt(options, "localAddress") || "";
                const family = ownOpt(options, "family") || "";
                const socketPath = ownOpt(options, "socketPath") || "";
                let name = `${hostName}:${port}:${localAddress}`;
                if (family) name += `:${family}`;
                if (socketPath) name += `:${socketPath}`;
                return name;
            }

            createConnection(options, cb) {
                let connectOpts = options;
                if (options && typeof options === "object") {
                    connectOpts = httpCopyOwnIntoNull(objectCreate(null), options);
                    defineDataProp(connectOpts, "path", ownOpt(options, "socketPath"));
                }
                if (connectOpts && typeof connectOpts === "object") {
                    // The AbortSignal belongs to the ClientRequest, never to
                    // the underlying net.Socket stream options.
                    delete connectOpts.signal;
                }
                return netMod.connect(connectOpts, cb);
            }

            _detachIdleListeners(socket) {
                const cleanup = weakMapGet(this._idleCleanups, socket);
                if (cleanup) {
                    httpWeakMapDelete(this._idleCleanups, socket);
                    cleanup();
                }
            }

            _activeForName(name) {
                const list = this.sockets[name];
                return list ? list.length : 0;
            }

            _totalActiveSockets() {
                let total = 0;
                const keys = objectKeys(this.sockets);
                for (let i = 0; i < keys.length; i++) total += this.sockets[keys[i]].length;
                return total;
            }

            _removeActiveSocket(name, socket) {
                const list = this.sockets[name];
                if (!list) return;
                const idx = list.indexOf(socket);
                if (idx !== -1) list.splice(idx, 1);
                if (list.length === 0) delete this.sockets[name];
            }

            _trackActiveSocket(name, socket) {
                if (name === null || name === undefined || !socket) return;
                if (!this.sockets[name]) this.sockets[name] = [];
                if (!this.sockets[name].includes(socket)) this.sockets[name].push(socket);
                if (httpWeakSetHas(this._activeTracked, socket)) return;
                httpWeakSetAdd(this._activeTracked, socket);
                socket.once("close", () => {
                    this._removeActiveSocket(name, socket);
                    httpWeakSetDelete(this._activeTracked, socket);
                    this._processQueues();
                });
            }

            _prepareSocket(sock, reused) {
                if (!reused && this.keepAlive && typeof sock.setKeepAlive === "function") {
                    sock.setKeepAlive(true, this.keepAliveMsecs);
                }
                if (this.timeout !== undefined && typeof sock.setTimeout === "function") {
                    sock.setTimeout(this.timeout);
                }
            }

            _tryAcquireNow(name, connectFn, poolable) {
                if (poolable && this.keepAlive) {
                    const freeList = this.freeSockets[name];
                    if (arrayIsArray(freeList)) {
                        while (freeList.length > 0) {
                            // "fifo" reuses the OLDEST idle socket (front
                            // of the list); "lifo" reuses the newest (back).
                            const sock = this.scheduling === "fifo"
                                ? httpArrayShiftIntrinsic(freeList)
                                : httpArrayPopIntrinsic(freeList);
                            if (sock) {
                                this._detachIdleListeners(sock);
                                if (!sock.destroyed && sock.readable && sock.writable) {
                                    this._trackActiveSocket(name, sock);
                                    this._prepareSocket(sock, true);
                                    if (freeList.length === 0) delete this.freeSockets[name];
                                    return { socket: sock, reused: true, name };
                                }
                                if (!sock.destroyed) sock.destroy();
                            }
                        }
                        if (freeList.length === 0) delete this.freeSockets[name];
                    }
                }
                if (numberIsFinite(this.maxSockets) && this.maxSockets > 0
                    && this._activeForName(name) >= this.maxSockets) {
                    return null;
                }
                if (numberIsFinite(this.maxTotalSockets) && this.maxTotalSockets > 0
                    && this._totalActiveSockets() >= this.maxTotalSockets) {
                    return null;
                }
                const sock = connectFn();
                this._trackActiveSocket(name, sock);
                this._prepareSocket(sock, false);
                return { socket: sock, reused: false, name };
            }

            _processQueues() {
                let progressed = true;
                while (progressed) {
                    progressed = false;
                    const qnames = objectKeys(this._queues);
                    for (let qi = 0; qi < qnames.length; qi++) {
                        const qname = qnames[qi];
                        const queue = this._queues[qname];
                        if (!queue || queue.length === 0) continue;
                        // Node dequeues pending requests FIFO regardless of
                        // socket scheduling (scheduling only orders
                        // freeSockets reuse in _tryAcquireNow).
                        const entry = httpArrayShiftIntrinsic(queue);
                        let acquired = null;
                        try {
                            acquired = this._tryAcquireNow(entry.name, entry.connect, entry.poolable);
                        } catch (err) {
                            const reqList0 = this.requests[entry.name];
                            if (reqList0) {
                                const ri0 = reqList0.indexOf(entry.request);
                                if (ri0 !== -1) reqList0.splice(ri0, 1);
                                if (reqList0.length === 0) delete this.requests[entry.name];
                            }
                            if (queue.length === 0) delete this._queues[qname];
                            try { entry.request.destroy(err); } catch { /* ignore teardown errors */ }
                            progressed = true;
                            break;
                        }
                        if (!acquired) {
                            queue.splice(0, 0, entry);
                            continue;
                        }
                        const reqList = this.requests[entry.name];
                        if (reqList) {
                            const ri = reqList.indexOf(entry.request);
                            if (ri !== -1) reqList.splice(ri, 1);
                            if (reqList.length === 0) delete this.requests[entry.name];
                        }
                        if (queue.length === 0) delete this._queues[qname];
                        acquired.poolable = entry.poolable;
                        weakMapSet(this._socketPoolable, acquired.socket, entry.poolable);
                        progressed = true;
                        entry.onSocket(acquired);
                        break;
                    }
                }
            }

            _acquireSocket(options, name, connect, request, onSocketAcquired) {
                // The pooling flag and the concurrency-accounting bucket
                // are separate: name === null marks a non-poolable request
                // (never reuse/release into freeSockets), but its sockets
                // still count against the origin bucket from
                // getName(options) so maxSockets/maxTotalSockets apply to
                // keepAlive:false and unhashable-policy (e.g.
                // checkServerIdentity) requests alike (L1).
                const entryPoolable = name !== null;
                let resolvedName;
                if (name === null || name === undefined) resolvedName = this.getName(options);
                else resolvedName = name;
                const connectFn = typeof connect === "function" ? connect : () => this.createConnection(options);
                const acquired = this._tryAcquireNow(resolvedName, connectFn, entryPoolable);
                if (acquired) {
                    acquired.poolable = entryPoolable;
                    weakMapSet(this._socketPoolable, acquired.socket, acquired.poolable);
                    return acquired;
                }
                if (request && typeof onSocketAcquired === "function") {
                    const entry = {
                        request,
                        name: resolvedName,
                        poolable: entryPoolable,
                        connect: connectFn,
                        onSocket: onSocketAcquired,
                    };
                    if (!this._queues[resolvedName]) this._queues[resolvedName] = [];
                    this._queues[resolvedName].push(entry);
                    if (!this.requests[resolvedName]) this.requests[resolvedName] = [];
                    this.requests[resolvedName].push(request);
                    return { socket: null, reused: false, name: resolvedName, queued: true, poolable: entryPoolable };
                }
                const sock = connectFn();
                this._trackActiveSocket(resolvedName, sock);
                this._prepareSocket(sock, false);
                weakMapSet(this._socketPoolable, sock, entryPoolable);
                return { socket: sock, reused: false, name: resolvedName, poolable: entryPoolable };
            }

            _enforceMaxFreeTotal() {
                if (!numberIsFinite(this.maxTotalSockets) || this.maxTotalSockets <= 0) return;
                let totalFree = 0;
                const freeKeys0 = objectKeys(this.freeSockets);
                for (let i = 0; i < freeKeys0.length; i++) totalFree += this.freeSockets[freeKeys0[i]].length;
                while (totalFree > this.maxTotalSockets) {
                    let evicted = false;
                    const freeKeys = objectKeys(this.freeSockets);
                    for (let i = 0; i < freeKeys.length; i++) {
                        const list = this.freeSockets[freeKeys[i]];
                        if (!list || list.length === 0) continue;
                        const victim = httpArrayShiftIntrinsic(list);
                        if (list.length === 0) delete this.freeSockets[freeKeys[i]];
                        this._detachIdleListeners(victim);
                        if (!victim.destroyed) victim.destroy();
                        totalFree -= 1;
                        evicted = true;
                        break;
                    }
                    if (!evicted) break;
                }
            }

            _releaseSocket(name, socket) {
                this._removeActiveSocket(name, socket);
                if (typeof socket?.setTimeout === "function") {
                    socket.setTimeout(0);
                }
                const poolable = name !== null && name !== undefined && weakMapGet(this._socketPoolable, socket) !== false;
                if (poolable && this.keepAlive && socket && !socket.destroyed && socket.readable && socket.writable) {
                    if (!this.freeSockets[name]) this.freeSockets[name] = [];
                    if (this.freeSockets[name].length < this.maxFreeSockets) {
                        const list = this.freeSockets[name];
                        let idleTimer = null;
                        const evict = () => {
                            this._detachIdleListeners(socket);
                            const idx = list.indexOf(socket);
                            if (idx !== -1) list.splice(idx, 1);
                            if (list.length === 0) delete this.freeSockets[name];
                            if (!socket.destroyed) socket.destroy();
                            this._processQueues();
                        };
                        socket.on("data", evict);
                        socket.on("end", evict);
                        socket.on("error", evict);
                        socket.on("close", evict);
                        weakMapSet(this._idleCleanups, socket, () => {
                            socket.removeListener("data", evict);
                            socket.removeListener("end", evict);
                            socket.removeListener("error", evict);
                            socket.removeListener("close", evict);
                            if (idleTimer !== null && timersMod !== null) {
                                timersMod.clearTimeout(idleTimer);
                                idleTimer = null;
                            }
                        });
                        list.push(socket);
                        if (this.timeout !== undefined && this.timeout > 0 && timersMod !== null) {
                            idleTimer = timersMod.setTimeout(evict, this.timeout);
                            if (idleTimer && typeof idleTimer.unref === "function") idleTimer.unref();
                        }
                        this._enforceMaxFreeTotal();
                        this._processQueues();
                        return true;
                    }
                }
                if (socket && !socket.destroyed) {
                    socket.end();
                }
                this._processQueues();
                return false;
            }

            destroy() {
                const queues = this._queues;
                this._queues = objectCreate(null);
                this.requests = objectCreate(null);
                const qnames = objectKeys(queues);
                for (let qi = 0; qi < qnames.length; qi++) {
                    const queue = queues[qnames[qi]];
                    for (let i = 0; i < queue.length; i++) {
                        try { queue[i].request.destroy(); } catch { /* ignore teardown errors */ }
                    }
                }
                const destroyMap = (map) => {
                    const keys = objectKeys(map);
                    for (let i = 0; i < keys.length; i++) {
                        const list = map[keys[i]];
                        for (let j = 0; j < list.length; j++) {
                            list[j].destroy();
                        }
                        delete map[keys[i]];
                    }
                };
                destroyMap(this.freeSockets);
                destroyMap(this.sockets);
            }
        }

        const globalHttpAgent = new Agent({ keepAlive: true });

        function parseHttpRequestArgs(urlOrOpts, optsOrCb, maybeCb, defaultProtocol, defaultPort, defaultAgent) {
            let options = objectCreate(null);
            let cb = null;
            if (typeof urlOrOpts === "string" || urlOrOpts instanceof URL) {
                const u = urlOrOpts instanceof URL ? urlOrOpts : new URL(urlOrOpts);
                options.protocol = u.protocol;
                options.hostname = httpStripBrackets(u.hostname);
                options.port = u.port ? httpNumberCoerce(u.port) : undefined;
                options.path = u.pathname + u.search;
                if (u.username || u.password) {
                    options.auth = `${bootDecodeURIComponent(u.username)}:${bootDecodeURIComponent(u.password)}`;
                }
                if (optsOrCb && typeof optsOrCb === "object") {
                    httpCopyOwnIntoNull(options, optsOrCb);
                    if (typeof maybeCb === "function") cb = maybeCb;
                } else if (typeof optsOrCb === "function") {
                    cb = optsOrCb;
                }
            } else if (urlOrOpts && typeof urlOrOpts === "object") {
                httpCopyOwnIntoNull(options, urlOrOpts);
                if (typeof optsOrCb === "function") cb = optsOrCb;
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "url or options must be provided");
            }

            let protocol = options.protocol || defaultProtocol;
            protocol = stringToLowerCase(stringCoerce(protocol));
            if (protocol !== defaultProtocol) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_PROTOCOL",
                    `Protocol "${protocol}" not supported. Expected "${defaultProtocol}"`,
                );
            }
            options.protocol = protocol;
            options.port = httpNumberCoerce(options.port || (options.protocol === "https:" ? 443 : defaultPort));
            options.host = httpStripBrackets(options.hostname || options.host || "localhost");
            options.hostname = options.host;
            {
                const rawMethod = stringCoerce(options.method || "GET");
                let upper = "";
                for (let i = 0; i < rawMethod.length; i++) {
                    const code = bootStringCharCodeAt(rawMethod, i);
                    upper += stringFromCharCode(code >= 97 && code <= 122 ? code - 32 : code);
                }
                options.method = upper;
            }
            options.path = options.path || "/";
            if (options.agent === undefined) {
                options.agent = defaultAgent;
            }
            return { options, cb };
        }

        class ClientRequest extends OutgoingMessage {
            constructor(urlOrOpts, optsOrCb, maybeCb, defaults) {
                super();
                const cfg = defaults || { protocol: "http:", port: 80, agent: globalHttpAgent };
                const { options, cb } = parseHttpRequestArgs(
                    urlOrOpts,
                    optsOrCb,
                    maybeCb,
                    cfg.protocol,
                    cfg.port,
                    cfg.agent,
                );
                validateHeaderNameFn(options.method, "Method");
                if (httpPathInvalid(options.path)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_CHAR", "Invalid character in request path");
                }

                this.method = options.method;
                this.path = options.path;
                this.host = options.host;
                this.port = options.port;
                this.protocol = options.protocol;
                this.aborted = false;
                this.reusedSocket = false;
                this.maxHeadersCount = options.maxHeadersCount ?? null;
                this._options = options;
                this._responseEmitted = false;
                this._pendingSocketWrites = [];
                this._pendingFinalCallback = null;
                this._queued = false;
                this._socketReleased = false;

                if (options.headers && typeof options.headers === "object") {
                    const keys = objectKeys(options.headers);
                    for (let i = 0; i < keys.length; i++) {
                        this.setHeader(keys[i], options.headers[keys[i]]);
                    }
                }
                if (options.auth && !this.hasHeader("authorization")) {
                    const b64 = host.bufferEncode(host.bufferDecode(options.auth, "utf8"), "base64");
                    this.setHeader("Authorization", `Basic ${b64}`);
                }
                if (options.setHost !== false && !this.hasHeader("host")) {
                    this.setHeader("Host", httpFormatHostHeader(this.host, this.port, this.protocol));
                }
                if (cb) {
                    this.once("response", bindAsyncContinuation(cb));
                }

                const AgentCtor = cfg.agentCtor || Agent;
                const agent = options.agent === false ? new AgentCtor({ keepAlive: false }) : (options.agent || cfg.agent);
                const agentBrand = agent && typeof agent === "object"
                    ? weakMapGet(httpAgentTransports, agent)
                    : undefined;
                if (agentBrand !== undefined) {
                    if (agentBrand !== options.protocol) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_PROTOCOL",
                            `Protocol "${options.protocol}" not supported by agent with protocol "${agentBrand}"`,
                        );
                    }
                } else if (agent && typeof agent.protocol === "string"
                    && stringToLowerCase(agent.protocol) !== options.protocol) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_PROTOCOL",
                        `Protocol "${options.protocol}" not supported by agent with protocol "${agent.protocol}"`,
                    );
                }
                if (cfg.agentCtor && agent !== false && options.agent !== undefined) {
                    // A TLS request must never be handed an HTTP agent's plain TCP transport,
                    // even if its mutable public `protocol` label was rewritten.
                    if (!(agent instanceof cfg.agentCtor) && agentBrand !== options.protocol) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_PROTOCOL",
                            `Protocol "${options.protocol}" requires an HTTPS agent`,
                        );
                    }
                }
                this._agent = agent;
                const acquired = agent._acquireSocket(
                    options,
                    undefined,
                    undefined,
                    this,
                    (acct) => this._onSocketAcquired(acct),
                );
                if (acquired.queued) {
                    this._queued = true;
                    this.socket = null;
                    this._agentKey = acquired.name;
                } else {
                    const acquiredSocket = acquired.socket;
                    const wantTls = options.protocol === "https:";
                    const isTlsSocket = Boolean(acquiredSocket) && isGenuineTlsSocket(acquiredSocket);
                    if (wantTls !== isTlsSocket) {
                        try {
                            if (acquiredSocket && typeof acquiredSocket.destroy === "function") {
                                if (agent && typeof agent._releaseSocket === "function") agent._removeActiveSocket?.(acquired.name, acquiredSocket);
                                acquiredSocket.destroy();
                            }
                        } catch {
                            // Ignore teardown errors for a rejected transport.
                        }
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_PROTOCOL",
                            wantTls
                                ? `Protocol "${options.protocol}" requires a TLS socket`
                                : `Protocol "${options.protocol}" requires a non-TLS socket`,
                        );
                    }
                    this.socket = acquiredSocket;
                    this.reusedSocket = acquired.reused;
                    this._agentKey = acquired.name;
                    if (options.timeout !== undefined) {
                        this.setTimeout(options.timeout);
                    }
                    this._attachSocket(this.socket);
                    const socketToEmit = this.socket;
                    scheduleNextTick(() => {
                        if (!this.destroyed) this.emit("socket", socketToEmit);
                    }, []);
                }
                if (options.signal && typeof options.signal.addEventListener === "function") {
                    const onAbort = () => {
                        if (this.destroyed) return;
                        this.aborted = true;
                        this.emit("abort");
                        const reason = options.signal.reason;
                        this.destroy(reason && typeof reason === "object"
                            ? reason
                            : makeNodeError(makeError, "AbortError", "The operation was aborted"));
                    };
                    // Retained so finish/close/destroy teardown can remove
                    // the listener from a long-lived signal (L2).
                    this._abortSignal = options.signal;
                    this._onAbort = onAbort;
                    if (options.signal.aborted) {
                        scheduleNextTick(onAbort, []);
                    } else {
                        options.signal.addEventListener("abort", onAbort, { once: true });
                    }
                }
            }

            _onSocketAcquired(acquired) {
                this._queued = false;
                const acquiredSocket = acquired ? acquired.socket : null;
                if (this.destroyed) {
                    // Destroyed while queued: release the socket/slot back
                    // to the agent without sending any ghost bytes (M3).
                    try {
                        if (acquiredSocket && this._agent && acquired.poolable
                            && typeof this._agent._releaseSocket === "function") {
                            this._agent._releaseSocket(acquired.name, acquiredSocket);
                        } else if (acquiredSocket && typeof acquiredSocket.destroy === "function") {
                            acquiredSocket.destroy();
                        }
                    } catch {
                        // Ignore teardown errors for a released socket.
                    }
                    this._pendingSocketWrites = [];
                    this._pendingFinalCallback = null;
                    return;
                }
                const wantTls = this.protocol === "https:";
                const isTlsSocket = Boolean(acquiredSocket) && isGenuineTlsSocket(acquiredSocket);
                if (wantTls !== isTlsSocket) {
                    try {
                        if (acquiredSocket && typeof acquiredSocket.destroy === "function") {
                            acquiredSocket.destroy();
                        }
                    } catch {
                        // Ignore teardown errors for a rejected transport.
                    }
                    this.destroy(makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_PROTOCOL",
                        wantTls
                            ? `Protocol "${this.protocol}" requires a TLS socket`
                            : `Protocol "${this.protocol}" requires a non-TLS socket`,
                    ));
                    return;
                }
                this.socket = acquiredSocket;
                this.reusedSocket = acquired.reused;
                this._agentKey = acquired.name;
                if (this._deferredTimeout !== undefined) {
                    this.setTimeout(this._deferredTimeout);
                } else if (this._options.timeout !== undefined) {
                    this.setTimeout(this._options.timeout);
                }
                this._attachSocket(this.socket);
                if (!this.destroyed) {
                    const socketToEmit = this.socket;
                    scheduleNextTick(() => {
                        if (!this.destroyed) this.emit("socket", socketToEmit);
                    }, []);
                }
                const pendingWrites = this._pendingSocketWrites;
                this._pendingSocketWrites = [];
                for (let i = 0; i < pendingWrites.length; i++) {
                    const pending = pendingWrites[i];
                    this._endChunkPending = pending.endChunk;
                    this._writeNow(pending.chunk, pending.encoding, pending.callback);
                }
                if (this._pendingFinalCallback !== null) {
                    const finalCallback = this._pendingFinalCallback;
                    this._pendingFinalCallback = null;
                    this._final(finalCallback);
                }
            }

            _attachSocket(socket) {
                if (socket && typeof socket.setNoDelay === "function") socket.setNoDelay(true);
                const header = createHeaderAccumulator({ maxHeaderSize: this._options.maxHeaderSize });
                let headersParsed = false;
                let incoming = null;
                let mode = "eof";
                let remaining = 0;
                let chunkDecoder = null;
                let finished = false;
                let pendingChunked = null;
                let socketPausedForResponse = false;
                let informationalCount = 0;

                const clearReqTimeout = () => {
                    if (this._socketTimeoutHandler && typeof socket.removeListener === "function") {
                        socket.removeListener("timeout", this._socketTimeoutHandler);
                        this._socketTimeoutHandler = null;
                    }
                    if (this._agentTimeoutHandler && typeof socket.removeListener === "function") {
                        socket.removeListener("timeout", this._agentTimeoutHandler);
                        this._agentTimeoutHandler = null;
                    }
                    if (typeof socket.setTimeout === "function") {
                        socket.setTimeout(0);
                    }
                };

                // An agent-level timeout armed on the socket surfaces as a
                // request 'timeout' event (without destroying the request),
                // matching Node's Agent timeout forwarding.
                if (this._agent && this._agent.timeout !== undefined && this._agent.timeout > 0
                    && this._options.timeout === undefined) {
                    this._agentTimeoutHandler = () => {
                        if (!finished && !this.destroyed) this.emit("timeout");
                    };
                    socket.on("timeout", this._agentTimeoutHandler);
                }

                const pushResponse = (chunk) => {
                    if (!incoming || incoming.destroyed) return false;
                    const more = incoming.push(chunk);
                    if (!more && !socket.destroyed) {
                        if (typeof socket.pause === "function") socket.pause();
                        socketPausedForResponse = true;
                    }
                    return more;
                };

                const feedChunked = (bytes) => {
                    if (!chunkDecoder || !bytes || bytes.length === 0) return;
                    const leftover = chunkDecoder.push(bytes);
                    if (leftover && leftover.length > 0) {
                        pendingChunked = toBuffer(leftover);
                        if (!socket.destroyed && typeof socket.pause === "function") socket.pause();
                        socketPausedForResponse = true;
                    }
                };

                const resumeResponse = () => {
                    if (finished || incoming === null || incoming.destroyed) return;
                    if (pendingChunked !== null) {
                        const next = pendingChunked;
                        pendingChunked = null;
                        feedChunked(next);
                        if (pendingChunked !== null) return;
                    }
                    if (socketPausedForResponse) {
                        socketPausedForResponse = false;
                        if (!socket.destroyed && typeof socket.resume === "function") socket.resume();
                    }
                };

                const finishResponse = (hasTrailing = false) => {
                    if (finished) return;
                    finished = true;
                    socket.removeListener("data", onData);
                    socket.removeListener("end", onEnd);
                    socket.removeListener("error", onError);
                    socket.removeListener("close", onSocketClose);
                    clearReqTimeout();
                    const resumePausedSocket = socketPausedForResponse;
                    pendingChunked = null;
                    socketPausedForResponse = false;
                    if (incoming) {
                        incoming.complete = true;
                        incoming[kResponseResume] = undefined;
                        incoming[kResponseDestroy] = undefined;
                        incoming.push(null);
                    }
                    // A slow consumer may have paused the socket at the high
                    // water mark. Resume before releasing it to a keep-alive
                    // pool so the next response can flow.
                    if (resumePausedSocket && !socket.destroyed && typeof socket.resume === "function") {
                        socket.resume();
                    }
                    const respConnection = incoming ? incoming.headers.connection : "";
                    this._socketReleased = true;
                    let pooled = false;
                    if (!hasTrailing && this._agent && this._agent.keepAlive
                        && !httpConnectionHasToken(respConnection, "close")) {
                        pooled = this._agent._releaseSocket(this._agentKey, socket);
                    }
                    if (!pooled && !socket.destroyed) {
                        // Non-pooled finish: drop the active-socket slot at
                        // once and close gracefully with a bounded timer
                        // (the response is complete) so an unresponsive
                        // peer cannot pin the FD or the maxSockets slot
                        // behind a half-closed socket (L2).
                        if (this._agent && typeof this._agent._removeActiveSocket === "function") {
                            this._agent._removeActiveSocket(this._agentKey, socket);
                        }
                        socket.end();
                        if (timersMod !== null) {
                            const forceTimer = timersMod.setTimeout(() => {
                                if (!socket.destroyed) socket.destroy();
                            }, 250);
                            if (forceTimer && typeof forceTimer.unref === "function") forceTimer.unref();
                        }
                    }
                    // The request lifecycle is over once its response has
                    // been fully delivered; emitting 'close' through
                    // destroy() is safe now that the socket is released.
                    scheduleMicrotask(() => {
                        if (!this.destroyed) this.destroy();
                    });
                };

                let responseFailed = false;
                const failResponse = (err) => {
                    if (responseFailed) return;
                    responseFailed = true;
                    if (!incoming || incoming.destroyed) return;
                    const reason = err || makeNodeError(makeError, "ECONNRESET", "aborted");
                    incoming.aborted = true;
                    incoming.complete = false;
                    incoming[kResponseResume] = undefined;
                    try {
                        incoming.emit("aborted");
                    } catch {
                        // Aborted listeners cannot alter the teardown below.
                    }
                    if (!incoming.destroyed) incoming.destroy(reason);
                };

                const onError = (err) => {
                    const wasFinished = finished;
                    if (!wasFinished && headersParsed && incoming) {
                        failResponse(err);
                    }
                    if (!wasFinished) {
                        finished = true;
                        socket.removeListener("data", onData);
                        socket.removeListener("end", onEnd);
                        socket.removeListener("error", onError);
                        socket.removeListener("close", onSocketClose);
                        clearReqTimeout();
                        pendingChunked = null;
                        socketPausedForResponse = false;
                    }
                    if (!this.destroyed) {
                        this.destroy(err);
                    }
                };

                const abortResponse = () => {
                    if (finished) return;
                    onError(makeNodeError(makeError, "ECONNRESET", "aborted"));
                };

                const onSocketClose = () => {
                    if (finished) return;
                    abortResponse();
                };

                const onEnd = () => {
                    if (!headersParsed) {
                        onError(makeNodeError(makeError, "ECONNRESET", "socket hang up"));
                        return;
                    }
                    if (mode === "length" && remaining > 0) {
                        abortResponse();
                        return;
                    }
                    if (mode === "chunked" && chunkDecoder && !chunkDecoder.complete) {
                        abortResponse();
                        return;
                    }
                    finishResponse();
                };

                const onData = (chunk) => {
                    let bytes = chunk instanceof makeUint8Array ? chunk : toBytes(chunk, "utf8");
                    if (!headersParsed) {
                        for (;;) {
                            header.push(bytes);
                            if (isHeaderOverflow(header)) {
                                onError(makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "HTTP response headers exceed maxHeaderSize"));
                                socket.destroy();
                                return;
                            }
                            if (header.end < 0) return;
                            const joined = header.join();
                            const termEnd = header.end;
                            header.reset();
                            const headText = host.bufferEncode(uint8ViewSlice(joined, 0, termEnd - 3), "latin1");
                            const lines = httpSplit(headText, "\r\n");
                            const statusLine = lines.length > 0 ? lines[0] : "";
                            const headerLines = httpArraySliceIntrinsic(lines, 1);
                            const parsedStatus = httpParseStatusLine(statusLine);
                            if (!parsedStatus) {
                                onError(makeNodeError(makeError, "HPE_INVALID_STATUS", "Invalid HTTP response status line"));
                                socket.destroy();
                                return;
                            }
                            let parsedHeaders;
                            let framing;
                            const statusCode = parsedStatus.statusCode;
                            try {
                                parsedHeaders = parseRawHeaderLines(headerLines);
                                if (this.maxHeadersCount !== null && this.maxHeadersCount !== undefined
                                    && headerLines.length > this.maxHeadersCount) {
                                    throw makeNodeError(makeError, "ERR_HTTP_MAX_HEADERS_COUNT_EXCEEDED", "Response headers exceed maxHeadersCount");
                                }
                                framing = statusCode >= 100 && statusCode < 200
                                    ? { mode: "none", length: 0 }
                                    : resolveFramingMode(parsedHeaders);
                            } catch (e) {
                                onError(e);
                                socket.destroy();
                                return;
                            }
                            const bodyFirst = uint8ViewSlice(joined, termEnd + 1);
                            if (statusCode === 101) {
                                const upgradeIncoming = new IncomingMessage(socket);
                                upgradeIncoming.httpVersion = `${parsedStatus.major}.${parsedStatus.minor}`;
                                upgradeIncoming.httpVersionMajor = httpNumberCoerce(parsedStatus.major);
                                upgradeIncoming.httpVersionMinor = httpNumberCoerce(parsedStatus.minor);
                                upgradeIncoming.statusCode = statusCode;
                                upgradeIncoming.statusMessage = parsedStatus.reason;
                                upgradeIncoming.headers = parsedHeaders.headers;
                                upgradeIncoming.rawHeaders = parsedHeaders.rawHeaders;
                                upgradeIncoming.headersDistinct = parsedHeaders.headersDistinct;
                                upgradeIncoming.complete = true;
                                headersParsed = true;
                                finished = true;
                                socket.removeListener("data", onData);
                                socket.removeListener("end", onEnd);
                                socket.removeListener("error", onError);
                                socket.removeListener("close", onSocketClose);
                                clearReqTimeout();
                                pendingChunked = null;
                                socketPausedForResponse = false;
                                incoming = upgradeIncoming;
                                this._socketReleased = true;
                                if (this.listenerCount("upgrade") > 0) {
                                    this._responseEmitted = true;
                                    this.emit("upgrade", upgradeIncoming, socket, toBuffer(bodyFirst));
                                    return;
                                }
                                // No upgrade owner: never fall through to ordinary
                                // framing or return a switched socket to keep-alive.
                                socket.destroy();
                                if (!this.destroyed) this.destroy();
                                return;
                            }
                            if (statusCode >= 100 && statusCode < 200) {
                                informationalCount += 1;
                                if (informationalCount > 16) {
                                    onError(makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "Too many informational responses"));
                                    socket.destroy();
                                    return;
                                }
                                const info = new IncomingMessage(socket);
                                info.httpVersion = `${parsedStatus.major}.${parsedStatus.minor}`;
                                info.httpVersionMajor = httpNumberCoerce(parsedStatus.major);
                                info.httpVersionMinor = httpNumberCoerce(parsedStatus.minor);
                                info.statusCode = statusCode;
                                info.statusMessage = parsedStatus.reason;
                                info.headers = parsedHeaders.headers;
                                info.rawHeaders = parsedHeaders.rawHeaders;
                                info.headersDistinct = parsedHeaders.headersDistinct;
                                info.complete = true;
                                if (statusCode === 100) this.emit("continue");
                                if (finished || this.destroyed || socket.destroyed) return;
                                this.emit("information", info);
                                if (finished || this.destroyed || socket.destroyed) return;
                                if (bodyFirst.length === 0) return;
                                bytes = bodyFirst;
                                continue;
                            }
                            if (this.method === "CONNECT" && statusCode >= 200 && statusCode < 300) {
                                const connectIncoming = new IncomingMessage(socket);
                                connectIncoming.httpVersion = `${parsedStatus.major}.${parsedStatus.minor}`;
                                connectIncoming.httpVersionMajor = httpNumberCoerce(parsedStatus.major);
                                connectIncoming.httpVersionMinor = httpNumberCoerce(parsedStatus.minor);
                                connectIncoming.statusCode = statusCode;
                                connectIncoming.statusMessage = parsedStatus.reason;
                                connectIncoming.headers = parsedHeaders.headers;
                                connectIncoming.rawHeaders = parsedHeaders.rawHeaders;
                                connectIncoming.headersDistinct = parsedHeaders.headersDistinct;
                                connectIncoming.complete = true;
                                headersParsed = true;
                                finished = true;
                                socket.removeListener("data", onData);
                                socket.removeListener("end", onEnd);
                                socket.removeListener("error", onError);
                                socket.removeListener("close", onSocketClose);
                                clearReqTimeout();
                                pendingChunked = null;
                                socketPausedForResponse = false;
                                incoming = connectIncoming;
                                this._socketReleased = true;
                                if (this.listenerCount("connect") > 0) {
                                    this._responseEmitted = true;
                                    this.emit("connect", connectIncoming, socket, toBuffer(bodyFirst));
                                    return;
                                }
                                socket.destroy();
                                if (!this.destroyed) this.destroy();
                                return;
                            }
                            headersParsed = true;
                            incoming = new IncomingMessage(socket);
                            incoming.httpVersion = `${parsedStatus.major}.${parsedStatus.minor}`;
                            incoming.httpVersionMajor = httpNumberCoerce(parsedStatus.major);
                            incoming.httpVersionMinor = httpNumberCoerce(parsedStatus.minor);
                            incoming.statusCode = statusCode;
                            incoming.statusMessage = parsedStatus.reason;
                            incoming.headers = parsedHeaders.headers;
                            incoming.rawHeaders = parsedHeaders.rawHeaders;
                            incoming.headersDistinct = parsedHeaders.headersDistinct;
                            incoming[kResponseResume] = resumeResponse;
                            incoming[kResponseDestroy] = () => {
                                if (finished) return;
                                finished = true;
                                socket.removeListener("data", onData);
                                socket.removeListener("end", onEnd);
                                socket.removeListener("error", onError);
                                socket.removeListener("close", onSocketClose);
                                clearReqTimeout();
                                pendingChunked = null;
                                socketPausedForResponse = false;
                            };

                            this._responseEmitted = true;
                            this.emit("response", incoming);
                            if (incoming.destroyed || finished) return;

                            if (this.method === "HEAD" || incoming.statusCode === 204 || incoming.statusCode === 304) {
                                finishResponse(bodyFirst.length > 0);
                                return;
                            }
                            if (framing.mode === "chunked") {
                                mode = "chunked";
                                chunkDecoder = createChunkedBodyDecoder(
                                    (c) => pushResponse(c),
                                    (leftover, trailerLines) => {
                                        try { applyTrailersToMessage(incoming, trailerLines); } catch { /* validated by decoder */ }
                                        finishResponse(Boolean(leftover && leftover.length > 0));
                                    },
                                    (err) => onError(err),
                                    this._options.maxHeaderSize,
                                );
                                if (bodyFirst.length > 0) feedChunked(bodyFirst);
                            } else if (framing.mode === "length") {
                                mode = "length";
                                remaining = framing.length;
                                if (remaining === 0) {
                                    finishResponse(bodyFirst.length > 0);
                                } else if (bodyFirst.length > 0) {
                                    const take = uint8ViewSlice(bodyFirst, 0, mathMin(remaining, bodyFirst.length));
                                    remaining -= take.length;
                                    if (take.length > 0) pushResponse(toBuffer(take));
                                    if (remaining === 0) finishResponse(bodyFirst.length > take.length);
                                }
                            } else {
                                mode = "eof";
                                if (bodyFirst.length > 0) {
                                    pushResponse(toBuffer(bodyFirst));
                                }
                            }
                            return;
                        }
                    }

                    if (mode === "chunked") {
                        feedChunked(bytes);
                    } else if (mode === "length") {
                        const take = uint8ViewSlice(bytes, 0, mathMin(remaining, bytes.length));
                        remaining -= take.length;
                        if (take.length > 0) pushResponse(toBuffer(take));
                        if (remaining === 0) finishResponse(bytes.length > take.length);
                    } else {
                        if (bytes.length > 0) pushResponse(toBuffer(bytes));
                    }
                };

                socket.on("data", onData);
                socket.on("end", onEnd);
                socket.on("error", onError);
                socket.on("close", onSocketClose);
            }

            _computeHead(bodyLenHint) {
                // Re-validate at serialization time (M1): a caller that
                // mutated req.method / req.path after construction must
                // fail closed before any header byte is framed.
                validateHeaderNameFn(this.method, "Method");
                if (httpPathInvalid(this.path)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_CHAR", "Invalid character in request path");
                }
                if (!this.hasHeader("connection")) {
                    const keep = this._agent && this._agent.keepAlive && this._agentKey !== null;
                    httpMapSet(this._headers, "connection", keep ? "keep-alive" : "close");
                    httpMapSet(this._headerNames, "connection", "Connection");
                }
                if (this.method !== "GET" && this.method !== "HEAD"
                    && !this.hasHeader("content-length") && !this.hasHeader("transfer-encoding")) {
                    if (bodyLenHint !== undefined) {
                        if (bodyLenHint > 0 || this.method === "POST" || this.method === "PUT" || this.method === "PATCH") {
                            httpMapSet(this._headers, "content-length", stringCoerce(bodyLenHint));
                            httpMapSet(this._headerNames, "content-length", "Content-Length");
                        }
                    } else {
                        httpMapSet(this._headers, "transfer-encoding", "chunked");
                        httpMapSet(this._headerNames, "transfer-encoding", "Transfer-Encoding");
                        this.chunkedEncoding = true;
                    }
                } else if (httpContains(stringToLowerCase(stringCoerce(this.getHeader("transfer-encoding") || "")), "chunked")) {
                    this.chunkedEncoding = true;
                }
                const head = `${this.method} ${this.path} HTTP/1.1\r\n${httpJoin(this._formatHeadersLines(), "\r\n")}\r\n\r\n`;
                this.headersSent = true;
                return head;
            }

            _sendHead(bodyLenHint) {
                if (this.headersSent || !this.socket) return;
                const head = this._computeHead(bodyLenHint);
                if (this.socket && !this.socket.destroyed) {
                    this.socket.write(latin1HeadBytes(head));
                }
            }

            _write(chunk, encoding, callback) {
                if (!this.socket) {
                    this._pendingSocketWrites.push({
                        chunk,
                        encoding,
                        callback,
                        endChunk: this._endChunkPending,
                    });
                    this._endChunkPending = false;
                    return;
                }
                this._writeNow(chunk, encoding, callback);
            }

            _writeNow(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                const endChunk = this._endChunkPending;
                this._endChunkPending = false;
                if (!this.headersSent) {
                    const head = this._computeHead(endChunk ? bytes.length : undefined);
                    if (!this.socket || this.socket.destroyed || !this.socket.writable) {
                        callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket destroyed"));
                        return;
                    }
                    if (bytes.length === 0) {
                        if (endChunk && this.chunkedEncoding) {
                            const combined = coalesceLatin1Write(head, null, this._trailerTerminatorText());
                            if (combined) {
                                this.socket.write(combined, callback);
                                this._chunkTerminatorWritten = true;
                            } else {
                                this.socket.write(latin1HeadBytes(head), callback);
                            }
                        } else {
                            this.socket.write(latin1HeadBytes(head), callback);
                        }
                        return;
                    }
                    if (this.chunkedEncoding) {
                        const prefix = `${httpToHexLower(bytes.length)}\r\n`;
                        const combined = coalesceLatin1Write(head + prefix, bytes, endChunk ? `\r\n${this._trailerTerminatorText()}` : "\r\n");
                        if (combined) {
                            this.socket.write(combined, callback);
                            if (endChunk) this._chunkTerminatorWritten = true;
                        } else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(prefix);
                            this.socket.write(bytes);
                            this.socket.write("\r\n", callback);
                        }
                    } else {
                        const combined = coalesceLatin1Write(head, bytes, null);
                        if (combined) this.socket.write(combined, callback);
                        else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(bytes, callback);
                        }
                    }
                    return;
                }
                if (!this.socket || this.socket.destroyed || !this.socket.writable) {
                    callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket destroyed"));
                    return;
                }
                if (bytes.length === 0) {
                    callback();
                    return;
                }
                if (this.chunkedEncoding) {
                    this.socket.write(`${httpToHexLower(bytes.length)}\r\n`);
                    this.socket.write(bytes);
                    this.socket.write("\r\n", callback);
                } else {
                    this.socket.write(bytes, callback);
                }
            }

            _final(callback) {
                if (!this.socket) {
                    this._pendingFinalCallback = callback;
                    return;
                }
                const canWrite = this.socket && !this.socket.destroyed && this.socket.writable;
                if (!this.headersSent) {
                    const head = this._computeHead(0);
                    if (this.chunkedEncoding && canWrite) {
                        const combined = coalesceLatin1Write(head, null, this._trailerTerminatorText());
                        if (combined) {
                            this.socket.write(combined, callback);
                        } else {
                            this.socket.write(latin1HeadBytes(head));
                            this.socket.write(latin1HeadBytes(this._trailerTerminatorText()), callback);
                        }
                        return;
                    }
                    if (canWrite) {
                        this.socket.write(latin1HeadBytes(head));
                    }
                    callback();
                    return;
                }
                if (this.chunkedEncoding && canWrite) {
                    if (this._chunkTerminatorWritten) {
                        this._chunkTerminatorWritten = false;
                        callback();
                        return;
                    }
                    this.socket.write(latin1HeadBytes(this._trailerTerminatorText()), callback);
                } else {
                    callback();
                }
            }

            abort() {
                if (this.aborted) return;
                this.aborted = true;
                this.emit("abort");
                this.destroy();
            }

            _destroy(err, callback) {
                if (this._socketTimeoutHandler && this.socket && typeof this.socket.removeListener === "function") {
                    this.socket.removeListener("timeout", this._socketTimeoutHandler);
                    this._socketTimeoutHandler = null;
                }
                // L2: never retain the abort listener on a long-lived signal.
                if (this._abortSignal && this._onAbort
                    && typeof this._abortSignal.removeEventListener === "function") {
                    try { this._abortSignal.removeEventListener("abort", this._onAbort); } catch { /* ignore */ }
                }
                this._abortSignal = null;
                this._onAbort = null;
                // M3: a request destroyed while queued must leave the agent
                // queue/request lists so its slot is never spent on a ghost.
                const agent = this._agent;
                if (agent && this._agentKey) {
                    const queue = agent._queues ? agent._queues[this._agentKey] : undefined;
                    if (arrayIsArray(queue)) {
                        for (let i = queue.length - 1; i >= 0; i--) {
                            if (queue[i] && queue[i].request === this) queue.splice(i, 1);
                        }
                        if (queue.length === 0) delete agent._queues[this._agentKey];
                    }
                    const reqList = agent.requests ? agent.requests[this._agentKey] : undefined;
                    if (arrayIsArray(reqList)) {
                        for (let i = reqList.length - 1; i >= 0; i--) {
                            if (reqList[i] === this) reqList.splice(i, 1);
                        }
                        if (reqList.length === 0) delete agent.requests[this._agentKey];
                    }
                    this._queued = false;
                }
                // M3: drop buffered writes/final, failing their callbacks.
                const pendingWrites = this._pendingSocketWrites;
                this._pendingSocketWrites = [];
                if (arrayIsArray(pendingWrites)) {
                    const writeErr = err || makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Request destroyed");
                    for (let i = 0; i < pendingWrites.length; i++) {
                        const cb = pendingWrites[i] && pendingWrites[i].callback;
                        if (typeof cb === "function") {
                            try { cb(writeErr); } catch { /* ignore teardown errors */ }
                        }
                    }
                }
                if (this._pendingFinalCallback !== null) {
                    const finalCb = this._pendingFinalCallback;
                    this._pendingFinalCallback = null;
                    try {
                        finalCb(err || makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Request destroyed"));
                    } catch { /* ignore teardown errors */ }
                }
                if (this.socket && !this._socketReleased && !this.socket.destroyed) {
                    this.socket.destroy();
                }
                callback(err);
            }

            setTimeout(timeout, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
                if (!this.socket) {
                    this._deferredTimeout = timeout;
                    return this;
                }
                if (this._agentTimeoutHandler && typeof this.socket.removeListener === "function") {
                    this.socket.removeListener("timeout", this._agentTimeoutHandler);
                    this._agentTimeoutHandler = null;
                }
                if (this.socket && typeof this.socket.setTimeout === "function") {
                    if (this._socketTimeoutHandler && typeof this.socket.removeListener === "function") {
                        this.socket.removeListener("timeout", this._socketTimeoutHandler);
                    }
                    if (timeout > 0) {
                        this._socketTimeoutHandler = () => this.emit("timeout");
                        this.socket.setTimeout(timeout, this._socketTimeoutHandler);
                    } else {
                        this._socketTimeoutHandler = null;
                        this.socket.setTimeout(0);
                    }
                }
                return this;
            }

            setNoDelay(noDelay = true) {
                if (this.socket && typeof this.socket.setNoDelay === "function") {
                    this.socket.setNoDelay(noDelay);
                }
            }

            setSocketKeepAlive(enable = false, initialDelay = 0) {
                if (this.socket && typeof this.socket.setKeepAlive === "function") {
                    this.socket.setKeepAlive(enable, initialDelay);
                }
            }
        }

        attachHttpConnection = function attachHttpConnectionHandler(server, socket) {
            if (server._httpNoDelay && typeof socket.setNoDelay === "function") socket.setNoDelay(true);
            const header = createHeaderAccumulator({ enforcePendingCap: true, maxHeaderSize: server.maxHeaderSize });
            let activeReq = null;
            let activeRes = null;
            let bodyMode = null;
            let bodyRemaining = 0;
            let chunkDecoder = null;
            let waitingForResFinish = false;
            let pausedForPipeline = false;
            let pausedForBody = false;
            let bodyPending = null;
            let parserStopped = false;
            let sawRequest = false;
            let requestBodyComplete = false;
            let headerTimer = null;
            let requestTimer = null;
            let keepAliveTimer = null;
            let requestsServed = 0;
            let clientErrorEmitted = false;

            function clearHttpTimer(timer) {
                if (timer !== null && timersMod !== null) timersMod.clearTimeout(timer);
                return null;
            }

            function clearConnTimers() {
                headerTimer = clearHttpTimer(headerTimer);
                requestTimer = clearHttpTimer(requestTimer);
                keepAliveTimer = clearHttpTimer(keepAliveTimer);
            }

            function armHttpTimer(callback, ms) {
                if (timersMod === null || !(ms > 0)) return null;
                const timer = timersMod.setTimeout(callback, ms);
                if (timer && typeof timer.unref === "function") timer.unref();
                return timer;
            }

            function refreshConnectionTimers() {
                if (parserStopped || socket.destroyed || httpTopWeakSetHas(httpUpgradedSockets, socket)) {
                    clearConnTimers();
                    socket._httpIdle = false;
                    return;
                }
                const receivingRequestBody = activeReq !== null && !requestBodyComplete;
                if (!receivingRequestBody && activeRes !== null && activeRes.headersSent) {
                    // Response headers are committed and the request body
                    // has fully arrived: requestTimeout must never tear
                    // down a slowly streaming response.
                    clearConnTimers();
                    socket._httpIdle = false;
                    return;
                }
                if (receivingRequestBody) {
                    // requestTimeout bounds receipt of the request body —
                    // including when the handler already sent response
                    // headers (e.g. writeHead + streaming upload) — never
                    // response generation after the body has arrived.
                    headerTimer = clearHttpTimer(headerTimer);
                    keepAliveTimer = clearHttpTimer(keepAliveTimer);
                    socket._httpIdle = false;
                    if (requestTimer === null) {
                        requestTimer = armHttpTimer(() => {
                            requestTimer = null;
                            sendBadRequest(408, "Request Timeout");
                        }, server.requestTimeout);
                    }
                    return;
                }
                if (activeReq !== null || activeRes !== null) {
                    // Headers and body are fully received; a slow application
                    // handler must not receive a 408 while writing its response.
                    clearConnTimers();
                    socket._httpIdle = false;
                    return;
                }
                const awaitingHeaders = header.end < 0;
                socket._httpIdle = awaitingHeaders && header.length === 0;
                if (awaitingHeaders) {
                    if (sawRequest && header.length === 0) {
                        requestTimer = clearHttpTimer(requestTimer);
                        headerTimer = clearHttpTimer(headerTimer);
                        if (keepAliveTimer === null) {
                            keepAliveTimer = armHttpTimer(() => {
                                keepAliveTimer = null;
                                if (!socket.destroyed) socket.destroy();
                            }, server.keepAliveTimeout);
                        }
                    } else {
                        keepAliveTimer = clearHttpTimer(keepAliveTimer);
                        if (headerTimer === null) {
                            headerTimer = armHttpTimer(() => {
                                headerTimer = null;
                                sendBadRequest(408, "Request Timeout");
                            }, server.headersTimeout);
                        }
                        if (header.length > 0 && requestTimer === null) {
                            requestTimer = armHttpTimer(() => {
                                requestTimer = null;
                                sendBadRequest(408, "Request Timeout");
                            }, server.requestTimeout);
                        } else if (header.length === 0) {
                            requestTimer = clearHttpTimer(requestTimer);
                        }
                    }
                } else {
                    headerTimer = clearHttpTimer(headerTimer);
                    keepAliveTimer = clearHttpTimer(keepAliveTimer);
                    requestTimer = clearHttpTimer(requestTimer);
                }
            }

            function onServerSocketTimeout() {
                if (socket.destroyed) return;
                const serverHasListener = server.listenerCount("timeout") > 0;
                // Our own listener is always attached; any additional socket
                // listener owns the connection.
                const socketHasListener = socket.listenerCount("timeout") > 1;
                if (serverHasListener) server.emit("timeout", socket);
                if (!serverHasListener && !socketHasListener && !socket.destroyed) {
                    socket.destroy();
                }
            }

            function pauseForPipeline() {
                if (!pausedForPipeline && !parserStopped && !socket.destroyed && typeof socket.pause === "function") {
                    pausedForPipeline = true;
                    socket.pause();
                }
            }

            function resumeFromPipeline() {
                if (pausedForPipeline && !parserStopped && !socket.destroyed && typeof socket.resume === "function") {
                    pausedForPipeline = false;
                    if (!pausedForBody) socket.resume();
                }
            }

            function pushRequestBody(chunk) {
                if (activeReq.destroyed) {
                    if (!socket.destroyed) socket.destroy();
                    return false;
                }
                if (activeReq.push(chunk)) return true;
                if (activeReq.destroyed) {
                    if (!socket.destroyed) socket.destroy();
                    return false;
                }
                pausedForBody = true;
                socket.pause();
                return false;
            }

            function feedChunked(bytes) {
                const decoder = chunkDecoder;
                const remaining = decoder.push(bytes);
                if (pausedForBody && chunkDecoder === decoder) bodyPending = remaining;
            }

            function feedFixed(bytes) {
                const take = mathMin(bodyRemaining, bytes.length);
                bodyRemaining -= take;
                if (bodyRemaining === 0) {
                    if (take > 0) activeReq.push(toBuffer(uint8ViewSlice(bytes, 0, take)));
                    finishRequestBody(uint8ViewSlice(bytes, take));
                } else if (take > 0) {
                    pushRequestBody(toBuffer(uint8ViewSlice(bytes, 0, take)));
                }
            }

            function readRequestBody(req) {
                if (!pausedForBody || activeReq !== req || parserStopped || socket.destroyed) return;
                pausedForBody = false;
                const pending = bodyPending;
                bodyPending = null;
                if (pending?.length > 0) feedChunked(pending);
                if (!pausedForBody && !pausedForPipeline && !parserStopped && !socket.destroyed) socket.resume();
            }

            function abortActiveRequest() {
                clearConnTimers();
                if (activeReq === null) return false;
                const req = activeReq;
                parserStopped = true;
                activeReq = null;
                activeRes = null;
                req[kRequestBodyRead] = undefined;
                bodyMode = null;
                chunkDecoder = null;
                bodyPending = null;
                header.reset();
                req.aborted = true;
                try {
                    req.emit("aborted");
                } finally {
                    req.destroy();
                    socket.destroy();
                }
                return true;
            }

            function failPendingOverflow() {
                if (parserStopped) return;
                clearConnTimers();
                parserStopped = true;
                pausedForPipeline = false;
                waitingForResFinish = false;
                header.reset();
                activeReq = null;
                activeRes = null;
                bodyMode = null;
                chunkDecoder = null;
                if (!socket.destroyed) socket.destroy();
            }

            function sendBadRequest(status, msg, err) {
                if (parserStopped) return;
                const responseHeadersSent = activeRes !== null && activeRes.headersSent;
                // Capture before nulling (M4): an in-flight request that a
                // handler is iterating (`for await (const c of req)`) must
                // be aborted/destroyed, never left hanging on a dead parser.
                const capturedReq = activeReq;
                const abortCapturedReq = () => {
                    if (capturedReq && !capturedReq.destroyed) {
                        capturedReq.aborted = true;
                        capturedReq[kRequestBodyRead] = undefined;
                        try { capturedReq.emit("aborted"); } catch { /* ignore listener errors */ }
                        // sendBadRequest owns socket teardown (or a
                        // clientError listener does); destroying the
                        // request must not race it via the socket hook.
                        capturedReq.complete = true;
                        try {
                            capturedReq.destroy(err || makeNodeError(makeError, "ECONNRESET", "aborted"));
                        } catch { /* ignore teardown errors */ }
                    }
                };
                clearConnTimers();
                parserStopped = true;
                pausedForPipeline = false;
                waitingForResFinish = false;
                header.reset();
                activeReq = null;
                activeRes = null;
                bodyMode = null;
                chunkDecoder = null;
                if (socket.destroyed) {
                    abortCapturedReq();
                    return;
                }
                if (!clientErrorEmitted && server.listenerCount("clientError") > 0) {
                    clientErrorEmitted = true;
                    const clientErr = err || makeNodeError(
                        makeError,
                        status === 431 ? "HPE_HEADER_OVERFLOW" : "HPE_INVALID_REQUEST_LINE",
                        `${status} ${msg}`,
                    );
                    try {
                        server.emit("clientError", clientErr, socket);
                    } catch {
                        if (!socket.destroyed) socket.destroy();
                    }
                    // A clientError listener owns the socket from here
                    // (Node semantics): skip the default response.
                    abortCapturedReq();
                    return;
                }
                if (responseHeadersSent || socket.writable === false) {
                    // Never write a second response once headers are on the
                    // wire; a non-writable socket is already gone.
                    abortCapturedReq();
                    socket.destroy();
                    return;
                }
                const finish = () => {
                    abortCapturedReq();
                    if (!socket.destroyed) socket.destroy();
                };
                // Bounded teardown: a peer that stops reading must never keep
                // the socket pinned behind a pending 408 write.
                const forceTimer = armHttpTimer(finish, 500);
                const done = () => {
                    if (forceTimer !== null && timersMod !== null) timersMod.clearTimeout(forceTimer);
                    finish();
                };
                try {
                    socket.write(
                        `HTTP/1.1 ${status} ${msg}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`,
                        done,
                    );
                } catch {
                    if (forceTimer !== null && timersMod !== null) timersMod.clearTimeout(forceTimer);
                    finish();
                }
            }

            function finishRequestBody(leftover, trailerLines) {
                requestBodyComplete = true;
                if (activeReq) {
                    try { applyTrailersToMessage(activeReq, trailerLines); } catch { /* validated by decoder */ }
                    activeReq[kRequestBodyRead] = undefined;
                    activeReq.complete = true;
                    activeReq.push(null);
                }
                activeReq = null;
                bodyMode = null;
                chunkDecoder = null;
                header.reset();
                if (leftover && leftover.length > 0) {
                    header.push(leftover);
                }
                if (header.pendingOverflow) {
                    failPendingOverflow();
                    return;
                }
                if (activeRes && activeRes.writableFinished) {
                    const keep = activeRes.shouldKeepAlive;
                    activeRes = null;
                    if (!keep) {
                        parserStopped = true;
                        pausedForPipeline = false;
                        header.reset();
                    } else {
                        if (header.length > 0) {
                            processBuffer();
                        }
                        if (!parserStopped && !socket.destroyed && !(activeRes !== null && header.end >= 0)) {
                            resumeFromPipeline();
                        }
                    }
                    refreshConnectionTimers();
                } else {
                    waitingForResFinish = true;
                    if (activeRes !== null && (header.end >= 0 || isHeaderOverflow(header))) {
                        pauseForPipeline();
                    }
                    refreshConnectionTimers();
                }
            }

            function processBuffer() {
                while (!parserStopped && !socket.destroyed && activeReq === null && activeRes === null) {
                    if (isHeaderOverflow(header)) {
                        sendBadRequest(431, "Request Header Fields Too Large", makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "HTTP request headers exceed maxHeaderSize"));
                        return;
                    }
                    if (header.end < 0) {
                        return;
                    }
                    const joined = header.join();
                    const termEnd = header.end;
                    header.reset();
                    const headText = host.bufferEncode(uint8ViewSlice(joined, 0, termEnd - 3), "latin1");
                    const lines = httpSplit(headText, "\r\n");
                    const reqLine = lines.length > 0 ? lines[0] : "";
                    const headerLines = httpArraySliceIntrinsic(lines, 1);
                    const parsedLine = httpParseRequestLine(reqLine);
                    if (!parsedLine) {
                        sendBadRequest(400, "Bad Request", makeNodeError(makeError, "HPE_INVALID_REQUEST_LINE", "Invalid HTTP request line"));
                        return;
                    }
                    let parsed;
                    let framing;
                    let upgrade;
                    try {
                        parsed = parseRawHeaderLines(headerLines);
                        if (server.maxHeadersCount !== null && server.maxHeadersCount !== undefined
                            && headerLines.length > server.maxHeadersCount) {
                            throw makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "HTTP request headers exceed maxHeadersCount");
                        }
                        // CONNECT framing is validated like every other
                        // method (never skipped), then rejected below.
                        framing = resolveFramingMode(parsed);
                        if (parsedLine.method === "CONNECT"
                            && (hasOwn(parsed.headers, "content-length") || hasOwn(parsed.headers, "transfer-encoding"))) {
                            throw makeNodeError(makeError, "HPE_UNEXPECTED_CONTENT_LENGTH", "CONNECT request must not carry Content-Length or Transfer-Encoding");
                        }
                        upgrade = wantsUpgrade(parsed.headers);
                    } catch (parseErr) {
                        sendBadRequest(400, "Bad Request", parseErr);
                        return;
                    }

                    const httpVersion = `${parsedLine.major}.${parsedLine.minor}`;
                    if (httpVersion === "1.1") {
                        // RFC 9112 §3.2: duplicated Host fields are a 400,
                        // never comma-joined into an ambiguous authority.
                        const distinctHost = parsed.headersDistinct ? parsed.headersDistinct.host : undefined;
                        if (arrayIsArray(distinctHost) && distinctHost.length > 1) {
                            sendBadRequest(400, "Bad Request", makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Duplicate Host header"));
                            return;
                        }
                    }
                    if (server.requireHostHeader !== false && httpVersion === "1.1") {
                        const hostVal = parsed.headers.host;
                        if (typeof hostVal !== "string" || httpTrimOws(hostVal) === "") {
                            sendBadRequest(400, "Bad Request", makeNodeError(makeError, "HPE_MISSING_HOST_HEADER", "HTTP/1.1 request missing Host header"));
                            return;
                        }
                    }
                    if (upgrade && (httpVersion !== "1.1" || framing.mode === "chunked" || framing.length > 0)) {
                        sendBadRequest(400, "Bad Request");
                        return;
                    }
                    let expectKind = null;
                    const expectRaw = parsed.headers["expect"];
                    if (typeof expectRaw === "string") {
                        const expectVal = stringToLowerCase(httpTrimOws(expectRaw));
                        if (expectVal === "100-continue") expectKind = "continue";
                        else if (expectVal.length > 0) expectKind = "other";
                    }
                    if (expectKind === "other" && server.listenerCount("checkExpectation") === 0) {
                        sendBadRequest(417, "Expectation Failed");
                        return;
                    }
                    sawRequest = true;
                    requestBodyComplete = false;
                    const IncomingCtor = typeof server._httpIncomingMessageCtor === "function"
                        ? server._httpIncomingMessageCtor
                        : IncomingMessage;
                    const req = new IncomingCtor(socket);
                    // Internal error sink (mirrors the ServerResponse sink
                    // below): parser-driven aborts destroy the request with
                    // an error; user 'error' listeners still observe it,
                    // but a handler with none must not crash the process.
                    req.on("error", () => {});
                    req.method = parsedLine.method;
                    req.url = parsedLine.target;
                    req.httpVersion = httpVersion;
                    req.httpVersionMajor = parsedLine.major;
                    req.httpVersionMinor = parsedLine.minor;
                    req.headers = parsed.headers;
                    req.rawHeaders = parsed.rawHeaders;
                    req.headersDistinct = parsed.headersDistinct;

                    const bodyStart = uint8ViewSlice(joined, termEnd + 1);
                    if (parsedLine.method === "CONNECT") {
                        clearConnTimers();
                        parserStopped = true;
                        pausedForPipeline = false;
                        pausedForBody = false;
                        socket.removeListener("data", onData);
                        socket.removeListener("end", onEnd);
                        socket.removeListener("close", abortActiveRequest);
                        socket.removeListener("error", onSocketError);
                        socket.removeListener("timeout", onServerSocketTimeout);
                        if (typeof socket.setTimeout === "function") socket.setTimeout(0);
                        if (server.listenerCount("connect") === 0) {
                            socket.destroy();
                            return;
                        }
                        req.complete = true;
                        req.push(null);
                        httpTopWeakSetAdd(httpUpgradedSockets, socket);
                        socket.pause();
                        server.emit("connect", req, socket, toBuffer(bodyStart));
                        return;
                    }
                    if (upgrade) {
                        // Nothing after the header boundary belongs to the HTTP parser.
                        // In particular, head may contain raw protocol bytes, not text.
                        clearConnTimers();
                        parserStopped = true;
                        pausedForPipeline = false;
                        pausedForBody = false;
                        socket.removeListener("data", onData);
                        socket.removeListener("end", onEnd);
                        socket.removeListener("close", abortActiveRequest);
                        socket.removeListener("error", onSocketError);
                        socket.removeListener("timeout", onServerSocketTimeout);
                        if (typeof socket.setTimeout === "function") socket.setTimeout(0);
                        if (server.listenerCount("upgrade") === 0) {
                            socket.destroy();
                            return;
                        }
                        req.upgrade = true;
                        req.complete = true;
                        req.push(null);
                        // Clear explicit flow without draining pending bytes. A data
                        // listener, read(), or resume() from the new owner can take over.
                        httpTopWeakSetAdd(httpUpgradedSockets, socket);
                        socket.pause();
                        server.emit("upgrade", req, socket, toBuffer(bodyStart));
                        return;
                    }

                    req[kRequestBodyRead] = () => readRequestBody(req);
                    const ServerResponseCtor = typeof server._httpServerResponseCtor === "function"
                        ? server._httpServerResponseCtor
                        : ServerResponse;
                    const res = new ServerResponseCtor(req);
                    // Internal error sink (mirrors Node): response write
                    // failures after a peer reset route through the socket
                    // error handler instead of emitting an unhandled
                    // "error" on the response when no user listener exists.
                    res.on("error", (err) => onSocketError(err));
                    requestsServed += 1;
                    if (server.maxRequestsPerSocket > 0 && requestsServed >= server.maxRequestsPerSocket) {
                        res.shouldKeepAlive = false;
                    }
                    res._onHeadersSent = () => {
                        if (activeRes === res) refreshConnectionTimers();
                    };
                    activeReq = req;
                    activeRes = res;
                    waitingForResFinish = false;

                    res.once("finish", () => {
                        if (activeReq === req && req.readableFlowing === null) req.resume();
                        if (waitingForResFinish && activeRes === res) {
                            const keep = res.shouldKeepAlive;
                            activeRes = null;
                            waitingForResFinish = false;
                            if (!keep) {
                                parserStopped = true;
                                pausedForPipeline = false;
                                header.reset();
                            } else {
                                if (header.length > 0) {
                                    processBuffer();
                                }
                                if (!parserStopped && !socket.destroyed && !(activeRes !== null && header.end >= 0)) {
                                    resumeFromPipeline();
                                }
                            }
                            refreshConnectionTimers();
                        }
                    });

                    let requestEvent = "request";
                    if (expectKind === "continue") {
                        if (server.listenerCount("checkContinue") > 0) {
                            requestEvent = "checkContinue";
                        } else {
                            res.writeContinue();
                        }
                    } else if (expectKind === "other") {
                        requestEvent = "checkExpectation";
                    }
                    server.emit(requestEvent, req, res);

                    if (framing.mode === "chunked") {
                        bodyMode = "chunked";
                        chunkDecoder = createChunkedBodyDecoder(
                            pushRequestBody,
                            (leftover, trailerLines) => finishRequestBody(leftover, trailerLines),
                            (chunkErr) => sendBadRequest(400, "Bad Request", chunkErr),
                            server.maxHeaderSize,
                        );
                        if (bodyStart.length > 0) feedChunked(bodyStart);
                        if (activeReq !== null) return;
                    } else if (framing.mode === "length") {
                        bodyMode = "length";
                        bodyRemaining = framing.length;
                        feedFixed(bodyStart);
                        if (activeReq !== null) return;
                    } else {
                        finishRequestBody(bodyStart);
                    }
                }
            }

            function onData(chunk) {
                if (parserStopped) return;
                const bytes = chunk instanceof makeUint8Array ? chunk : toBytes(chunk, "utf8");
                if (activeReq === null) {
                    header.push(bytes);
                    if (header.pendingOverflow) {
                        failPendingOverflow();
                        return;
                    }
                    if (activeRes === null) {
                        if (isHeaderOverflow(header)) {
                            sendBadRequest(431, "Request Header Fields Too Large", makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "HTTP request headers exceed maxHeaderSize"));
                            return;
                        }
                        processBuffer();
                        if (!parserStopped && !socket.destroyed && !(activeRes !== null && header.end >= 0)) {
                            resumeFromPipeline();
                        }
                    } else if (header.end >= 0 || isHeaderOverflow(header)) {
                        pauseForPipeline();
                    }
                } else if (bodyMode === "chunked") {
                    feedChunked(bytes);
                } else if (bodyMode === "length") {
                    feedFixed(bytes);
                }
                refreshConnectionTimers();
            }

            let errorHandled = false;
            function onSocketError(err) {
                clearConnTimers();
                const alreadyResponded = parserStopped || (activeRes !== null && activeRes.headersSent);
                if (!abortActiveRequest()) {
                    parserStopped = true;
                    pausedForPipeline = false;
                    pausedForBody = false;
                    waitingForResFinish = false;
                    activeRes = null;
                    bodyMode = null;
                    chunkDecoder = null;
                    bodyPending = null;
                    header.reset();
                }
                if (errorHandled) return;
                errorHandled = true;
                if (!clientErrorEmitted && server.listenerCount("clientError") > 0) {
                    clientErrorEmitted = true;
                    server.emit("clientError", err, socket);
                } else if (!socket.destroyed) {
                    if (
                        alreadyResponded
                        || !socket.writable
                        || (err && (err.code === "ECONNRESET" || err.code === "EPIPE" || err.code === "ECONNABORTED"))
                    ) {
                        socket.destroy();
                    } else {
                        socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n", () => {
                            if (!socket.destroyed) socket.destroy();
                        });
                    }
                }
            }

            function onEnd() {
                clearConnTimers();
                if (!abortActiveRequest() && activeRes === null && !socket.destroyed) {
                    if (header.length > 0) socket.destroy();
                    else socket.end();
                }
            }
            socket.on("data", onData);
            socket.on("end", onEnd);
            socket.on("close", abortActiveRequest);
            socket.on("error", onSocketError);
            socket.on("timeout", onServerSocketTimeout);
            if (server.timeout > 0 && typeof socket.setTimeout === "function") {
                socket.setTimeout(server.timeout);
            }
            refreshConnectionTimers();
        };

        class HttpServer extends netMod.Server {
            constructor(options, requestListener) {
                let opts = {};
                let listener = requestListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                super(opts);
                this._httpNoDelay = ownOpt(opts, "noDelay") !== false;
                this.timeout = 0;
                const keepAliveTimeout = ownOpt(opts, "keepAliveTimeout");
                const headersTimeout = ownOpt(opts, "headersTimeout");
                const requestTimeout = ownOpt(opts, "requestTimeout");
                this.keepAliveTimeout = keepAliveTimeout === undefined ? 5000 : httpNumberCoerce(keepAliveTimeout);
                this.headersTimeout = headersTimeout === undefined ? 60000 : httpNumberCoerce(headersTimeout);
                this.requestTimeout = requestTimeout === undefined ? 300000 : httpNumberCoerce(requestTimeout);
                this.maxHeadersCount = ownOpt(opts, "maxHeadersCount") ?? null;
                this.requireHostHeader = ownOpt(opts, "requireHostHeader") !== false;
                this.maxRequestsPerSocket = ownOpt(opts, "maxRequestsPerSocket") ?? 0;
                {
                    const maxHeaderSizeOpt = ownOpt(opts, "maxHeaderSize");
                    this.maxHeaderSize = maxHeaderSizeOpt === undefined ? HTTP_MAX_HEADER_SIZE : httpNumberCoerce(maxHeaderSizeOpt);
                }
                this._httpIncomingMessageCtor = ownOpt(opts, "IncomingMessage");
                this._httpServerResponseCtor = ownOpt(opts, "ServerResponse");
                if (typeof listener === "function") {
                    // Do not freeze a createServer-time ALS snapshot. request listeners
                    // run in the accept/data continuation that emits "request".
                    this.on("request", listener);
                }
                this.on("connection", (socket) => {
                    attachHttpConnection(this, socket);
                });
            }

            setTimeout(msecs = 120000, callback) {
                this.timeout = msecs;
                if (typeof callback === "function") {
                    this.on("timeout", callback);
                }
                if (this._connections) {
                    httpSetForEach(this._connections, (socket) => {
                        if (socket && typeof socket.setTimeout === "function") {
                            socket.setTimeout(msecs);
                        }
                    });
                }
                return this;
            }

            closeAllConnections() {
                closeAllHttpConnections(this);
            }

            closeIdleConnections() {
                closeIdleHttpConnections(this);
            }

            [Symbol.asyncDispose]() {
                return new Promise((resolve) => {
                    try {
                        this.close(() => resolve());
                    } catch {
                        resolve();
                    }
                });
            }

            close(cb) {
                httpSetForEach(this._connections, (socket) => {
                    if (socket._httpIdle) socket.destroy();
                });
                return super.close(cb);
            }
        }

        function httpCreateServerFn(options, requestListener) {
            return new HttpServer(options, requestListener);
        }

        function httpRequestFn(urlOrOpts, optsOrCb, maybeCb) {
            return new ClientRequest(urlOrOpts, optsOrCb, maybeCb, {
                protocol: "http:",
                port: 80,
                agent: globalHttpAgent,
            });
        }

        function httpGetFn(urlOrOpts, optsOrCb, maybeCb) {
            const req = httpRequestFn(urlOrOpts, optsOrCb, maybeCb);
            req.end();
            return req;
        }

        httpMod = objectFreeze({
            Agent,
            ClientRequest,
            IncomingMessage,
            METHODS: HTTP_METHODS,
            OutgoingMessage,
            STATUS_CODES: HTTP_STATUS_CODES,
            Server: HttpServer,
            ServerResponse,
            createServer: httpCreateServerFn,
            get: httpGetFn,
            globalAgent: globalHttpAgent,
            maxHeaderSize: HTTP_MAX_HEADER_SIZE,
            request: httpRequestFn,
            validateHeaderName: validateHeaderNameFn,
            validateHeaderValue: validateHeaderValueFn,
        });
    }
