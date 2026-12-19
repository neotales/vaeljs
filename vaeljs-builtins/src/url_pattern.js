    // WHATWG URLPattern with a bounded linear-time Thompson NFA matcher.
    // User-supplied pattern text and custom pattern groups are never handed
    // to the host regular-expression engine: each component is tokenized,
    // parsed into parts, translated to a small graph program, and matched
    // with a Pike-style priority simulation whose work is linear in the
    // input length times the (bounded) program size.
    function createUrlPattern(URLCtor) {
        const upFromCodePoint = String.fromCodePoint;
        const upBoolean = Boolean;
        const upGetPrototypeOf = Object.getPrototypeOf;
        const upStringLastIndexOf = fnCallBind(String.prototype.lastIndexOf);
        const upInt32Array = Int32Array;
        const upSymbolToStringTag = Symbol.toStringTag;

        const UP_MAX_PATTERN_LENGTH = 8192;
        const UP_MAX_INPUT_LENGTH = 65536;
        const UP_MAX_PARTS = 512;
        const UP_MAX_GROUPS = 256;
        const UP_MAX_NFA_STATES = 4096;
        const UP_MAX_QUANTIFIER_REPEAT = 256;
        const UP_MAX_REGEX_DEPTH = 32;
        const UP_MAX_CLASS_RANGES = 128;
        const UP_MAX_CLASS_DEPTH = 8;
        const UP_MAX_NFA_WORK = 8192;
        const UP_MAX_MATCH_STEPS = 2_000_000;
        const UP_MAX_TOTAL_GROUPS = 256;
        const UP_MAX_TOTAL_NFA_STATES = 8192;
        const UP_MAX_TOTAL_INPUT_LENGTH = 65536;
        const UP_MAX_COMPILE_DEPTH = 40;
        const UP_SPECIAL_SCHEMES = ["ftp", "file", "http", "https", "ws", "wss"];
        const UP_COMPONENTS = ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"];

        const OP_CHAR = 0;
        const OP_CLASS = 1;
        const OP_DOT = 2;
        const OP_ANY = 3;
        const OP_SPLIT = 4;
        const OP_JMP = 5;
        const OP_SAVE = 6;
        const OP_MATCH = 7;
        const OP_ASSERT_START = 8;
        const OP_ASSERT_END = 9;
        const OP_ASSERT_WORDB = 10;

        const PRED_DIGIT = 1;
        const PRED_NOT_DIGIT = 2;
        const PRED_WORD = 3;
        const PRED_NOT_WORD = 4;
        const PRED_SPACE = 5;
        const PRED_NOT_SPACE = 6;

        function upTypeError(message) {
            return new makeTypeError(message);
        }

        function upRangeError(message) {
            return new makeRangeError(message);
        }

        function apush(arr, value) {
            defineDataProp(arr, arr.length, value);
        }

        function cpLength(cp) {
            return cp > 0xffff ? 2 : 1;
        }

        function isDigitCp(cp) {
            return cp >= 0x30 && cp <= 0x39;
        }

        function isAsciiLetterCp(cp) {
            return (cp >= 0x41 && cp <= 0x5a) || (cp >= 0x61 && cp <= 0x7a);
        }

        function isHexCp(cp) {
            return isDigitCp(cp)
                || (cp >= 0x41 && cp <= 0x46)
                || (cp >= 0x61 && cp <= 0x66);
        }

        function hexValueCp(cp) {
            if (isDigitCp(cp)) return cp - 0x30;
            if (cp >= 0x41 && cp <= 0x46) return cp - 0x41 + 10;
            return cp - 0x61 + 10;
        }

        function isWordCp(cp) {
            return isAsciiLetterCp(cp) || isDigitCp(cp) || cp === 0x5f;
        }

        function isSpaceCp(cp) {
            if (cp >= 0x09 && cp <= 0x0d) return true;
            if (cp === 0x20 || cp === 0xa0 || cp === 0x1680) return true;
            if (cp >= 0x2000 && cp <= 0x200a) return true;
            return cp === 0x2028 || cp === 0x2029 || cp === 0x202f
                || cp === 0x205f || cp === 0x3000 || cp === 0xfeff;
        }

        function predMatches(code, cp) {
            if (code === PRED_DIGIT) return isDigitCp(cp);
            if (code === PRED_NOT_DIGIT) return !isDigitCp(cp);
            if (code === PRED_WORD) return isWordCp(cp);
            if (code === PRED_NOT_WORD) return !isWordCp(cp);
            if (code === PRED_SPACE) return isSpaceCp(cp);
            return !isSpaceCp(cp);
        }

        function isValidNameCp(cp, first) {
            if (cp < 0x80) {
                if (isAsciiLetterCp(cp) || cp === 0x5f || cp === 0x24) return true;
                if (!first && isDigitCp(cp)) return true;
                return false;
            }
            if (cp === 0x200c || cp === 0x200d || cp === 0xfeff) return !first;
            if (cp >= 0x2000 && cp <= 0x2fff) return false;
            if (cp >= 0x3000 && cp <= 0x303f) return false;
            if (cp === 0xa0 || cp === 0x1680 || cp === 0x180e || cp === 0x2028
                || cp === 0x2029 || cp === 0x202f || cp === 0x205f || cp === 0x3000
                || cp === 0xfffe || cp === 0xffff) return false;
            if (cp >= 0x1f000) return false;
            return true;
        }

        function firstCpOf(str) {
            return str.length > 0 ? stringCodePointAt(str, 0) : -1;
        }

        // Replace lone surrogates with U+FFFD (USVString conversion). The
        // length cap is checked before scanning so oversized inputs fail
        // without an unbounded surrogate scan.
        function sanitizeUsv(str, maxLen) {
            if (maxLen !== undefined && str.length > maxLen) {
                throw upRangeError("URLPattern input exceeds maximum length");
            }
            const len = str.length;
            let out = "";
            let chunkStart = 0;
            for (let i = 0; i < len; i += 1) {
                const code = stringCharCodeAt(str, i);
                if (code < 0xd800 || code > 0xdfff) continue;
                if (code <= 0xdbff && i + 1 < len) {
                    const next = stringCharCodeAt(str, i + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        i += 1;
                        continue;
                    }
                }
                out += stringSlice(str, chunkStart, i) + "\ufffd";
                chunkStart = i + 1;
            }
            if (chunkStart === 0) return str;
            return out + stringSlice(str, chunkStart);
        }

        function toUsvString(value, maxLen) {
            if (typeof value === "string") return sanitizeUsv(value, maxLen);
            if (typeof value === "symbol") {
                throw upTypeError("URLPattern value must be a string");
            }
            return sanitizeUsv(stringCoerce(value), maxLen);
        }

        function stripTabsAndNewlines(str) {
            const len = str.length;
            let out = "";
            let chunkStart = 0;
            for (let i = 0; i < len; i += 1) {
                const code = stringCharCodeAt(str, i);
                if (code === 9 || code === 10 || code === 13) {
                    if (chunkStart < i) out += stringSlice(str, chunkStart, i);
                    chunkStart = i + 1;
                }
            }
            if (chunkStart === 0) return str;
            if (chunkStart < len) out += stringSlice(str, chunkStart);
            return out;
        }

        function escapePatternString(str) {
            let out = "";
            for (let i = 0; i < str.length; i += 1) {
                const ch = stringSlice(str, i, i + 1);
                if (ch === "+" || ch === "*" || ch === "?" || ch === ":" || ch === "{"
                    || ch === "}" || ch === "(" || ch === ")" || ch === "\\") {
                    out += "\\";
                }
                out += ch;
            }
            return out;
        }

        function escapeRegexpString(str) {
            let out = "";
            for (let i = 0; i < str.length; i += 1) {
                const ch = stringSlice(str, i, i + 1);
                if (ch === "." || ch === "+" || ch === "*" || ch === "?" || ch === "^"
                    || ch === "$" || ch === "{" || ch === "}" || ch === "(" || ch === ")"
                    || ch === "[" || ch === "]" || ch === "|" || ch === "/" || ch === "\\") {
                    out += "\\";
                }
                out += ch;
            }
            return out;
        }

        function generateSegmentWildcardRegexp(options) {
            return "[^" + escapeRegexpString(options.delimiter) + "]+?";
        }

        function modifierString(modifier) {
            if (modifier === "zero-or-more") return "*";
            if (modifier === "optional") return "?";
            if (modifier === "one-or-more") return "+";
            return "";
        }

        function modifierBounds(modifier) {
            if (modifier === "optional") return [0, 1];
            if (modifier === "zero-or-more") return [0, Infinity];
            if (modifier === "one-or-more") return [1, Infinity];
            return [1, 1];
        }

        // -- Captured URL accessors (bound at creation, before guest code) --
        function captureUrlGetter(name) {
            try {
                const desc = getOwnPropertyDescriptor(URLCtor.prototype, name);
                if (desc && typeof desc.get === "function") return fnCallBind(desc.get);
            } catch { /* fall back to property access */ }
            return null;
        }

        function captureUrlSetter(name) {
            try {
                const desc = getOwnPropertyDescriptor(URLCtor.prototype, name);
                if (desc && typeof desc.set === "function") return fnCallBind(desc.set);
            } catch { /* fall back to property access */ }
            return null;
        }

        const urlProtocolGet = captureUrlGetter("protocol");
        const urlUsernameGet = captureUrlGetter("username");
        const urlPasswordGet = captureUrlGetter("password");
        const urlHostnameGet = captureUrlGetter("hostname");
        const urlPortGet = captureUrlGetter("port");
        const urlPathnameGet = captureUrlGetter("pathname");
        const urlSearchGet = captureUrlGetter("search");
        const urlHashGet = captureUrlGetter("hash");
        const urlHrefGet = captureUrlGetter("href");
        const urlUsernameSet = captureUrlSetter("username");
        const urlPasswordSet = captureUrlSetter("password");
        const urlPathnameSet = captureUrlSetter("pathname");
        const urlSearchSet = captureUrlSetter("search");
        const urlHashSet = captureUrlSetter("hash");

        function urlGet(obj, getterFn, name) {
            return getterFn !== null ? getterFn(obj) : obj[name];
        }

        function urlSet(obj, setterFn, name, value) {
            if (setterFn !== null) setterFn(obj, value);
            else obj[name] = value;
        }

        function newUrlObject(input, base) {
            if (base === undefined) return new URLCtor(input);
            return new URLCtor(input, base);
        }

        function isUrlBrand(value) {
            if (value === null || (typeof value !== "object" && typeof value !== "function")) return false;
            if (urlHrefGet === null) return false;
            try {
                urlHrefGet(value);
                return true;
            } catch { return false; }
        }

        function stripTrailingColon(str) {
            return str.length > 0 && stringSlice(str, str.length - 1) === ":"
                ? stringSlice(str, 0, str.length - 1)
                : str;
        }

        function stripLeadingChar(str, ch) {
            return str.length > 0 && stringSlice(str, 0, 1) === ch ? stringSlice(str, 1) : str;
        }

        function isSpecialSchemeName(scheme) {
            const name = stripTrailingColon(scheme);
            for (let i = 0; i < UP_SPECIAL_SCHEMES.length; i += 1) {
                if (UP_SPECIAL_SCHEMES[i] === name) return true;
            }
            return false;
        }

        function defaultPortFor(scheme) {
            const name = stripTrailingColon(scheme);
            if (name === "http" || name === "ws") return 80;
            if (name === "https" || name === "wss") return 443;
            if (name === "ftp") return 21;
            return -1;
        }

        function parseDigitsBounded(str) {
            // Returns numeric value, or -1 when any char is not a digit.
            // Accumulation stops growing past a large sentinel so very
            // long digit strings cannot lose precision into a false pass.
            let value = 0;
            for (let i = 0; i < str.length; i += 1) {
                const cp = stringCharCodeAt(str, i);
                if (!isDigitCp(cp)) return -1;
                if (value <= 100000) value = value * 10 + (cp - 0x30);
            }
            return value;
        }

        function isAllDigits(str) {
            if (str.length === 0) return false;
            return parseDigitsBounded(str) !== -1;
        }

        // -- Canonicalization callbacks (encoding callbacks) --
        function canonProtocol(value) {
            if (value === "") return "";
            // Strict RFC 3986 scheme syntax before any URL parsing, so a
            // value such as "https://evil.com/#" can never be truncated by
            // the URL parser into a silently accepted "https" scheme.
            const scheme = stripTrailingColon(value);
            if (scheme.length === 0 || !isAsciiLetterCp(stringCharCodeAt(scheme, 0))) {
                throw upTypeError("Invalid URLPattern protocol");
            }
            for (let i = 1; i < scheme.length; i += 1) {
                const cp = stringCharCodeAt(scheme, i);
                if (!isAsciiLetterCp(cp) && !isDigitCp(cp) && cp !== 0x2b && cp !== 0x2d && cp !== 0x2e) {
                    throw upTypeError("Invalid URLPattern protocol");
                }
            }
            let parsed;
            try {
                parsed = newUrlObject(scheme + "://dummy.invalid/");
            } catch { throw upTypeError("Invalid URLPattern protocol"); }
            return stripTrailingColon(urlGet(parsed, urlProtocolGet, "protocol"));
        }

        function canonUsername(value) {
            if (value === "") return "";
            let dummy;
            try { dummy = newUrlObject("https://dummy.invalid/"); } catch { throw upTypeError("Invalid URLPattern username"); }
            try { urlSet(dummy, urlUsernameSet, "username", value); } catch { throw upTypeError("Invalid URLPattern username"); }
            return urlGet(dummy, urlUsernameGet, "username");
        }

        function canonPassword(value) {
            if (value === "") return "";
            let dummy;
            try { dummy = newUrlObject("https://dummy.invalid/"); } catch { throw upTypeError("Invalid URLPattern password"); }
            try { urlSet(dummy, urlPasswordSet, "password", value); } catch { throw upTypeError("Invalid URLPattern password"); }
            return urlGet(dummy, urlPasswordGet, "password");
        }

        function canonHostname(value) {
            if (value === "") return "";
            // A bracketed IPv6 literal (e.g. a URLPatternInit match input
            // `{ hostname: "[::1]" }`) carries ':' legitimately, so it is
            // delegated to the IPv6 canonicalizer instead of rejecting ':'.
            if (value.length >= 2 && stringSlice(value, 0, 1) === "[" && stringSlice(value, value.length - 1) === "]") return canonIpv6Hostname(value);
            // Authority delimiters are rejected outright (never truncated):
            // "attacker:pass@example.com", "example.com/evil", and
            // "example.com:8443" must not silently canonicalize to a bare
            // hostname. A value such as "user@host" would otherwise be
            // re-parsed by the URL constructor as credentials.
            for (let i = 0; i < value.length; i += 1) {
                const cp = stringCodePointAt(value, i);
                if (cp <= 0x20 || cp === 0x7f || cp === 0x40 || cp === 0x2f
                    || cp === 0x5c || cp === 0x3f || cp === 0x23 || cp === 0x3a) {
                    throw upTypeError("Invalid URLPattern hostname");
                }
                i += cpLength(cp) - 1;
            }
            let parsed;
            try {
                parsed = newUrlObject("https://" + value + "/");
            } catch { throw upTypeError("Invalid URLPattern hostname"); }
            return urlGet(parsed, urlHostnameGet, "hostname");
        }

        function canonIpv6Hostname(value) {
            if (value === "") return "";
            // A complete bracketed literal is canonicalized through the
            // URL parser, which rejects malformed literals such as
            // "[:::1]" and compresses "[2001:0db8::0001]" to
            // "[2001:db8::1]". Partial fragments produced by in-bracket
            // groups (a prefix not ending in ']', or a suffix not starting
            // with '[') are validated character-wise here; completeness of
            // the whole hostname pattern is enforced by the bracket-balance
            // check in compileComponent (so a bare "[::1" still fails).
            const startsBracket = stringSlice(value, 0, 1) === "[";
            const endsBracket = value.length >= 2 && stringSlice(value, value.length - 1) === "]";
            let out = "";
            for (let i = 0; i < value.length; i += 1) {
                const cp = stringCodePointAt(value, i);
                const ok = isHexCp(cp) || cp === 0x5b || cp === 0x5d || cp === 0x3a;
                if (!ok) throw upTypeError("Invalid URLPattern IPv6 hostname");
                // Trailing junk outside the brackets is rejected, never
                // silently accepted as a partial piece: a ']' that is not
                // the final character ("[::1]:443", "[::1]a", "[:::1]:")
                // or a '[' that does not open the piece ("a[::1]") is
                // malformed. Legitimate partial pattern pieces remain
                // allowed: a prefix starting with '[' and containing no
                // ']' ("[2001:db8::"), a suffix ending with ']' ("::1]"),
                // or a bracketless middle fragment between groups.
                if (cp === 0x5d && i !== value.length - 1) {
                    throw upTypeError("Invalid URLPattern IPv6 hostname");
                }
                if (cp === 0x5b && i !== 0) {
                    throw upTypeError("Invalid URLPattern IPv6 hostname");
                }
                out += upFromCodePoint(cp);
                i += cpLength(cp) - 1;
            }
            if (!startsBracket || !endsBracket) return stringToLowerCase(out);
            let parsed;
            try {
                parsed = newUrlObject("https://" + out + "/");
            } catch { throw upTypeError("Invalid URLPattern IPv6 hostname"); }
            const host = urlGet(parsed, urlHostnameGet, "hostname");
            if (host.length < 2 || stringSlice(host, 0, 1) !== "["
                || stringSlice(host, host.length - 1) !== "]") {
                throw upTypeError("Invalid URLPattern IPv6 hostname");
            }
            return host;
        }

        function canonPortPiece(value) {
            if (value === "") return "";
            const cleaned = stripTabsAndNewlines(value);
            if (cleaned === "") return "";
            const numeric = parseDigitsBounded(cleaned);
            if (numeric === -1 || numeric > 65535) throw upTypeError("Invalid URLPattern port");
            return stringCoerce(numeric);
        }

        function canonPortWithProtocol(value, protocolValue) {
            if (value === "") return "";
            const cleaned = stripTabsAndNewlines(value);
            if (cleaned === "") return "";
            const numeric = parseDigitsBounded(cleaned);
            if (numeric === -1 || numeric > 65535) throw upTypeError("Invalid URLPattern port");
            if (isSpecialSchemeName(protocolValue) && defaultPortFor(protocolValue) === numeric) return "";
            return stringCoerce(numeric);
        }

        function canonPathname(value) {
            if (value === "") return "";
            const leadingSlash = stringSlice(value, 0, 1) === "/";
            const modified = (leadingSlash ? "" : "/-") + value;
            let dummy;
            try { dummy = newUrlObject("https://dummy.invalid/"); } catch { throw upTypeError("Invalid URLPattern pathname"); }
            try { urlSet(dummy, urlPathnameSet, "pathname", modified); } catch { throw upTypeError("Invalid URLPattern pathname"); }
            let result = urlGet(dummy, urlPathnameGet, "pathname");
            if (!leadingSlash) result = stringSlice(result, 2);
            return result;
        }

        function utf8BytesOfCp(cp) {
            const bytes = [];
            if (cp < 0x80) {
                apush(bytes, cp);
            } else if (cp < 0x800) {
                apush(bytes, 0xc0 | (cp >> 6));
                apush(bytes, 0x80 | (cp & 0x3f));
            } else if (cp < 0x10000) {
                apush(bytes, 0xe0 | (cp >> 12));
                apush(bytes, 0x80 | ((cp >> 6) & 0x3f));
                apush(bytes, 0x80 | (cp & 0x3f));
            } else {
                apush(bytes, 0xf0 | (cp >> 18));
                apush(bytes, 0x80 | ((cp >> 12) & 0x3f));
                apush(bytes, 0x80 | ((cp >> 6) & 0x3f));
                apush(bytes, 0x80 | (cp & 0x3f));
            }
            return bytes;
        }

        function canonOpaquePathname(value) {
            if (value === "") return "";
            const cleaned = stripTabsAndNewlines(value);
            let out = "";
            for (let i = 0; i < cleaned.length; i += 1) {
                const cp = stringCodePointAt(cleaned, i);
                if (cp === 0x3f || cp === 0x23) break;
                if (cp <= 0x1f || cp > 0x7e) {
                    const effCp = (cp >= 0xd800 && cp <= 0xdfff) ? 0xfffd : cp;
                    const bytes = utf8BytesOfCp(effCp);
                    const hexUpper = "0123456789ABCDEF";
                    for (let b = 0; b < bytes.length; b += 1) {
                        const hiNibble = bytes[b] >> 4;
                        const loNibble = bytes[b] & 0x0f;
                        out += "%" + stringSlice(hexUpper, hiNibble, hiNibble + 1)
                            + stringSlice(hexUpper, loNibble, loNibble + 1);
                    }
                } else {
                    out += stringSlice(cleaned, i, i + cpLength(cp));
                }
                i += cpLength(cp) - 1;
            }
            return out;
        }

        function canonSearch(value) {
            if (value === "") return "";
            let dummy;
            try { dummy = newUrlObject("https://dummy.invalid/"); } catch { throw upTypeError("Invalid URLPattern search"); }
            try { urlSet(dummy, urlSearchSet, "search", value); } catch { throw upTypeError("Invalid URLPattern search"); }
            return stripLeadingChar(urlGet(dummy, urlSearchGet, "search"), "?");
        }

        function canonHash(value) {
            if (value === "") return "";
            let dummy;
            try { dummy = newUrlObject("https://dummy.invalid/"); } catch { throw upTypeError("Invalid URLPattern hash"); }
            try { urlSet(dummy, urlHashSet, "hash", value); } catch { throw upTypeError("Invalid URLPattern hash"); }
            return stripLeadingChar(urlGet(dummy, urlHashGet, "hash"), "#");
        }

        // -- Tokenizer (strict throws; lenient emits invalid-char tokens) --
        function tokenizePattern(input, strict, ipv6Literal) {
            const tokens = [];
            const len = input.length;
            let index = 0;
            let bracketDepth = 0;

            function addToken(type, tokIndex, valuePos, nextPos) {
                apush(tokens, {
                    type: type,
                    index: tokIndex,
                    value: stringSlice(input, valuePos, nextPos),
                });
                index = nextPos;
            }

            function processError(nextPos, valuePos, tokIndex) {
                if (strict) throw upTypeError("Invalid URLPattern pattern string");
                addToken("invalid-char", tokIndex, valuePos, nextPos);
            }

            while (index < len) {
                const start = index;
                const cp = stringCodePointAt(input, start);
                const clen = cpLength(cp);
                if (cp === 0x2a) { addToken("asterisk", start, start, start + 1); continue; }
                if (cp === 0x2b || cp === 0x3f) { addToken("other-modifier", start, start, start + 1); continue; }
                if (cp === 0x5c) {
                    if (start + clen >= len) { processError(start + clen, start, start); continue; }
                    const escPos = start + clen;
                    const escCp = stringCodePointAt(input, escPos);
                    const escLen = cpLength(escCp);
                    if (ipv6Literal && escCp === 0x5b) bracketDepth += 1;
                    addToken("escaped-char", start, escPos, escPos + escLen);
                    continue;
                }
                if (cp === 0x7b) { addToken("open", start, start, start + 1); continue; }
                if (cp === 0x7d) { addToken("close", start, start, start + 1); continue; }
                if (cp === 0x3a && ipv6Literal && bracketDepth > 0) {
                    addToken("char", start, start, start + clen);
                    continue;
                }
                if (cp === 0x3a) {
                    const nameStart = start + 1;
                    let namePos = nameStart;
                    let first = true;
                    while (namePos < len) {
                        const ncp = stringCodePointAt(input, namePos);
                        if (!isValidNameCp(ncp, first)) break;
                        namePos += cpLength(ncp);
                        first = false;
                    }
                    if (namePos <= nameStart) { processError(nameStart, start, start); continue; }
                    addToken("name", start, nameStart, namePos);
                    continue;
                }
                if (cp === 0x28) {
                    let depth = 1;
                    let regexpPos = start + 1;
                    const regexpStart = regexpPos;
                    let error = false;
                    while (regexpPos < len) {
                        const rcp = stringCodePointAt(input, regexpPos);
                        if (rcp > 0x7f) {
                            if (strict) throw upTypeError("Invalid URLPattern pattern string");
                            addToken("invalid-char", start, start, regexpStart);
                            error = true;
                            break;
                        }
                        if (regexpPos === regexpStart && rcp === 0x3f) {
                            if (strict) throw upTypeError("Invalid URLPattern pattern string");
                            addToken("invalid-char", start, start, regexpStart);
                            error = true;
                            break;
                        }
                        if (rcp === 0x5c) {
                            if (regexpPos + 1 >= len) {
                                if (strict) throw upTypeError("Invalid URLPattern pattern string");
                                addToken("invalid-char", start, start, regexpStart);
                                error = true;
                                break;
                            }
                            const ncp = stringCodePointAt(input, regexpPos + 1);
                            if (ncp > 0x7f) {
                                if (strict) throw upTypeError("Invalid URLPattern pattern string");
                                addToken("invalid-char", start, start, regexpStart);
                                error = true;
                                break;
                            }
                            regexpPos += 1 + cpLength(ncp);
                            continue;
                        }
                        if (rcp === 0x29) {
                            depth -= 1;
                            regexpPos += 1;
                            if (depth === 0) break;
                            continue;
                        }
                        if (rcp === 0x28) {
                            if (regexpPos + 1 >= len) {
                                if (strict) throw upTypeError("Invalid URLPattern pattern string");
                                addToken("invalid-char", start, start, regexpStart);
                                error = true;
                                break;
                            }
                            const ncp = stringCodePointAt(input, regexpPos + 1);
                            if (ncp !== 0x3f) {
                                if (strict) throw upTypeError("Invalid URLPattern pattern string");
                                addToken("invalid-char", start, start, regexpStart);
                                error = true;
                                break;
                            }
                            depth += 1;
                            regexpPos += 1;
                            continue;
                        }
                        regexpPos += 1;
                    }
                    if (error) continue;
                    if (depth !== 0) { processError(regexpStart, start, start); continue; }
                    const regexpLen = (regexpPos - 1) - regexpStart;
                    if (regexpLen === 0) { processError(regexpStart, start, start); continue; }
                    apush(tokens, {
                        type: "regexp",
                        index: start,
                        value: stringSlice(input, regexpStart, regexpPos - 1),
                    });
                    index = regexpPos;
                    continue;
                }
                if (ipv6Literal && cp === 0x5b) bracketDepth += 1;
                if (ipv6Literal && cp === 0x5d && bracketDepth > 0) bracketDepth -= 1;
                addToken("char", start, start, start + clen);
            }
            apush(tokens, { type: "end", index: len, value: "" });
            return tokens;
        }

        // -- Pattern-string parser: tokens -> part list --
        function parsePatternString(input, options, encodeFn) {
            if (input.length > UP_MAX_PATTERN_LENGTH) {
                throw upRangeError("URLPattern component exceeds maximum length");
            }
            const tokens = tokenizePattern(input, true, options.ipv6Hostname === true);
            const segmentWildcard = generateSegmentWildcardRegexp(options);
            const parts = [];
            let pendingFixed = "";
            let parserIndex = 0;
            let nextNumericName = 0;
            let groupCount = 0;

            function tryConsume(type) {
                if (parserIndex < tokens.length && tokens[parserIndex].type === type) {
                    const tok = tokens[parserIndex];
                    parserIndex += 1;
                    return tok;
                }
                return null;
            }

            function consumeRequired(type) {
                const tok = tryConsume(type);
                if (tok === null) throw upTypeError("Invalid URLPattern pattern string");
                return tok;
            }

            function tryConsumeModifier() {
                let tok = tryConsume("other-modifier");
                if (tok !== null) return tok;
                return tryConsume("asterisk");
            }

            function tryConsumeRegexpOrWildcard(nameTok) {
                let tok = tryConsume("regexp");
                if (nameTok === null && tok === null) tok = tryConsume("asterisk");
                return tok;
            }

            function consumeText() {
                let result = "";
                while (true) {
                    let tok = tryConsume("char");
                    if (tok === null) tok = tryConsume("escaped-char");
                    if (tok === null) break;
                    result += tok.value;
                }
                return result;
            }

            function pushPart(part) {
                if (part.name !== "") {
                    groupCount += 1;
                    if (groupCount > UP_MAX_GROUPS) throw upRangeError("URLPattern component exceeds maximum group count");
                }
                if (parts.length >= UP_MAX_PARTS) throw upRangeError("URLPattern component exceeds maximum part count");
                apush(parts, part);
            }

            function maybeAddFixedPart() {
                if (pendingFixed === "") return;
                const encoded = encodeFn(pendingFixed);
                pendingFixed = "";
                pushPart({
                    type: "fixed-text",
                    value: encoded,
                    modifier: "none",
                    name: "",
                    prefix: "",
                    suffix: "",
                });
            }

            function isDuplicateName(name) {
                for (let i = 0; i < parts.length; i += 1) {
                    if (parts[i].name === name) return true;
                }
                return false;
            }

            function addPart(prefix, nameTok, regexpOrWildTok, suffix, modifierTok) {
                let modifier = "none";
                if (modifierTok !== null) {
                    if (modifierTok.value === "?") modifier = "optional";
                    else if (modifierTok.value === "*") modifier = "zero-or-more";
                    else if (modifierTok.value === "+") modifier = "one-or-more";
                }
                if (nameTok === null && regexpOrWildTok === null && modifier === "none") {
                    pendingFixed += prefix;
                    return;
                }
                maybeAddFixedPart();
                if (nameTok === null && regexpOrWildTok === null) {
                    if (prefix === "") return;
                    const encodedFixed = encodeFn(prefix);
                    pushPart({
                        type: "fixed-text",
                        value: encodedFixed,
                        modifier: modifier,
                        name: "",
                        prefix: "",
                        suffix: "",
                    });
                    return;
                }
                let regexpValue = "";
                if (regexpOrWildTok === null) {
                    regexpValue = segmentWildcard;
                } else if (regexpOrWildTok.type === "asterisk") {
                    regexpValue = ".*";
                } else {
                    regexpValue = regexpOrWildTok.value;
                }
                let type = "regexp";
                if (regexpValue === segmentWildcard) {
                    type = "segment-wildcard";
                    regexpValue = "";
                } else if (regexpValue === ".*") {
                    type = "full-wildcard";
                    regexpValue = "";
                }
                let name = "";
                if (nameTok !== null) {
                    name = nameTok.value;
                } else if (regexpOrWildTok !== null) {
                    name = stringCoerce(nextNumericName);
                    nextNumericName += 1;
                }
                if (isDuplicateName(name)) throw upTypeError("Duplicate URLPattern group name");
                const encodedPrefix = encodeFn(prefix);
                const encodedSuffix = encodeFn(suffix);
                pushPart({
                    type: type,
                    value: regexpValue,
                    modifier: modifier,
                    name: name,
                    prefix: encodedPrefix,
                    suffix: encodedSuffix,
                });
            }

            while (parserIndex < tokens.length) {
                const charTok = tryConsume("char");
                const nameTok = tryConsume("name");
                const regexpOrWildTok = tryConsumeRegexpOrWildcard(nameTok);
                if (nameTok !== null || regexpOrWildTok !== null) {
                    let prefix = "";
                    if (charTok !== null) prefix = charTok.value;
                    if (prefix !== "" && prefix !== options.prefix) {
                        pendingFixed += prefix;
                        prefix = "";
                    }
                    maybeAddFixedPart();
                    const modifierTok = tryConsumeModifier();
                    addPart(prefix, nameTok, regexpOrWildTok, "", modifierTok);
                    continue;
                }
                let fixedTok = charTok;
                if (fixedTok === null) fixedTok = tryConsume("escaped-char");
                if (fixedTok !== null) {
                    pendingFixed += fixedTok.value;
                    continue;
                }
                const openTok = tryConsume("open");
                if (openTok !== null) {
                    const prefix = consumeText();
                    const innerNameTok = tryConsume("name");
                    const innerRegexpTok = tryConsumeRegexpOrWildcard(innerNameTok);
                    const suffix = consumeText();
                    consumeRequired("close");
                    const modifierTok = tryConsumeModifier();
                    addPart(prefix, innerNameTok, innerRegexpTok, suffix, modifierTok);
                    continue;
                }
                maybeAddFixedPart();
                consumeRequired("end");
            }
            return parts;
        }

        // -- Part list -> normalized pattern string (getter values) --
        function generatePatternString(parts, options) {
            let result = "";
            for (let idx = 0; idx < parts.length; idx += 1) {
                const part = parts[idx];
                const prevPart = idx > 0 ? parts[idx - 1] : null;
                const nextPart = idx + 1 < parts.length ? parts[idx + 1] : null;
                if (part.type === "fixed-text") {
                    if (part.modifier === "none") {
                        result += escapePatternString(part.value);
                    } else {
                        result += "{" + escapePatternString(part.value) + "}";
                        result += modifierString(part.modifier);
                    }
                    continue;
                }
                const firstNameCh = part.name.length > 0 ? stringSlice(part.name, 0, 1) : "";
                const customName = !(firstNameCh >= "0" && firstNameCh <= "9");
                let needsGrouping = false;
                if (part.suffix !== "" || (part.prefix !== "" && part.prefix !== options.prefix)) {
                    needsGrouping = true;
                }
                if (!needsGrouping && customName && part.type === "segment-wildcard"
                    && part.modifier === "none" && nextPart !== null
                    && nextPart.prefix === "" && nextPart.suffix === "") {
                    if (nextPart.type === "fixed-text") {
                        if (nextPart.value !== "" && isValidNameCp(firstCpOf(nextPart.value), false)) {
                            needsGrouping = true;
                        }
                    } else if (nextPart.name !== "" && stringSlice(nextPart.name, 0, 1) >= "0"
                        && stringSlice(nextPart.name, 0, 1) <= "9") {
                        needsGrouping = true;
                    }
                }
                if (!needsGrouping && part.prefix === "" && prevPart !== null
                    && prevPart.type === "fixed-text" && prevPart.value !== ""
                    && options.prefix !== ""
                    && stringSlice(prevPart.value, prevPart.value.length - 1) === options.prefix) {
                    needsGrouping = true;
                }
                if (needsGrouping) result += "{";
                result += escapePatternString(part.prefix);
                if (customName) result += ":" + part.name;
                if (part.type === "regexp") {
                    result += "(" + part.value + ")";
                } else if (part.type === "segment-wildcard" && !customName) {
                    result += "(" + generateSegmentWildcardRegexp(options) + ")";
                } else if (part.type === "full-wildcard") {
                    if (!customName && (prevPart === null || prevPart.type === "fixed-text"
                        || prevPart.modifier !== "none" || needsGrouping || part.prefix !== "")) {
                        result += "*";
                    } else {
                        result += "(.*)";
                    }
                }
                if (part.type === "segment-wildcard" && customName && part.suffix !== ""
                    && isValidNameCp(firstCpOf(part.suffix), false)) {
                    result += "\\";
                }
                result += escapePatternString(part.suffix);
                if (needsGrouping) result += "}";
                result += modifierString(part.modifier);
            }
            return result;
        }

        // -- Custom group pattern text -> AST (no host engine involved) --
        function parseCustomRegex(src) {
            const len = src.length;
            let pos = 0;
            let depth = 0;
            let classDepth = 0;

            function peekCp() {
                return pos < len ? stringCodePointAt(src, pos) : -1;
            }

            function parseDecimalBound() {
                let value = 0;
                let sawDigit = false;
                while (pos < len && isDigitCp(stringCharCodeAt(src, pos))) {
                    sawDigit = true;
                    if (value <= 100000) value = value * 10 + (stringCharCodeAt(src, pos) - 0x30);
                    pos += 1;
                }
                return sawDigit ? value : -1;
            }

            // Single recursive-descent function for alternation, sequences,
            // pieces, and atoms: group nesting costs one stack frame per
            // level, which keeps deeply nested groups within the smaller
            // engine stack budgets while the depth guard above still
            // bounds the total work.
            function parseAlt() {
                const branches = [];
                let items = [];

                function finishBranch() {
                    if (items.length === 0) apush(branches, { kind: "empty" });
                    else if (items.length === 1) apush(branches, items[0]);
                    else apush(branches, { kind: "seq", items: items });
                    items = [];
                }

                while (pos < len) {
                    const cp = peekCp();
                    if (cp === 0x7c) {
                        pos += 1;
                        finishBranch();
                        continue;
                    }
                    if (cp === 0x29) break;
                    let atom;
                    if (cp === 0x28) {
                        pos += 1;
                        if (pos < len && stringCharCodeAt(src, pos) === 0x3f) {
                            if (pos + 1 < len && stringCharCodeAt(src, pos + 1) === 0x3a) {
                                pos += 2;
                                depth += 1;
                                if (depth > UP_MAX_REGEX_DEPTH) throw upRangeError("URLPattern group nesting exceeds maximum depth");
                                const sub = parseAlt();
                                depth -= 1;
                                if (pos >= len || stringCharCodeAt(src, pos) !== 0x29) {
                                    throw upTypeError("Unmatched group in URLPattern group");
                                }
                                pos += 1;
                                // Groups are transparent in the NFA program;
                                // flattening keeps compile recursion at one
                                // compileNode frame per group level.
                                atom = sub;
                            } else {
                                throw upTypeError("Unsupported group syntax in URLPattern group");
                            }
                        } else {
                            depth += 1;
                            if (depth > UP_MAX_REGEX_DEPTH) throw upRangeError("URLPattern group nesting exceeds maximum depth");
                            const subPlain = parseAlt();
                            depth -= 1;
                            if (pos >= len || stringCharCodeAt(src, pos) !== 0x29) {
                                throw upTypeError("Unmatched group in URLPattern group");
                            }
                            pos += 1;
                            atom = subPlain;
                        }
                    } else if (cp === 0x5b) {
                        atom = { kind: "class", cls: parseClass() };
                    } else if (cp === 0x2e) {
                        pos += 1;
                        atom = { kind: "dot" };
                    } else if (cp === 0x5e) {
                        pos += 1;
                        atom = { kind: "assertStart" };
                    } else if (cp === 0x24) {
                        pos += 1;
                        atom = { kind: "assertEnd" };
                    } else if (cp === 0x5c) {
                        const esc = readEscape();
                        if (esc.kind === "cp") atom = { kind: "char", cp: esc.cp };
                        else if (esc.kind === "pred") atom = shorthandClassNode(esc.code);
                        else atom = { kind: "assertWordB", negated: esc.negated };
                    } else if (cp === 0x2a || cp === 0x2b || cp === 0x3f || cp === 0x7b) {
                        throw upTypeError("Invalid quantifier in URLPattern group");
                    } else {
                        pos += cpLength(cp);
                        atom = { kind: "char", cp: cp };
                    }
                    let piece = atom;
                    if (pos < len) {
                        const qcp = stringCharCodeAt(src, pos);
                        let min = -1;
                        let max = -1;
                        if (qcp === 0x3f) { min = 0; max = 1; pos += 1; }
                        else if (qcp === 0x2a) { min = 0; max = Infinity; pos += 1; }
                        else if (qcp === 0x2b) { min = 1; max = Infinity; pos += 1; }
                        else if (qcp === 0x7b) {
                            pos += 1;
                            const lo = parseDecimalBound();
                            if (lo === -1) throw upTypeError("Invalid quantifier in URLPattern group");
                            let hi = lo;
                            if (pos < len && stringCharCodeAt(src, pos) === 0x2c) {
                                pos += 1;
                                const hiParsed = parseDecimalBound();
                                hi = hiParsed === -1 ? Infinity : hiParsed;
                            }
                            if (pos >= len || stringCharCodeAt(src, pos) !== 0x7d) {
                                throw upTypeError("Invalid quantifier in URLPattern group");
                            }
                            pos += 1;
                            if (lo > UP_MAX_QUANTIFIER_REPEAT || (hi !== Infinity && hi > UP_MAX_QUANTIFIER_REPEAT)) {
                                throw upRangeError("URLPattern quantifier exceeds maximum repeat");
                            }
                            if (hi !== Infinity && lo > hi) throw upTypeError("Invalid quantifier range in URLPattern group");
                            min = lo;
                            max = hi;
                        }
                        if (min !== -1) {
                            let greedy = true;
                            if (pos < len && stringCharCodeAt(src, pos) === 0x3f) {
                                greedy = false;
                                pos += 1;
                            }
                            piece = { kind: "rep", child: atom, min: min, max: max, greedy: greedy };
                        }
                    }
                    apush(items, piece);
                }
                finishBranch();
                if (branches.length === 1) return branches[0];
                return { kind: "alt", items: branches };
            }

            function readEscape() {
                // pos is at the backslash.
                pos += 1;
                if (pos >= len) throw upTypeError("Invalid escape in URLPattern group");
                const cp = stringCodePointAt(src, pos);
                const clen = cpLength(cp);
                if (isDigitCp(cp)) {
                    if (cp === 0x30) {
                        if (pos + clen < len && isDigitCp(stringCodePointAt(src, pos + clen))) {
                            throw upTypeError("Unsupported escape in URLPattern group");
                        }
                        pos += clen;
                        return { kind: "cp", cp: 0 };
                    }
                    throw upTypeError("Backreferences are not supported in URLPattern groups");
                }
                if (cp === 0x64) { pos += 1; return { kind: "pred", code: PRED_DIGIT }; }
                if (cp === 0x44) { pos += 1; return { kind: "pred", code: PRED_NOT_DIGIT }; }
                if (cp === 0x77) { pos += 1; return { kind: "pred", code: PRED_WORD }; }
                if (cp === 0x57) { pos += 1; return { kind: "pred", code: PRED_NOT_WORD }; }
                if (cp === 0x73) { pos += 1; return { kind: "pred", code: PRED_SPACE }; }
                if (cp === 0x53) { pos += 1; return { kind: "pred", code: PRED_NOT_SPACE }; }
                if (cp === 0x62) { pos += 1; return { kind: "wordb", negated: false }; }
                if (cp === 0x42) { pos += 1; return { kind: "wordb", negated: true }; }
                if (cp === 0x6e) { pos += 1; return { kind: "cp", cp: 10 }; }
                if (cp === 0x72) { pos += 1; return { kind: "cp", cp: 13 }; }
                if (cp === 0x74) { pos += 1; return { kind: "cp", cp: 9 }; }
                if (cp === 0x66) { pos += 1; return { kind: "cp", cp: 12 }; }
                if (cp === 0x76) { pos += 1; return { kind: "cp", cp: 11 }; }
                if (cp === 0x78) {
                    pos += 1;
                    if (pos + 1 >= len) throw upTypeError("Invalid hex escape in URLPattern group");
                    const h1 = stringCodePointAt(src, pos);
                    const h2 = stringCodePointAt(src, pos + 1);
                    if (!isHexCp(h1) || !isHexCp(h2)) throw upTypeError("Invalid hex escape in URLPattern group");
                    const val = (hexValueCp(h1) << 4) | hexValueCp(h2);
                    pos += 2;
                    return { kind: "cp", cp: val };
                }
                if (cp === 0x75) {
                    pos += 1;
                    if (pos < len && stringCharCodeAt(src, pos) === 0x7b) {
                        pos += 1;
                        let val = 0;
                        let digits = 0;
                        while (pos < len && stringCharCodeAt(src, pos) !== 0x7d) {
                            const h = stringCodePointAt(src, pos);
                            if (!isHexCp(h)) throw upTypeError("Invalid unicode escape in URLPattern group");
                            val = val * 16 + hexValueCp(h);
                            digits += 1;
                            if (val > 0x10ffff) throw upTypeError("Unicode escape out of range in URLPattern group");
                            pos += cpLength(h);
                        }
                        if (digits === 0 || pos >= len) throw upTypeError("Invalid unicode escape in URLPattern group");
                        pos += 1;
                        return { kind: "cp", cp: val };
                    }
                    if (pos + 3 >= len) throw upTypeError("Invalid unicode escape in URLPattern group");
                    let val = 0;
                    for (let k = 0; k < 4; k += 1) {
                        const h = stringCodePointAt(src, pos + k);
                        if (!isHexCp(h)) throw upTypeError("Invalid unicode escape in URLPattern group");
                        val = (val << 4) | hexValueCp(h);
                    }
                    pos += 4;
                    return { kind: "cp", cp: val };
                }
                if (cp === 0x63) {
                    pos += 1;
                    if (pos >= len) throw upTypeError("Invalid control escape in URLPattern group");
                    const lc = stringCodePointAt(src, pos);
                    if (!isAsciiLetterCp(lc)) throw upTypeError("Invalid control escape in URLPattern group");
                    const upper = (lc >= 0x61 && lc <= 0x7a) ? lc - 32 : lc;
                    pos += 1;
                    return { kind: "cp", cp: upper - 64 };
                }
                if (cp === 0x6b) {
                    throw upTypeError("Backreferences are not supported in URLPattern groups");
                }
                if (cp < 0x80 && (isAsciiLetterCp(cp) || isDigitCp(cp))) {
                    throw upTypeError("Invalid escape in URLPattern group");
                }
                pos += clen;
                return { kind: "cp", cp: cp };
            }

            function shorthandClassNode(code) {
                return {
                    kind: "class",
                    cls: { negated: false, ranges: [], preds: [code], subs: [] },
                };
            }

            function parseClassAtom() {
                const cp = peekCp();
                if (cp === 0x5b) {
                    // parseClass counts this '[' (and bounds class nesting).
                    return { subcls: parseClass() };
                }
                if (cp === 0x5c) {
                    const esc = readEscape();
                    if (esc.kind === "cp") return { cp: esc.cp };
                    if (esc.kind === "pred") return { pred: esc.code };
                    if (esc.negated) throw upTypeError("Invalid escape in URLPattern character class");
                    return { cp: 8 };
                }
                pos += cpLength(cp);
                return { cp: cp };
            }

            function parseClass() {
                // pos is at '['. The outermost '[' counts toward the regex
                // depth budget, and nested classes are strictly bounded so
                // class recursion (parse and match) stays shallow.
                pos += 1;
                classDepth += 1;
                if (classDepth > UP_MAX_CLASS_DEPTH) throw upRangeError("URLPattern character class nesting exceeds maximum depth");
                depth += 1;
                if (depth > UP_MAX_REGEX_DEPTH) throw upRangeError("URLPattern group nesting exceeds maximum depth");
                let negated = false;
                if (pos < len && stringCharCodeAt(src, pos) === 0x5e) {
                    negated = true;
                    pos += 1;
                }
                const cls = { negated: negated, ranges: [], preds: [], subs: [] };
                let first = true;
                while (true) {
                    if (pos >= len) throw upTypeError("Unterminated character class in URLPattern group");
                    const cp = peekCp();
                    if (cp === 0x5d && !first) {
                        pos += 1;
                        break;
                    }
                    if (cp === 0x5d && first) {
                        if (classDepth > 1) {
                            // Nested subclass: `[]` is an empty subclass
                            // (no ranges/preds/subs), not a literal ']'.
                            // The JS leading-']' literal rule below only
                            // applies to the outermost class, where e.g.
                            // `[]a]` is a class containing ']' and 'a'.
                            pos += 1;
                            break;
                        }
                        let foundLater = false;
                        let scan = pos + 1;
                        while (scan < len) {
                            const sc = stringCharCodeAt(src, scan);
                            if (sc === 0x5c) { scan += 2; continue; }
                            if (sc === 0x5d) { foundLater = true; break; }
                            scan += 1;
                        }
                        if (!foundLater) {
                            pos += 1;
                            break;
                        }
                    }
                    if (!first && cp === 0x2d && pos + 1 < len && stringCharCodeAt(src, pos + 1) === 0x2d) {
                        throw upTypeError("Class set operations are not supported in URLPattern groups");
                    }
                    if (!first && cp === 0x26 && pos + 1 < len && stringCharCodeAt(src, pos + 1) === 0x26) {
                        throw upTypeError("Class set operations are not supported in URLPattern groups");
                    }
                    const atom = parseClassAtom();
                    first = false;
                    if (pos < len && stringCharCodeAt(src, pos) === 0x2d
                        && pos + 1 < len && stringCharCodeAt(src, pos + 1) !== 0x5d) {
                        if (stringCharCodeAt(src, pos + 1) === 0x2d) {
                            throw upTypeError("Class set operations are not supported in URLPattern groups");
                        }
                        pos += 1;
                        const endAtom = parseClassAtom();
                        if (atom.cp === undefined || endAtom.cp === undefined) {
                            throw upTypeError("Invalid character class range in URLPattern group");
                        }
                        if (atom.cp > endAtom.cp) throw upTypeError("Invalid character class range in URLPattern group");
                        apush(cls.ranges, [atom.cp, endAtom.cp]);
                    } else if (atom.cp !== undefined) {
                        apush(cls.ranges, [atom.cp, atom.cp]);
                    } else if (atom.pred !== undefined) {
                        apush(cls.preds, atom.pred);
                    } else {
                        apush(cls.subs, atom.subcls);
                    }
                    if (cls.ranges.length > UP_MAX_CLASS_RANGES
                        || cls.preds.length > UP_MAX_CLASS_RANGES
                        || cls.subs.length > UP_MAX_CLASS_RANGES) {
                        throw upRangeError("URLPattern character class exceeds maximum range count");
                    }
                }
                classDepth -= 1;
                depth -= 1;
                return cls;
            }

            const ast = parseAlt();
            if (pos < len) throw upTypeError("Unmatched group in URLPattern group");
            return ast;
        }

        // -- Part list -> AST --
        function emptyNode() {
            return { kind: "empty" };
        }

        function literalSeqNode(str) {
            const items = [];
            for (let i = 0; i < str.length; i += 1) {
                const cp = stringCodePointAt(str, i);
                apush(items, { kind: "char", cp: cp });
                i += cpLength(cp) - 1;
            }
            if (items.length === 0) return emptyNode();
            if (items.length === 1) return items[0];
            return { kind: "seq", items: items };
        }

        function repeatNode(child, min, max, greedy) {
            if (min === 1 && max === 1) return child;
            return { kind: "rep", child: child, min: min, max: max, greedy: greedy };
        }

        function segmentWildcardNode(options) {
            let node;
            if (options.delimiter === "") {
                node = { kind: "any" };
            } else {
                const dcp = firstCpOf(options.delimiter);
                node = {
                    kind: "class",
                    cls: { negated: true, ranges: [[dcp, dcp]], preds: [], subs: [] },
                };
            }
            return repeatNode(node, 1, Infinity, false);
        }

        function partsToAst(parts, options) {
            const items = [];
            let captureIndex = 0;
            for (let pi = 0; pi < parts.length; pi += 1) {
                const part = parts[pi];
                if (part.type === "fixed-text") {
                    const seq = literalSeqNode(part.value);
                    if (part.modifier === "none") {
                        if (seq.kind !== "empty") apush(items, seq);
                    } else {
                        const bounds = modifierBounds(part.modifier);
                        apush(items, repeatNode(seq, bounds[0], bounds[1], true));
                    }
                    continue;
                }
                const capIndex = captureIndex;
                captureIndex += 1;
                let core;
                if (part.type === "segment-wildcard") {
                    core = segmentWildcardNode(options);
                } else if (part.type === "full-wildcard") {
                    core = repeatNode({ kind: "dot" }, 0, Infinity, true);
                } else {
                    core = parseCustomRegex(part.value);
                }
                const captureCore = { kind: "capture", index: capIndex, child: core };
                let node;
                if (part.prefix === "" && part.suffix === "") {
                    if (part.modifier === "none") {
                        node = captureCore;
                    } else if (part.modifier === "optional") {
                        node = repeatNode(captureCore, 0, 1, true);
                    } else if (part.modifier === "zero-or-more") {
                        node = { kind: "capture", index: capIndex, child: repeatNode(core, 0, Infinity, true) };
                    } else {
                        node = { kind: "capture", index: capIndex, child: repeatNode(core, 1, Infinity, true) };
                    }
                } else if (part.modifier === "none" || part.modifier === "optional") {
                    const innerItems = [];
                    const pre = literalSeqNode(part.prefix);
                    if (pre.kind !== "empty") apush(innerItems, pre);
                    apush(innerItems, captureCore);
                    const suf = literalSeqNode(part.suffix);
                    if (suf.kind !== "empty") apush(innerItems, suf);
                    const inner = innerItems.length === 1 ? innerItems[0] : { kind: "seq", items: innerItems };
                    node = part.modifier === "optional" ? repeatNode(inner, 0, 1, true) : inner;
                } else {
                    const repeatedItems = [];
                    apush(repeatedItems, core);
                    const midItems = [];
                    const sufNode = literalSeqNode(part.suffix);
                    if (sufNode.kind !== "empty") apush(midItems, sufNode);
                    const preNode = literalSeqNode(part.prefix);
                    if (preNode.kind !== "empty") apush(midItems, preNode);
                    apush(midItems, core);
                    const midSeq = midItems.length === 1 ? midItems[0] : { kind: "seq", items: midItems };
                    apush(repeatedItems, repeatNode(midSeq, 0, Infinity, true));
                    const capturedSeq = repeatedItems.length === 1
                        ? repeatedItems[0]
                        : { kind: "seq", items: repeatedItems };
                    const outerItems = [];
                    const preOuter = literalSeqNode(part.prefix);
                    if (preOuter.kind !== "empty") apush(outerItems, preOuter);
                    apush(outerItems, { kind: "capture", index: capIndex, child: capturedSeq });
                    const sufOuter = literalSeqNode(part.suffix);
                    if (sufOuter.kind !== "empty") apush(outerItems, sufOuter);
                    const outer = outerItems.length === 1 ? outerItems[0] : { kind: "seq", items: outerItems };
                    node = part.modifier === "zero-or-more" ? repeatNode(outer, 0, 1, true) : outer;
                }
                apush(items, node);
            }
            if (items.length === 0) return emptyNode();
            if (items.length === 1) return items[0];
            return { kind: "seq", items: items };
        }

        // -- AST -> Thompson program --
        function compileProgram(ast) {
            const prog = [];
            let nfaWork = 0;
            let compileDepth = 0;

            function classWork(cls) {
                let work = 1 + cls.ranges.length + (cls.preds ? cls.preds.length : 0);
                if (cls.subs) {
                    for (let i = 0; i < cls.subs.length; i += 1) work += classWork(cls.subs[i]);
                }
                return work;
            }

            function emit(instr) {
                if (prog.length >= UP_MAX_NFA_STATES) {
                    throw upRangeError("URLPattern program exceeds maximum state count");
                }
                apush(prog, instr);
                return prog.length - 1;
            }

            function patchOuts(outs, target) {
                for (let i = 0; i < outs.length; i += 1) {
                    prog[outs[i].i][outs[i].f] = target;
                }
            }

            function combineOuts(a, b) {
                const outs = [];
                for (let i = 0; i < a.length; i += 1) apush(outs, a[i]);
                if (b) for (let i = 0; i < b.length; i += 1) apush(outs, b[i]);
                return outs;
            }

            function emptyFrag() {
                const at = emit({ op: OP_JMP, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
                return { start: at, outs: [{ i: at, f: "x" }] };
            }

            function singleFrag(instr) {
                const at = emit(instr);
                return { start: at, outs: [{ i: at, f: "x" }] };
            }

            function seqCombine(left, right) {
                patchOuts(left.outs, right.start);
                return { start: left.start, outs: right.outs };
            }

            function compileRepeat(node) {
                const child = node.child;
                const min = node.min;
                const max = node.max;
                const greedy = node.greedy;
                if (min === 1 && max === 1) return compileNode(child);
                if (max === 0) return emptyFrag();
                if (max === Infinity) {
                    // Star/plus fragments are inlined here (rather than via
                    // helper calls) so each repetition level costs only the
                    // compileNode -> compileRepeat frame pair.
                    if (min === 0) {
                        const starChild = compileNode(child);
                        const starAt = emit({
                            op: OP_SPLIT,
                            x: greedy ? starChild.start : -1,
                            y: greedy ? -1 : starChild.start,
                            cp: 0, cls: null, slot: 0, negated: false,
                        });
                        patchOuts(starChild.outs, starAt);
                        return { start: starAt, outs: [{ i: starAt, f: greedy ? "y" : "x" }] };
                    }
                    let frag = null;
                    for (let i = 0; i < min - 1; i += 1) {
                        const copy = compileNode(child);
                        frag = frag === null ? copy : seqCombine(frag, copy);
                    }
                    const plusChild = compileNode(child);
                    const plusAt = emit({
                        op: OP_SPLIT,
                        x: greedy ? plusChild.start : -1,
                        y: greedy ? -1 : plusChild.start,
                        cp: 0, cls: null, slot: 0, negated: false,
                    });
                    patchOuts(plusChild.outs, plusAt);
                    const plus = { start: plusChild.start, outs: [{ i: plusAt, f: greedy ? "y" : "x" }] };
                    return frag === null ? plus : seqCombine(frag, plus);
                }
                let frag = null;
                for (let i = 0; i < min; i += 1) {
                    const copy = compileNode(child);
                    frag = frag === null ? copy : seqCombine(frag, copy);
                }
                let tail = emptyFrag();
                for (let i = max - 1; i >= min; i -= 1) {
                    const copy = compileNode(child);
                    patchOuts(copy.outs, tail.start);
                    const at = emit({
                        op: OP_SPLIT,
                        x: greedy ? copy.start : tail.start,
                        y: greedy ? -1 : copy.start,
                        cp: 0, cls: null, slot: 0, negated: false,
                    });
                    const outs = greedy ? combineOuts(tail.outs, [{ i: at, f: "y" }]) : tail.outs;
                    tail = { start: at, outs: outs };
                }
                return frag === null ? tail : seqCombine(frag, tail);
            }

            function compileNode(node) {
                compileDepth += 1;
                if (compileDepth > UP_MAX_COMPILE_DEPTH) {
                    compileDepth -= 1;
                    throw upRangeError("URLPattern program nesting exceeds maximum depth");
                }
                try {
                    if (node.kind === "empty") return emptyFrag();
                    if (node.kind === "char") {
                        return singleFrag({ op: OP_CHAR, x: -1, y: -1, cp: node.cp, cls: null, slot: 0, negated: false });
                    }
                    if (node.kind === "dot") {
                        return singleFrag({ op: OP_DOT, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
                    }
                    if (node.kind === "any") {
                        return singleFrag({ op: OP_ANY, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
                    }
                    if (node.kind === "class") {
                        // Charge every emitted OP_CLASS (including each duplicate
                        // produced by bounded repetitions) against the compiled
                        // work budget: ranges amplify matching cost per step.
                        nfaWork += classWork(node.cls);
                        if (nfaWork > UP_MAX_NFA_WORK) {
                            throw upRangeError("URLPattern program exceeds maximum work budget");
                        }
                        return singleFrag({ op: OP_CLASS, x: -1, y: -1, cp: 0, cls: node.cls, slot: 0, negated: false });
                    }
                    if (node.kind === "assertStart") {
                        return singleFrag({ op: OP_ASSERT_START, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
                    }
                    if (node.kind === "assertEnd") {
                        return singleFrag({ op: OP_ASSERT_END, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
                    }
                    if (node.kind === "assertWordB") {
                        return singleFrag({ op: OP_ASSERT_WORDB, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: node.negated });
                    }
                    if (node.kind === "group") return compileNode(node.child);
                    if (node.kind === "capture") {
                        const startAt = emit({ op: OP_SAVE, x: -1, y: -1, cp: 0, cls: null, slot: node.index * 2, negated: false });
                        const childFrag = compileNode(node.child);
                        prog[startAt].x = childFrag.start;
                        const endAt = emit({ op: OP_SAVE, x: -1, y: -1, cp: 0, cls: null, slot: node.index * 2 + 1, negated: false });
                        patchOuts(childFrag.outs, endAt);
                        return { start: startAt, outs: [{ i: endAt, f: "x" }] };
                    }
                    if (node.kind === "seq") {
                        if (node.items.length === 0) return emptyFrag();
                        let frag = compileNode(node.items[0]);
                        for (let i = 1; i < node.items.length; i += 1) {
                            frag = seqCombine(frag, compileNode(node.items[i]));
                        }
                        return frag;
                    }
                    if (node.kind === "alt") {
                        if (node.items.length === 0) return emptyFrag();
                        let frag = compileNode(node.items[node.items.length - 1]);
                        for (let i = node.items.length - 2; i >= 0; i -= 1) {
                            const left = compileNode(node.items[i]);
                            const at = emit({
                                op: OP_SPLIT,
                                x: left.start,
                                y: frag.start,
                                cp: 0, cls: null, slot: 0, negated: false,
                            });
                            frag = { start: at, outs: combineOuts(left.outs, frag.outs) };
                        }
                        return frag;
                    }
                    if (node.kind === "rep") return compileRepeat(node);
                    throw upTypeError("Invalid URLPattern program node");
                } finally {
                    compileDepth -= 1;
                }
            }

            const frag = compileNode(ast);
            const assertAt = emit({ op: OP_ASSERT_END, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
            patchOuts(frag.outs, assertAt);
            const matchAt = emit({ op: OP_MATCH, x: -1, y: -1, cp: 0, cls: null, slot: 0, negated: false });
            prog[assertAt].x = matchAt;
            return { prog: prog, start: frag.start };
        }

        // -- Pike-style priority simulation over the Thompson program --
        function foldCp(cp) {
            if (cp >= 0x41 && cp <= 0x5a) return cp + 32;
            if (cp >= 0x61 && cp <= 0x7a) return cp;
            if (cp < 0x80) return cp;
            const lowered = stringToLowerCase(upFromCodePoint(cp));
            const lcp = stringCodePointAt(lowered, 0);
            if (cpLength(lcp) !== lowered.length) return cp;
            return lcp;
        }

        function upperCp(cp) {
            if (cp >= 0x61 && cp <= 0x7a) return cp - 32;
            if (cp >= 0x41 && cp <= 0x5a) return cp;
            if (cp < 0x80) return cp;
            const uppered = stringToUpperCase(upFromCodePoint(cp));
            const ucp = stringCodePointAt(uppered, 0);
            if (cpLength(ucp) !== uppered.length) return cp;
            return ucp;
        }

        function charMatches(patternCp, inputCp, ignoreCase) {
            if (patternCp === inputCp) return true;
            if (!ignoreCase) return false;
            return foldCp(patternCp) === foldCp(inputCp);
        }

        function classMatches(cls, cp, ignoreCase, budget, folded, uppered) {
            // Charge every invocation at entry, before any member test:
            // a (nested) subclass with no ranges/preds executes no other
            // charge, so without this an attacker-supplied pattern of
            // empty nested subclasses could recurse uncharged per input
            // code point. `folded`/`uppered` are computed ONCE per
            // OP_CLASS step by the caller and passed down through every
            // recursive `subs` frame instead of being recomputed here.
            if (budget) {
                budget.steps += 1;
                if (budget.steps > UP_MAX_MATCH_STEPS) throw upRangeError("URLPattern match exceeds maximum step budget");
            }
            if (folded === undefined) folded = ignoreCase ? foldCp(cp) : cp;
            if (uppered === undefined) uppered = ignoreCase ? upperCp(cp) : cp;
            let member = false;
            for (let i = 0; i < cls.ranges.length && !member; i += 1) {
                if (budget) {
                    budget.steps += 1;
                    if (budget.steps > UP_MAX_MATCH_STEPS) throw upRangeError("URLPattern match exceeds maximum step budget");
                }
                const lo = cls.ranges[i][0];
                const hi = cls.ranges[i][1];
                if (cp >= lo && cp <= hi) member = true;
                else if (ignoreCase && ((folded >= lo && folded <= hi) || (uppered >= lo && uppered <= hi))) member = true;
            }
            for (let i = 0; cls.preds && i < cls.preds.length && !member; i += 1) {
                if (budget) {
                    budget.steps += 1;
                    if (budget.steps > UP_MAX_MATCH_STEPS) throw upRangeError("URLPattern match exceeds maximum step budget");
                }
                if (predMatches(cls.preds[i], cp)) member = true;
            }
            for (let i = 0; cls.subs && i < cls.subs.length && !member; i += 1) {
                if (classMatches(cls.subs[i], cp, ignoreCase, budget, folded, uppered)) member = true;
            }
            return cls.negated ? !member : member;
        }

        function matchComponent(comp, inputStr) {
            const prog = comp.prog;
            const ignoreCase = comp.ignoreCase;
            const cps = [];
            const offsets = [];
            for (let i = 0; i < inputStr.length; i += 1) {
                const cp = stringCodePointAt(inputStr, i);
                apush(offsets, i);
                apush(cps, cp);
                i += cpLength(cp) - 1;
            }
            apush(offsets, inputStr.length);
            const visited = new upInt32Array(prog.length);
            let visitGen = 0;
            const matchBudget = { steps: 0 };

            // Reusable epsilon-closure stack and ping-pong thread buffers.
            // Slots are pre-created as own data properties (grown by
            // doubling, bounded by the program size) so hot-loop writes are
            // plain assignments to existing indices: linear work with no
            // per-step allocation and no call-stack depth limit.
            const stackPcs = [];
            const stackSlots = [];
            let stackCapacity = 16;
            let stackSp = 0;
            for (let i = 0; i < stackCapacity; i += 1) {
                defineDataProp(stackPcs, i, -1);
                defineDataProp(stackSlots, i, null);
            }

            function pushStack(pc, slots) {
                if (stackSp >= stackCapacity) {
                    const newCapacity = stackCapacity * 2;
                    for (let i = stackCapacity; i < newCapacity; i += 1) {
                        defineDataProp(stackPcs, i, -1);
                        defineDataProp(stackSlots, i, null);
                    }
                    stackCapacity = newCapacity;
                }
                stackPcs[stackSp] = pc;
                stackSlots[stackSp] = slots;
                stackSp += 1;
            }

            function makeThreadBuffer() {
                const pcs = [];
                const slotsArr = [];
                for (let i = 0; i < prog.length; i += 1) {
                    defineDataProp(pcs, i, -1);
                    defineDataProp(slotsArr, i, null);
                }
                return { pcs: pcs, slotsArr: slotsArr, count: 0, gen: 0 };
            }

            function resetThreadBuffer(buffer) {
                visitGen += 1;
                if (visitGen >= 1073741824) {
                    for (let i = 0; i < prog.length; i += 1) visited[i] = 0;
                    visitGen = 1;
                }
                buffer.gen = visitGen;
                buffer.count = 0;
            }

            function addThread(list, initialPc, pos, initialSlots) {
                stackSp = 0;
                pushStack(initialPc, initialSlots);
                while (stackSp > 0) {
                    stackSp -= 1;
                    const pc = stackPcs[stackSp];
                    matchBudget.steps += 1;
                    if (matchBudget.steps > UP_MAX_MATCH_STEPS) throw upRangeError("URLPattern match exceeds maximum step budget");
                    const slots = stackSlots[stackSp];
                    stackSlots[stackSp] = null;
                    if (pc < 0 || visited[pc] === list.gen) continue;
                    visited[pc] = list.gen;
                    const instr = prog[pc];
                    const op = instr.op;
                    if (op === OP_SPLIT) {
                        pushStack(instr.y, slots);
                        pushStack(instr.x, slots);
                    } else if (op === OP_JMP) {
                        pushStack(instr.x, slots);
                    } else if (op === OP_SAVE) {
                        pushStack(instr.x, { slot: instr.slot, pos: pos, prev: slots });
                    } else if (op === OP_ASSERT_START) {
                        if (pos === 0) pushStack(instr.x, slots);
                    } else if (op === OP_ASSERT_END) {
                        if (pos === cps.length) pushStack(instr.x, slots);
                    } else if (op === OP_ASSERT_WORDB) {
                        const beforeWord = pos > 0 && isWordCp(cps[pos - 1]);
                        const afterWord = pos < cps.length && isWordCp(cps[pos]);
                        const boundary = beforeWord !== afterWord;
                        if (instr.negated ? !boundary : boundary) pushStack(instr.x, slots);
                    } else {
                        list.pcs[list.count] = pc;
                        list.slotsArr[list.count] = slots;
                        list.count += 1;
                    }
                }
            }

            const threadBuffers = [makeThreadBuffer(), makeThreadBuffer()];
            let clist = threadBuffers[0];
            let nlist = threadBuffers[1];
            resetThreadBuffer(clist);
            addThread(clist, comp.start, 0, null);
            for (let pos = 0; pos < cps.length; pos += 1) {
                if (clist.count === 0) break;
                const cp = cps[pos];
                resetThreadBuffer(nlist);
                for (let ti = 0; ti < clist.count; ti += 1) {
                    const pc = clist.pcs[ti];
                    const instr = prog[pc];
                    matchBudget.steps += 1;
                    if (matchBudget.steps > UP_MAX_MATCH_STEPS) throw upRangeError("URLPattern match exceeds maximum step budget");
                    let matched = false;
                    if (instr.op === OP_CHAR) matched = charMatches(instr.cp, cp, ignoreCase);
                    else if (instr.op === OP_DOT) {
                        matched = cp !== 0x0a && cp !== 0x0d && cp !== 0x2028 && cp !== 0x2029;
                    } else if (instr.op === OP_ANY) matched = true;
                    else if (instr.op === OP_CLASS) {
                        // Fold/upper once per OP_CLASS step (not per
                        // range check and not per recursive subclass).
                        const foldedCp = ignoreCase ? foldCp(cp) : cp;
                        const upperedCp = ignoreCase ? upperCp(cp) : cp;
                        matched = classMatches(instr.cls, cp, ignoreCase, matchBudget, foldedCp, upperedCp);
                    }
                    if (matched) addThread(nlist, instr.x, pos + 1, clist.slotsArr[ti]);
                }
                const tmpBuffer = clist;
                clist = nlist;
                nlist = tmpBuffer;
            }
            for (let ti = 0; ti < clist.count; ti += 1) {
                const pc = clist.pcs[ti];
                if (prog[pc].op !== OP_MATCH) continue;
                const slotCount = comp.numGroups * 2;
                const slots = [];
                for (let si = 0; si < slotCount; si += 1) defineDataProp(slots, si, -1);
                let filled = 0;
                let node = clist.slotsArr[ti];
                while (node !== null && filled < slotCount) {
                    if (slots[node.slot] === -1) {
                        slots[node.slot] = node.pos;
                        filled += 1;
                    }
                    node = node.prev;
                }
                return { slots: slots, offsets: offsets };
            }
            return null;
        }

        function compileComponent(inputStr, encodeFn, options) {
            const opts = {
                delimiter: options.delimiter,
                prefix: options.prefix,
                ignoreCase: options.ignoreCase === true,
                ipv6Hostname: options.ipv6Hostname === true,
            };
            if (opts.ipv6Hostname) {
                // Whole-pattern bracket balance for IPv6 hostnames: a bare
                // "[::1" (or an unbalanced ']') fails here even though
                // individual fixed-text fragments are only fragments.
                let bracketDepth = 0;
                for (let i = 0; i < inputStr.length; i += 1) {
                    const cp = stringCodePointAt(inputStr, i);
                    if (cp === 0x5c) {
                        const escPos = i + cpLength(cp);
                        i += cpLength(cp) + (escPos < inputStr.length ? cpLength(stringCodePointAt(inputStr, escPos)) : 0) - 1;
                        continue;
                    }
                    if (cp === 0x5b) bracketDepth += 1;
                    else if (cp === 0x5d) {
                        bracketDepth -= 1;
                        if (bracketDepth < 0) throw upTypeError("Invalid URLPattern IPv6 hostname");
                    }
                    i += cpLength(cp) - 1;
                }
                if (bracketDepth !== 0) throw upTypeError("Invalid URLPattern IPv6 hostname");
            }
            const parts = parsePatternString(inputStr, opts, encodeFn);
            const patternString = generatePatternString(parts, opts);
            let hasRegExpGroups = false;
            const groupNames = [];
            for (let i = 0; i < parts.length; i += 1) {
                if (parts[i].type === "regexp") hasRegExpGroups = true;
                if (parts[i].name !== "") apush(groupNames, parts[i].name);
            }
            const ast = partsToAst(parts, opts);
            const compiled = compileProgram(ast);
            return {
                patternString: patternString,
                prog: compiled.prog,
                start: compiled.start,
                numGroups: groupNames.length,
                groupNames: groupNames,
                hasRegExpGroups: hasRegExpGroups,
                ignoreCase: opts.ignoreCase,
            };
        }

        function defaultOptions() {
            return { delimiter: "", prefix: "", ignoreCase: false };
        }

        function hostnameOptions(ipv6) {
            return { delimiter: ".", prefix: "", ignoreCase: false, ipv6Hostname: ipv6 === true };
        }

        function protocolMatchesSpecial(comp) {
            for (let i = 0; i < UP_SPECIAL_SCHEMES.length; i += 1) {
                if (matchComponent(comp, UP_SPECIAL_SCHEMES[i]) !== null) return true;
            }
            return false;
        }

        function isIpv6HostnamePattern(str) {
            if (str.length < 2) return false;
            const c0 = firstCpOf(str);
            if (c0 === 0x5b) return true;
            const c1 = stringCodePointAt(str, cpLength(c0));
            if (c0 === 0x7b && c1 === 0x5b) return true;
            if (c0 === 0x5c && c1 === 0x5b) return true;
            return false;
        }

        // -- Constructor-string parser --
        function parseConstructorString(input) {
            const tokens = tokenizePattern(input, false, false);
            const result = objectCreate(null);
            let state = "init";
            let tokenIndex = 0;
            let tokenIncrement = 1;
            let componentStart = 0;
            let groupDepth = 0;
            let hostnameBrackets = 0;
            let protocolSpecial = false;

            function safeToken(idx) {
                return idx < tokens.length ? tokens[idx] : tokens[tokens.length - 1];
            }

            function isNonSpecial(idx, value) {
                const tok = safeToken(idx);
                if (tok.value !== value) return false;
                return tok.type === "char" || tok.type === "escaped-char" || tok.type === "invalid-char";
            }

            function isProtocolSuffix() { return isNonSpecial(tokenIndex, ":"); }
            function nextIsAuthoritySlashes() {
                return isNonSpecial(tokenIndex + 1, "/") && isNonSpecial(tokenIndex + 2, "/");
            }
            function isIdentityTerminator() { return isNonSpecial(tokenIndex, "@"); }
            function isPasswordPrefix() { return isNonSpecial(tokenIndex, ":"); }
            function isPortPrefix() { return isNonSpecial(tokenIndex, ":"); }
            function isPathnameStart() { return isNonSpecial(tokenIndex, "/"); }
            function isHashPrefix() { return isNonSpecial(tokenIndex, "#"); }
            function isIpv6Open() { return isNonSpecial(tokenIndex, "["); }
            function isIpv6Close() { return isNonSpecial(tokenIndex, "]"); }

            function isSearchPrefix() {
                if (isNonSpecial(tokenIndex, "?")) return true;
                const tok = tokens[tokenIndex];
                if (tok.value !== "?") return false;
                const prevIndex = tokenIndex - 1;
                if (prevIndex < 0) return true;
                const prev = safeToken(prevIndex);
                if (prev.type === "name" || prev.type === "regexp" || prev.type === "close" || prev.type === "asterisk") {
                    return false;
                }
                return true;
            }

            function makeComponentString() {
                const tok = tokens[tokenIndex];
                const startTok = safeToken(componentStart);
                return stringSlice(input, startTok.index, tok.index);
            }

            function computeProtocolSpecial() {
                const protocolString = makeComponentString();
                const comp = compileComponent(protocolString, canonProtocol, defaultOptions());
                if (protocolMatchesSpecial(comp)) protocolSpecial = true;
            }

            function changeState(newState, skip) {
                if (state !== "init" && state !== "authority" && state !== "done") {
                    defineDataProp(result, state, makeComponentString());
                }
                if (state !== "init" && newState !== "done") {
                    const fromProtocolAuthorityUserPass = state === "protocol" || state === "authority"
                        || state === "username" || state === "password";
                    if (fromProtocolAuthorityUserPass
                        && (newState === "port" || newState === "pathname" || newState === "search" || newState === "hash")
                        && !hasOwn(result, "hostname")) {
                        defineDataProp(result, "hostname", "");
                    }
                    if ((fromProtocolAuthorityUserPass || state === "hostname" || state === "port")
                        && (newState === "search" || newState === "hash")
                        && !hasOwn(result, "pathname")) {
                        defineDataProp(result, "pathname", protocolSpecial ? "/" : "");
                    }
                    if ((state === "protocol" || state === "authority" || state === "username"
                        || state === "password" || state === "hostname" || state === "port" || state === "pathname")
                        && newState === "hash" && !hasOwn(result, "search")) {
                        defineDataProp(result, "search", "");
                    }
                }
                state = newState;
                tokenIndex += skip;
                componentStart = tokenIndex;
                tokenIncrement = 0;
            }

            function rewind() {
                tokenIndex = componentStart;
                tokenIncrement = 0;
            }

            function rewindAndSetState(newState) {
                rewind();
                state = newState;
            }

            while (tokenIndex < tokens.length) {
                tokenIncrement = 1;
                const tok = tokens[tokenIndex];
                if (tok.type === "end") {
                    if (state === "init") {
                        rewind();
                        if (isHashPrefix()) changeState("hash", 1);
                        else if (isSearchPrefix()) changeState("search", 1);
                        else changeState("pathname", 0);
                        tokenIndex += tokenIncrement;
                        continue;
                    }
                    if (state === "authority") {
                        rewindAndSetState("hostname");
                        tokenIndex += tokenIncrement;
                        continue;
                    }
                    changeState("done", 0);
                    break;
                }
                if (tok.type === "open") {
                    groupDepth += 1;
                    tokenIndex += tokenIncrement;
                    continue;
                }
                if (groupDepth > 0) {
                    if (tok.type === "close") groupDepth -= 1;
                    tokenIndex += tokenIncrement;
                    continue;
                }
                if (state === "init") {
                    if (isProtocolSuffix()) rewindAndSetState("protocol");
                } else if (state === "protocol") {
                    if (isProtocolSuffix()) {
                        computeProtocolSpecial();
                        let nextState = "pathname";
                        let skip = 1;
                        if (nextIsAuthoritySlashes()) {
                            nextState = "authority";
                            skip = 3;
                        } else if (protocolSpecial) {
                            nextState = "authority";
                        }
                        changeState(nextState, skip);
                    }
                } else if (state === "authority") {
                    if (isIdentityTerminator()) rewindAndSetState("username");
                    else if (isPathnameStart() || isSearchPrefix() || isHashPrefix()) rewindAndSetState("hostname");
                } else if (state === "username") {
                    if (isPasswordPrefix()) changeState("password", 1);
                    else if (isIdentityTerminator()) changeState("hostname", 1);
                } else if (state === "password") {
                    if (isIdentityTerminator()) changeState("hostname", 1);
                } else if (state === "hostname") {
                    if (isIpv6Open()) hostnameBrackets += 1;
                    else if (isIpv6Close()) hostnameBrackets -= 1;
                    else if (isPortPrefix() && hostnameBrackets === 0) changeState("port", 1);
                    else if (isPathnameStart()) changeState("pathname", 0);
                    else if (isSearchPrefix()) changeState("search", 1);
                    else if (isHashPrefix()) changeState("hash", 1);
                } else if (state === "port") {
                    if (isPathnameStart()) changeState("pathname", 0);
                    else if (isSearchPrefix()) changeState("search", 1);
                    else if (isHashPrefix()) changeState("hash", 1);
                } else if (state === "pathname") {
                    if (isSearchPrefix()) changeState("search", 1);
                    else if (isHashPrefix()) changeState("hash", 1);
                } else if (state === "search") {
                    if (isHashPrefix()) changeState("hash", 1);
                }
                tokenIndex += tokenIncrement;
            }
            if (hasOwn(result, "hostname") && !hasOwn(result, "port")) {
                defineDataProp(result, "port", "");
            }
            return result;
        }

        // -- URLPatternInit processing --
        function extractUrlComponents(urlObj) {
            const protocol = stripTrailingColon(urlGet(urlObj, urlProtocolGet, "protocol"));
            const hostname = urlGet(urlObj, urlHostnameGet, "hostname");
            const pathname = urlGet(urlObj, urlPathnameGet, "pathname");
            const opaque = !isSpecialSchemeName(protocol) && hostname === ""
                && pathname !== "" && stringSlice(pathname, 0, 1) !== "/";
            return {
                protocol: protocol,
                username: urlGet(urlObj, urlUsernameGet, "username"),
                password: urlGet(urlObj, urlPasswordGet, "password"),
                hostname: hostname,
                port: urlGet(urlObj, urlPortGet, "port"),
                pathname: pathname,
                search: stripLeadingChar(urlGet(urlObj, urlSearchGet, "search"), "?"),
                hash: stripLeadingChar(urlGet(urlObj, urlHashGet, "hash"), "#"),
                opaque: opaque,
            };
        }

        function processBaseUrlString(value, type) {
            if (type !== "pattern") return value;
            return escapePatternString(value);
        }

        function isAbsolutePathname(input, type) {
            if (input === "") return false;
            if (stringSlice(input, 0, 1) === "/") return true;
            if (type === "url") return false;
            if (input.length < 2) return false;
            const c0 = stringCharCodeAt(input, 0);
            const c1 = stringCharCodeAt(input, 1);
            if (c0 === 0x5c && c1 === 0x2f) return true;
            if (c0 === 0x7b && c1 === 0x2f) return true;
            return false;
        }

        function processInit(init, type, initial) {
            const result = objectCreate(null);
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                const field = UP_COMPONENTS[i];
                if (initial[field] !== null && initial[field] !== undefined) {
                    defineDataProp(result, field, initial[field]);
                }
            }

            function hasField(name) {
                return hasOwn(init, name);
            }

            function hasNoneOf(names) {
                for (let i = 0; i < names.length; i += 1) {
                    if (hasField(names[i])) return false;
                }
                return true;
            }

            let baseFields = null;
            if (hasField("baseURL")) {
                let baseObj;
                try {
                    baseObj = newUrlObject(init.baseURL);
                } catch { throw upTypeError("Invalid URLPattern baseURL"); }
                baseFields = extractUrlComponents(baseObj);
                if (!hasField("protocol")) {
                    defineDataProp(result, "protocol", processBaseUrlString(baseFields.protocol, type));
                }
                if (type !== "pattern" && hasNoneOf(["protocol", "hostname", "port", "username"])) {
                    defineDataProp(result, "username", processBaseUrlString(baseFields.username, type));
                }
                if (type !== "pattern" && hasNoneOf(["protocol", "hostname", "port", "username", "password"])) {
                    defineDataProp(result, "password", processBaseUrlString(baseFields.password, type));
                }
                if (!hasField("protocol") && !hasField("hostname")) {
                    defineDataProp(result, "hostname", processBaseUrlString(baseFields.hostname, type));
                }
                if (hasNoneOf(["protocol", "hostname", "port"])) {
                    defineDataProp(result, "port", baseFields.port);
                }
                if (hasNoneOf(["protocol", "hostname", "port", "pathname"])) {
                    defineDataProp(result, "pathname", processBaseUrlString(baseFields.pathname, type));
                }
                if (hasNoneOf(["protocol", "hostname", "port", "pathname", "search"])) {
                    defineDataProp(result, "search", processBaseUrlString(baseFields.search, type));
                }
                if (hasNoneOf(["protocol", "hostname", "port", "pathname", "search", "hash"])) {
                    defineDataProp(result, "hash", processBaseUrlString(baseFields.hash, type));
                }
            }

            if (hasField("protocol")) {
                const stripped = stripTrailingColon(init.protocol);
                defineDataProp(result, "protocol", type === "pattern" ? stripped : canonProtocol(stripped));
            }
            if (hasField("username")) {
                defineDataProp(result, "username", type === "pattern" ? init.username : canonUsername(init.username));
            }
            if (hasField("password")) {
                defineDataProp(result, "password", type === "pattern" ? init.password : canonPassword(init.password));
            }
            if (hasField("hostname")) {
                defineDataProp(result, "hostname", type === "pattern" ? init.hostname : canonHostname(init.hostname));
            }
            const resultProtocol = hasOwn(result, "protocol") ? result.protocol : "";
            if (hasField("port")) {
                defineDataProp(
                    result,
                    "port",
                    type === "pattern" ? init.port : canonPortWithProtocol(init.port, resultProtocol),
                );
            }
            if (hasField("pathname")) {
                let pathnameValue = init.pathname;
                if (baseFields !== null && !baseFields.opaque && !isAbsolutePathname(pathnameValue, type)) {
                    const basePath = processBaseUrlString(baseFields.pathname, type);
                    const slashIndex = upStringLastIndexOf(basePath, "/");
                    if (slashIndex >= 0) {
                        pathnameValue = stringSlice(basePath, 0, slashIndex + 1) + pathnameValue;
                    }
                }
                let processedPathname;
                if (type === "pattern") {
                    processedPathname = pathnameValue;
                } else if (isSpecialSchemeName(resultProtocol) || resultProtocol === "") {
                    processedPathname = canonPathname(pathnameValue);
                } else {
                    processedPathname = canonOpaquePathname(pathnameValue);
                }
                defineDataProp(result, "pathname", processedPathname);
            }
            if (hasField("search")) {
                const strippedSearch = stripLeadingChar(init.search, "?");
                defineDataProp(result, "search", type === "pattern" ? strippedSearch : canonSearch(strippedSearch));
            }
            if (hasField("hash")) {
                const strippedHash = stripLeadingChar(init.hash, "#");
                defineDataProp(result, "hash", type === "pattern" ? strippedHash : canonHash(strippedHash));
            }
            return result;
        }

        function createPatternComponents(init, ignoreCase) {
            const initial = {
                protocol: null, username: null, password: null, hostname: null,
                port: null, pathname: null, search: null, hash: null,
            };
            const processed = processInit(init, "pattern", initial);
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                const field = UP_COMPONENTS[i];
                if (!hasOwn(processed, field)) defineDataProp(processed, field, "*");
            }
            const cleanedPort = stripTabsAndNewlines(processed.port);
            if (isSpecialSchemeName(processed.protocol) && isAllDigits(cleanedPort)) {
                const numericPort = parseDigitsBounded(cleanedPort);
                if (defaultPortFor(processed.protocol) === numericPort) {
                    defineDataProp(processed, "port", "");
                }
            }
            let totalPatternLength = 0;
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                totalPatternLength += processed[UP_COMPONENTS[i]].length;
            }
            if (totalPatternLength > UP_MAX_TOTAL_INPUT_LENGTH) {
                throw upRangeError("URLPattern component patterns exceed maximum total length");
            }
            const components = objectCreate(null);
            const protocolComp = compileComponent(processed.protocol, canonProtocol, defaultOptions());
            defineDataProp(components, "protocol", protocolComp);
            defineDataProp(components, "username", compileComponent(processed.username, canonUsername, defaultOptions()));
            defineDataProp(components, "password", compileComponent(processed.password, canonPassword, defaultOptions()));
            const ipv6 = isIpv6HostnamePattern(processed.hostname);
            defineDataProp(
                components,
                "hostname",
                compileComponent(processed.hostname, ipv6 ? canonIpv6Hostname : canonHostname, hostnameOptions(ipv6)),
            );
            defineDataProp(components, "port", compileComponent(processed.port, canonPortPiece, defaultOptions()));
            const special = protocolMatchesSpecial(protocolComp);
            const pathnameOpts = special
                ? { delimiter: "/", prefix: "/", ignoreCase: ignoreCase }
                : { delimiter: "", prefix: "", ignoreCase: ignoreCase };
            defineDataProp(
                components,
                "pathname",
                compileComponent(processed.pathname, special ? canonPathname : canonOpaquePathname, pathnameOpts),
            );
            const searchOpts = { delimiter: "", prefix: "", ignoreCase: ignoreCase };
            defineDataProp(components, "search", compileComponent(processed.search, canonSearch, searchOpts));
            const hashOpts = { delimiter: "", prefix: "", ignoreCase: ignoreCase };
            defineDataProp(components, "hash", compileComponent(processed.hash, canonHash, hashOpts));
            let totalGroups = 0;
            let totalStates = 0;
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                const comp = components[UP_COMPONENTS[i]];
                totalGroups += comp.numGroups;
                totalStates += comp.prog.length;
            }
            if (totalGroups > UP_MAX_TOTAL_GROUPS) {
                throw upRangeError("URLPattern exceeds maximum total group count");
            }
            if (totalStates > UP_MAX_TOTAL_NFA_STATES) {
                throw upRangeError("URLPattern exceeds maximum total state count");
            }
            return components;
        }

        // -- Dictionary reading --
        function readInitField(obj, key) {
            // Walk the prototype chain up to (but excluding)
            // Object.prototype: inherited properties defined directly on
            // Object.prototype (e.g. a polluted Object.prototype.ignoreCase
            // reached via [], a URL instance, or Object.create({})) must
            // never leak into init/options records.
            let cur = obj;
            while (cur !== null && cur !== undefined) {
                if (cur === objectPrototype) return undefined;
                if (hasOwn(cur, key)) return obj[key];
                try { cur = upGetPrototypeOf(cur); } catch { return obj[key]; }
            }
            return undefined;
        }

        function readInitRecord(obj) {
            const record = objectCreate(null);
            const fields = ["baseURL", "hash", "hostname", "password", "pathname", "port", "protocol", "search", "username"];
            for (let i = 0; i < fields.length; i += 1) {
                const field = fields[i];
                const raw = readInitField(obj, field);
                if (raw === undefined) continue;
                defineDataProp(record, field, toUsvString(raw, UP_MAX_INPUT_LENGTH));
            }
            return record;
        }

        function readIgnoreCase(optionsRaw) {
            if (optionsRaw === undefined || optionsRaw === null) return false;
            if (typeof optionsRaw !== "object" && typeof optionsRaw !== "function") {
                throw upTypeError("URLPatternOptions must be an object");
            }
            return upBoolean(readInitField(optionsRaw, "ignoreCase"));
        }

        function convertBaseArg(value) {
            if (typeof value === "string") return sanitizeUsv(value, UP_MAX_INPUT_LENGTH);
            if (value === null) return "null";
            if (typeof value === "symbol") throw upTypeError("URLPattern baseURL must be a string");
            if (isUrlBrand(value)) return sanitizeUsv(urlGet(value, urlHrefGet, "href"), UP_MAX_INPUT_LENGTH);
            return sanitizeUsv(stringCoerce(value), UP_MAX_INPUT_LENGTH);
        }

        const patternState = new makeWeakMap();

        function getPatternState(obj) {
            return obj !== null && (typeof obj === "object" || typeof obj === "function")
                ? weakMapGet(patternState, obj)
                : undefined;
        }

        function requirePatternState(obj) {
            const state = getPatternState(obj);
            if (!state) throw upTypeError("Illegal invocation");
            return state;
        }

        function createPatternFromString(str, baseURLStr) {
            const cleanStr = sanitizeUsv(str, UP_MAX_PATTERN_LENGTH);
            const init = parseConstructorString(cleanStr);
            if (baseURLStr === null && !hasOwn(init, "protocol")) {
                throw upTypeError("URLPattern string input requires a protocol or a baseURL");
            }
            if (baseURLStr !== null) defineDataProp(init, "baseURL", baseURLStr);
            return init;
        }

        function matchPattern(self, input, baseURLArg) {
            const state = requirePatternState(self);
            const inputs = [];
            let values = {
                protocol: "", username: "", password: "", hostname: "",
                port: "", pathname: "", search: "", hash: "",
            };
            if (input === null) {
                apush(inputs, input);
                const initEmpty = objectCreate(null);
                values = processInit(initEmpty, "url", {
                    protocol: "", username: "", password: "", hostname: "",
                    port: "", pathname: "", search: "", hash: "",
                });
            } else if (typeof input === "string") {
                const inputStr = sanitizeUsv(input, UP_MAX_INPUT_LENGTH);
                if (inputStr.length > UP_MAX_INPUT_LENGTH) {
                    throw upRangeError("URLPattern input exceeds maximum length");
                }
                apush(inputs, inputStr);
                const hasBase = baseURLArg !== undefined;
                let baseStr = null;
                if (hasBase) {
                    baseStr = convertBaseArg(baseURLArg);
                    if (baseStr.length > UP_MAX_INPUT_LENGTH) {
                        throw upRangeError("URLPattern baseURL exceeds maximum length");
                    }
                    apush(inputs, baseStr);
                    try {
                        newUrlObject(baseStr);
                    } catch { return null; }
                }
                let parsedUrl;
                try {
                    parsedUrl = hasBase ? newUrlObject(inputStr, baseStr) : newUrlObject(inputStr);
                } catch { return null; }
                const extracted = extractUrlComponents(parsedUrl);
                values = {
                    protocol: extracted.protocol,
                    username: extracted.username,
                    password: extracted.password,
                    hostname: extracted.hostname,
                    port: extracted.port,
                    pathname: extracted.pathname,
                    search: extracted.search,
                    hash: extracted.hash,
                };
            } else if (typeof input === "object" || typeof input === "function") {
                if (baseURLArg !== undefined) {
                    throw upTypeError("baseURL cannot be provided with a URLPatternInit input");
                }
                apush(inputs, input);
                const initRecord = readInitRecord(input);
                const checkFields = ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash", "baseURL"];
                for (let i = 0; i < checkFields.length; i += 1) {
                    const field = checkFields[i];
                    if (hasOwn(initRecord, field) && initRecord[field].length > UP_MAX_INPUT_LENGTH) {
                        throw upRangeError("URLPattern input exceeds maximum length");
                    }
                }
                let processed;
                try {
                    processed = processInit(initRecord, "url", {
                        protocol: "", username: "", password: "", hostname: "",
                        port: "", pathname: "", search: "", hash: "",
                    });
                } catch { return null; }
                values = {
                    protocol: processed.protocol,
                    username: processed.username,
                    password: processed.password,
                    hostname: processed.hostname,
                    port: processed.port,
                    pathname: processed.pathname,
                    search: processed.search,
                    hash: processed.hash,
                };
            } else {
                throw upTypeError("URLPattern input must be a string or an object");
            }

            let totalInputLength = 0;
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                totalInputLength += values[UP_COMPONENTS[i]].length;
            }
            if (totalInputLength > UP_MAX_TOTAL_INPUT_LENGTH) {
                throw upRangeError("URLPattern input exceeds maximum total length");
            }
            const matched = objectCreate(null);
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                const field = UP_COMPONENTS[i];
                const inputValue = values[field];
                if (inputValue.length > UP_MAX_INPUT_LENGTH) {
                    throw upRangeError("URLPattern input exceeds maximum length");
                }
                const comp = state.components[field];
                const result = matchComponent(comp, inputValue);
                if (result === null) return null;
                defineDataProp(matched, field, result);
            }
            const resultObj = {};
            defineDataProp(resultObj, "inputs", inputs);
            for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                const field = UP_COMPONENTS[i];
                const comp = state.components[field];
                const inputValue = values[field];
                const matchedResult = matched[field];
                const compResult = {};
                defineDataProp(compResult, "input", inputValue);
                const groups = {};
                for (let gi = 0; gi < comp.groupNames.length; gi += 1) {
                    const groupName = comp.groupNames[gi];
                    const startPos = matchedResult.slots[gi * 2];
                    const endPos = matchedResult.slots[gi * 2 + 1];
                    let groupValue;
                    if (startPos === -1 || endPos === -1) {
                        groupValue = undefined;
                    } else {
                        groupValue = stringSlice(
                            inputValue,
                            matchedResult.offsets[startPos],
                            matchedResult.offsets[endPos],
                        );
                    }
                    defineDataProp(groups, groupName, groupValue);
                }
                defineDataProp(compResult, "groups", groups);
                defineDataProp(resultObj, field, compResult);
            }
            return resultObj;
        }

        class URLPattern {
            constructor(input = {}, baseURLArg = undefined, optionsArg = undefined) {
                const argc = arguments.length;
                if (argc > 3) throw upTypeError("URLPattern constructor takes at most 3 arguments");
                let baseURLStr = null;
                let optionsRaw = undefined;
                let hasOptions = false;
                if (argc >= 2) {
                    const second = arguments[1];
                    if (typeof second === "string") {
                        baseURLStr = sanitizeUsv(second, UP_MAX_INPUT_LENGTH);
                        if (argc >= 3) {
                            optionsRaw = arguments[2];
                            hasOptions = true;
                        }
                    } else if (second !== null && second !== undefined
                        && (typeof second === "object" || typeof second === "function")) {
                        if (argc >= 3) throw upTypeError("URLPattern constructor takes at most 2 arguments with an options object");
                        optionsRaw = second;
                        hasOptions = true;
                    } else if (second === undefined || second === null) {
                        if (argc >= 3) throw upTypeError("URLPattern constructor arguments are invalid");
                    } else {
                        throw upTypeError("URLPattern constructor second argument must be a string or an object");
                    }
                }
                void baseURLArg;
                void optionsArg;
                const ignoreCase = hasOptions ? readIgnoreCase(optionsRaw) : false;
                let init;
                if (input === null) {
                    init = objectCreate(null);
                } else if (typeof input === "string") {
                    init = createPatternFromString(input, baseURLStr);
                } else if (typeof input === "object" || typeof input === "function") {
                    if (baseURLStr !== null) {
                        throw upTypeError("baseURL cannot be provided with a URLPatternInit input");
                    }
                    init = readInitRecord(input);
                } else {
                    throw upTypeError("URLPattern input must be a string or an object");
                }
                const components = createPatternComponents(init, ignoreCase);
                let hasRegExpGroups = false;
                for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
                    if (components[UP_COMPONENTS[i]].hasRegExpGroups) hasRegExpGroups = true;
                }
                weakMapSet(patternState, this, {
                    components: components,
                    hasRegExpGroups: hasRegExpGroups,
                });
            }

            get protocol() { return requirePatternState(this).components.protocol.patternString; }
            get username() { return requirePatternState(this).components.username.patternString; }
            get password() { return requirePatternState(this).components.password.patternString; }
            get hostname() { return requirePatternState(this).components.hostname.patternString; }
            get port() { return requirePatternState(this).components.port.patternString; }
            get pathname() { return requirePatternState(this).components.pathname.patternString; }
            get search() { return requirePatternState(this).components.search.patternString; }
            get hash() { return requirePatternState(this).components.hash.patternString; }
            get hasRegExpGroups() { return requirePatternState(this).hasRegExpGroups; }

            test(input = {}, baseURL = undefined) {
                return matchPattern(this, input, baseURL) !== null;
            }

            exec(input = {}, baseURL = undefined) {
                return matchPattern(this, input, baseURL);
            }
        }

        // WebIDL-style descriptors: enumerable accessors/methods that stay
        // configurable for the internal realm machinery but expose no
        // setters on the component attributes.
        for (let i = 0; i < UP_COMPONENTS.length; i += 1) {
            const field = UP_COMPONENTS[i];
            const desc = getOwnPropertyDescriptor(URLPattern.prototype, field);
            if (desc && typeof desc.get === "function") {
                objectDefineProperty(URLPattern.prototype, field, {
                    __proto__: null,
                    get: desc.get,
                    set: undefined,
                    enumerable: true,
                    configurable: true,
                });
            }
        }
        {
            const desc = getOwnPropertyDescriptor(URLPattern.prototype, "hasRegExpGroups");
            if (desc && typeof desc.get === "function") {
                objectDefineProperty(URLPattern.prototype, "hasRegExpGroups", {
                    __proto__: null,
                    get: desc.get,
                    set: undefined,
                    enumerable: true,
                    configurable: true,
                });
            }
            const testDesc = getOwnPropertyDescriptor(URLPattern.prototype, "test");
            if (testDesc && typeof testDesc.value === "function") {
                objectDefineProperty(URLPattern.prototype, "test", {
                    __proto__: null,
                    value: testDesc.value,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            const execDesc = getOwnPropertyDescriptor(URLPattern.prototype, "exec");
            if (execDesc && typeof execDesc.value === "function") {
                objectDefineProperty(URLPattern.prototype, "exec", {
                    __proto__: null,
                    value: execDesc.value,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        }
        objectDefineProperty(URLPattern.prototype, upSymbolToStringTag, {
            __proto__: null,
            value: "URLPattern",
            writable: false,
            enumerable: false,
            configurable: true,
        });

        return { URLPattern: URLPattern };
    }
