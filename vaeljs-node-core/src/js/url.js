    // -------------------------------------------------------------------------
    // node:url legacy API (url.parse / url.format / url.resolve / Url)
    // -------------------------------------------------------------------------
    // Matches `vaeljs-node-core` `url::MAX_URL_BYTES` (64 KiB). Legacy parse
    // measures UTF-16 code units, which equals bytes for the ASCII inputs the
    // host cap is tested with. Reject before trim/slice.
    const MAX_URL_LENGTH = 64 * 1024;
    // Legacy `format` output budget (16 MiB), checked on the assembled
    // string so field expansion cannot allocate unbounded output.
    const MAX_LEGACY_FORMAT_LENGTH = 16 * 1024 * 1024;

    function assertLegacyFormatBudget(out) {
        if (out.length > MAX_LEGACY_FORMAT_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `formatted URL exceeds maximum length of ${MAX_LEGACY_FORMAT_LENGTH} bytes`,
            );
        }
        return out;
    }

    const SLASHED_PROTOCOLS = objectCreate(null);
    SLASHED_PROTOCOLS["http:"] = true;
    SLASHED_PROTOCOLS["https:"] = true;
    SLASHED_PROTOCOLS["ftp:"] = true;
    SLASHED_PROTOCOLS["gopher:"] = true;
    SLASHED_PROTOCOLS["file:"] = true;
    SLASHED_PROTOCOLS["ws:"] = true;
    SLASHED_PROTOCOLS["wss:"] = true;

    // WHATWG special schemes except `file:`. Legacy parsing recognizes their
    // authority with zero, one, or many leading slashes, matching `new URL`.
    const SPECIAL_AUTHORITY_PROTOCOLS = objectCreate(null);
    SPECIAL_AUTHORITY_PROTOCOLS["http:"] = true;
    SPECIAL_AUTHORITY_PROTOCOLS["https:"] = true;
    SPECIAL_AUTHORITY_PROTOCOLS["ftp:"] = true;
    SPECIAL_AUTHORITY_PROTOCOLS["ws:"] = true;
    SPECIAL_AUTHORITY_PROTOCOLS["wss:"] = true;

    // Node's legacy `url.parse` treats `javascript:` as an opaque scheme:
    // its remainder is neither authority-parsed nor legacy-escaped. This
    // is a syntax rule from Node's parser, not a security filter.
    const LEGACY_OPAQUE_UNESCAPED_PROTOCOLS = objectCreate(null);
    LEGACY_OPAQUE_UNESCAPED_PROTOCOLS["javascript:"] = true;

    function Url() {
        this.protocol = null;
        this.slashes = null;
        this.auth = null;
        this.host = null;
        this.port = null;
        this.hostname = null;
        this.hash = null;
        this.search = null;
        this.query = null;
        this.pathname = null;
        this.path = null;
        this.href = null;
    }

    function assertUrlString(value, name) {
        if (typeof value !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "${name}" argument must be of type string.${formatArgTypeReceived(value)}`,
            );
        }
        return value;
    }

    function ownUrlField(obj, key) {
        if (obj === null || typeof obj !== "object") return undefined;
        return ownOpt(obj, key);
    }

    function ensureLeading(value, prefix) {
        if (value === null || value === undefined || value === "") return "";
        const text = stringCoerce(value);
        return stringStartsWith(text, prefix) ? text : prefix + text;
    }

    function stringifyQueryObject(query) {
        if (query === null || typeof query !== "object") return "";
        return qsStringify(query);
    }

    function invalidLegacyUrlError(input) {
        const err = makeNodeError(makeTypeError, "ERR_INVALID_URL", "Invalid URL");
        defineDataProp(err, "input", input);
        return err;
    }

    function containsAnyChar(str, chars) {
        for (let i = 0; i < str.length; i += 1) {
            if (stringIndexOf(chars, stringSlice(str, i, i + 1)) !== -1) return true;
        }
        return false;
    }

    // Node's `parseHost` + `getHostname` + IDNA validation for the legacy
    // parser (NURL-03/04). Returns any pathname prefix displaced from the
    // hostname by an invalid character.
    function parseHostRaw(out, hostRaw, originalUrl) {
        let hostname = hostRaw;
        let port = null;
        let scan = hostname.length;
        while (scan > 0) {
            const code = bootStringCharCodeAt(hostname, scan - 1);
            if (code >= 48 && code <= 57) scan -= 1;
            else break;
        }
        if (scan > 0 && bootStringCharCodeAt(hostname, scan - 1) === 58) {
            const portText = stringSlice(hostname, scan);
            if (portText !== "") port = portText;
            hostname = stringSlice(hostname, 0, scan - 1);
        }

        const ipv6 = hostname.length >= 2
            && hostname[0] === "["
            && hostname[hostname.length - 1] === "]";
        let remainderPrefix = "";
        if (!ipv6) {
            for (let i = 0; i < hostname.length; i += 1) {
                const code = bootStringCharCodeAt(hostname, i);
                if (code === 47 || code === 92 || code === 35 || code === 63 || code === 58) {
                    if (code === 58) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_VALUE",
                            "Invalid port in url",
                        );
                    }
                    remainderPrefix = "/" + stringSlice(hostname, i);
                    hostname = stringSlice(hostname, 0, i);
                    break;
                }
            }
        }

        if (hostname.length > 255) {
            hostname = "";
        } else {
            hostname = stringToLowerCase(hostname);
        }
        out.port = port;
        if (hostname === "") {
            out.hostname = "";
            out.host = port !== null ? `:${port}` : "";
            return remainderPrefix;
        }
        if (ipv6) {
            if (containsAnyChar(hostname, "\u0000\t\n\r #%/<>?@\\^|")) {
                throw invalidLegacyUrlError(originalUrl);
            }
            out.host = hostname + (port !== null ? `:${port}` : "");
            out.hostname = stringSlice(hostname, 1, hostname.length - 1);
            return remainderPrefix;
        }
        const ascii = domainToASCII(hostname);
        if (ascii === "" || containsAnyChar(ascii, "\u0000\t\n\r #%/:<>?@[\\]^|")) {
            throw invalidLegacyUrlError(originalUrl);
        }
        out.hostname = ascii;
        out.host = ascii + (port !== null ? `:${port}` : "");
        return remainderPrefix;
    }

    function autoEscapeLegacyRest(restStr) {
        let out = "";
        let last = 0;
        for (let i = 0; i < restStr.length; i += 1) {
            let esc = null;
            switch (bootStringCharCodeAt(restStr, i)) {
                case 9: esc = "%09"; break;
                case 10: esc = "%0A"; break;
                case 13: esc = "%0D"; break;
                case 32: esc = "%20"; break;
                case 34: esc = "%22"; break;
                case 39: esc = "%27"; break;
                case 60: esc = "%3C"; break;
                case 62: esc = "%3E"; break;
                case 92: esc = "%5C"; break;
                case 94: esc = "%5E"; break;
                case 96: esc = "%60"; break;
                case 123: esc = "%7B"; break;
                case 124: esc = "%7C"; break;
                case 125: esc = "%7D"; break;
                default: break;
            }
            if (esc !== null) {
                if (i > last) out += stringSlice(restStr, last, i);
                out += esc;
                last = i + 1;
            }
        }
        if (last === 0) return restStr;
        if (last < restStr.length) out += stringSlice(restStr, last);
        return out;
    }

    function looksLikeWindowsDriveAuthority(afterSlashes) {
        if (afterSlashes.length < 2) return false;
        const first = bootStringCharCodeAt(afterSlashes, 0);
        const second = bootStringCharCodeAt(afterSlashes, 1);
        if (!((first >= 0x41 && first <= 0x5a) || (first >= 0x61 && first <= 0x7a))) return false;
        if (second !== 58 && second !== 124) return false;
        return afterSlashes.length === 2
            || stringSlice(afterSlashes, 2, 3) === "/"
            || stringSlice(afterSlashes, 2, 3) === "\\";
    }

    function joinPathAndSearch(pathname, search) {
        if (pathname === null && (search === null || search === undefined || search === "")) return null;
        return `${pathname || ""}${search || ""}`;
    }

    function isLegacyAuthByteSafe(code) {
        return (code >= 0x30 && code <= 0x39)
            || (code >= 0x41 && code <= 0x5a)
            || (code >= 0x61 && code <= 0x7a)
            || code === 0x21 || code === 0x27 || code === 0x28 || code === 0x29
            || code === 0x2a || code === 0x2d || code === 0x2e || code === 0x5f
            || code === 0x7e || code === 0x3a;
    }

    // Node's `noEscapeAuth` table: percent-encode every byte outside the
    // unreserved + sub-delims + ':' set so auth cannot inject a host delimiter.
    function encodeLegacyAuth(auth) {
        // Length-check the auth input BEFORE handing it to the Rust
        // buffer decode. The UTF-16 length check alone lets 16M 3-byte
        // BMP chars through, which would allocate a 48 MiB decode
        // buffer, so measure the UTF-8 byte length first (surrogate
        // pairs count 4 bytes, lone surrogates 3) and bail as soon as
        // the budget is crossed — before `host.bufferDecode` runs.
        let utf8Length = 0;
        for (let i = 0; i < auth.length; i += 1) {
            const code = bootStringCharCodeAt(auth, i);
            if (code < 0x80) {
                utf8Length += 1;
            } else if (code < 0x800) {
                utf8Length += 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < auth.length ? bootStringCharCodeAt(auth, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    utf8Length += 4;
                    i += 1;
                } else {
                    utf8Length += 3;
                }
            } else {
                utf8Length += 3;
            }
            if (utf8Length > MAX_LEGACY_FORMAT_LENGTH) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    `formatted URL exceeds maximum length of ${MAX_LEGACY_FORMAT_LENGTH} bytes`,
                );
            }
        }
        const bytes = host.bufferDecode(auth, "utf8");
        if (bytes.length > MAX_LEGACY_FORMAT_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `formatted URL exceeds maximum length of ${MAX_LEGACY_FORMAT_LENGTH} bytes`,
            );
        }
        const hex = "0123456789ABCDEF";
        let out = "";
        for (let i = 0; i < bytes.length; i++) {
            const b = bytes[i];
            if (isLegacyAuthByteSafe(b)) {
                out += stringFromCharCode(b);
            } else {
                out += `%${hex[(b >> 4) & 0x0f]}${hex[b & 0x0f]}`;
            }
            // Percent-expansion is 3x per unsafe byte: budget the
            // output incrementally so e.g. `"@".repeat(6_000_000)`
            // rejects during encoding instead of after allocating
            // the full 18 MiB string.
            assertLegacyFormatBudget(out);
        }
        return out;
    }

    function escapeLegacyPathname(pathname) {
        if (stringIndexOf(pathname, "#") === -1 && stringIndexOf(pathname, "?") === -1) return pathname;
        let out = "";
        for (let i = 0; i < pathname.length; i++) {
            const code = bootStringCharCodeAt(pathname, i);
            if (code === 35) out += "%23";
            else if (code === 63) out += "%3F";
            else out += stringSlice(pathname, i, i + 1);
            // The 3x expansion is budgeted as it grows, not after the
            // whole escaped string has been allocated.
            assertLegacyFormatBudget(out);
        }
        return out;
    }

    function escapeLegacySearch(search) {
        if (stringIndexOf(search, "#") === -1) return search;
        let out = "";
        for (let i = 0; i < search.length; i++) {
            const code = bootStringCharCodeAt(search, i);
            out += code === 35 ? "%23" : stringSlice(search, i, i + 1);
            assertLegacyFormatBudget(out);
        }
        return out;
    }

    function formatLegacy(urlObject) {
        if (urlObject instanceof URL) {
            return urlObject.href;
        }
        const protocolRaw = ownUrlField(urlObject, "protocol");
        let protocol = protocolRaw === undefined || protocolRaw === null ? "" : stringCoerce(protocolRaw);
        if (protocol && !stringEndsWith(protocol, ":")) protocol += ":";
        protocol = stringToLowerCase(protocol);

        const slashesOwn = ownUrlField(urlObject, "slashes");
        const authRaw = ownUrlField(urlObject, "auth");
        const authText = authRaw === undefined || authRaw === null ? "" : stringCoerce(authRaw);
        const auth = authText ? `${encodeLegacyAuth(authText)}@` : "";

        // Read `host` exactly once (getters must not fire twice).
        const hostField = ownUrlField(urlObject, "host");
        let host = hostField;
        if (host === undefined || host === null || host === "") {
            const hostname = ownUrlField(urlObject, "hostname");
            const port = ownUrlField(urlObject, "port");
            if (hostname !== undefined && hostname !== null && hostname !== "") {
                const name = stringCoerce(hostname);
                const wrapped = stringIndexOf(name, ":") !== -1 && !stringStartsWith(name, "[") ? `[${name}]` : name;
                host = port !== undefined && port !== null && port !== "" ? `${wrapped}:${port}` : wrapped;
            } else {
                host = "";
            }
        } else {
            host = stringCoerce(host);
        }

        const hasHost = host !== undefined && host !== null && (host !== "" || hostField === "");
        const slashedProtocol = !!SLASHED_PROTOCOLS[protocol];
        const slashes = slashesOwn === true || (slashedProtocol && hasHost && host !== undefined && (host !== "" || protocol === "file:"));

        let pathname = ownUrlField(urlObject, "pathname");
        pathname = pathname === undefined || pathname === null ? "" : stringCoerce(pathname);
        if (pathname && hasHost && host !== "" && !stringStartsWith(pathname, "/") && !stringStartsWith(pathname, "\\")) {
            pathname = `/${pathname}`;
        }
        if (!pathname && slashes && slashedProtocol && protocol !== "file:") {
            pathname = "/";
        }
        if (!pathname && protocol === "file:" && slashes) {
            pathname = "/";
        }
        assertLegacyFormatBudget(pathname);
        pathname = escapeLegacyPathname(pathname);

        let search = ownUrlField(urlObject, "search");
        if (search === undefined || search === null || search === "") {
            const query = ownUrlField(urlObject, "query");
            if (query !== undefined && query !== null && typeof query === "object") {
                const serialized = stringifyQueryObject(query);
                search = serialized ? `?${serialized}` : "";
            } else {
                search = "";
            }
        } else {
            search = ensureLeading(search, "?");
        }
        assertLegacyFormatBudget(search);
        search = escapeLegacySearch(search);

        let hash = ownUrlField(urlObject, "hash");
        hash = hash === undefined || hash === null || hash === "" ? "" : ensureLeading(hash, "#");

        let slash = slashes ? "//" : "";
        const hostPart = slashes || hasHost ? stringCoerce(host || "") : "";
        if (!slash && !hostPart && protocol === "file:") {
            // A bare `file:` still gets an empty authority (`file://...`).
            slash = "//";
        }
        return assertLegacyFormatBudget(`${protocol}${slash}${auth}${hostPart}${pathname}${search}${hash}`);
    }

    function unicodeHref(href, hostname) {
        if (!hostname || hostname[0] === "[") return href;
        const unicodeHost = domainToUnicode(hostname);
        if (unicodeHost === hostname) return href;
        const schemeEnd = stringIndexOf(href, "://");
        const authorityStart = schemeEnd !== -1 ? schemeEnd + 3 : (stringStartsWith(href, "//") ? 2 : 0);
        let authorityEnd = href.length;
        for (let i = authorityStart; i < href.length; i += 1) {
            const code = bootStringCharCodeAt(href, i);
            if (code === 47 || code === 63 || code === 35) {
                authorityEnd = i;
                break;
            }
        }
        const authority = stringSlice(href, authorityStart, authorityEnd);
        const hostStart = stringLastIndexOf(authority, "@") + 1;
        const hostPart = stringSlice(authority, hostStart);
        if (!stringStartsWith(hostPart, hostname)) return href;
        const newAuthority = stringSlice(authority, 0, hostStart)
            + unicodeHost
            + stringSlice(hostPart, hostname.length);
        return stringSlice(href, 0, authorityStart) + newAuthority + stringSlice(href, authorityEnd);
    }

    function formatUrl(urlObject, options) {
        if (typeof urlObject === "string") {
            return formatUrl(parseUrl(urlObject), options);
        }
        if (urlObject instanceof URL) {
            let fragment = true;
            let unicode = false;
            let search = true;
            let auth = true;
            if (options !== undefined && options !== null) {
                if (typeof options !== "object" && typeof options !== "function") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
                    );
                }
                // Own properties only, each read exactly once.
                const optFragment = ownOpt(options, "fragment");
                if (optFragment != null) fragment = !!optFragment;
                const optUnicode = ownOpt(options, "unicode");
                if (optUnicode != null) unicode = !!optUnicode;
                const optSearch = ownOpt(options, "search");
                if (optSearch != null) search = !!optSearch;
                const optAuth = ownOpt(options, "auth");
                if (optAuth != null) auth = !!optAuth;
            }
            if (fragment && search && auth && !unicode) return urlObject.href;
            const copy = new URL(urlObject.href);
            if (!auth) {
                copy.username = "";
                copy.password = "";
            }
            if (!fragment) copy.hash = "";
            if (!search) copy.search = "";
            return unicode ? unicodeHref(copy.href, copy.hostname) : copy.href;
        }
        if (urlObject === null || typeof urlObject !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "urlObject" argument must be one of type object or string.${formatArgTypeReceived(urlObject)}`,
            );
        }
        return formatLegacy(urlObject);
    }

    function applyParsed(target, parsed) {
        target.protocol = parsed.protocol;
        target.slashes = parsed.slashes;
        target.auth = parsed.auth;
        target.host = parsed.host;
        target.port = parsed.port;
        target.hostname = parsed.hostname;
        target.hash = parsed.hash;
        target.search = parsed.search;
        target.query = parsed.query;
        target.pathname = parsed.pathname;
        target.path = parsed.path;
        target.href = parsed.href;
        return target;
    }

    function parseUrl(urlString, parseQueryString, slashesDenoteHost) {
        const rawInput = assertUrlString(urlString, "url");
        if (rawInput.length > MAX_URL_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The "url" argument must be <= ${MAX_URL_LENGTH} characters`,
            );
        }
        // WHATWG URL preprocessing removes ASCII tab/LF/CR anywhere before
        // trimming, so legacy parsing cannot smuggle a scheme past them.
        let tabStripped = "";
        for (let i = 0; i < rawInput.length; i++) {
            const code = bootStringCharCodeAt(rawInput, i);
            if (code !== 9 && code !== 10 && code !== 13) tabStripped += stringSlice(rawInput, i, i + 1);
        }
        const trimmed = stringTrim(tabStripped);
        // Match Node's pre-pass: backslashes before the query/fragment are
        // treated as path separators, so '\' can never appear in an authority.
        let raw = "";
        let splitSeen = false;
        for (let i = 0; i < trimmed.length; i++) {
            const code = bootStringCharCodeAt(trimmed, i);
            if (!splitSeen && (code === 63 || code === 35)) splitSeen = true;
            raw += !splitSeen && code === 92 ? "/" : stringSlice(trimmed, i, i + 1);
        }
        const out = new Url();
        let rest = raw;

        const hashAt = stringIndexOf(rest, "#");
        if (hashAt !== -1) {
            out.hash = stringSlice(rest, hashAt);
            rest = stringSlice(rest, 0, hashAt);
        }

        const searchAt = stringIndexOf(rest, "?");
        if (searchAt !== -1) {
            out.search = stringSlice(rest, searchAt);
            const queryText = stringSlice(rest, searchAt + 1);
            out.query = parseQueryString ? qsParse(queryText) : queryText;
            rest = stringSlice(rest, 0, searchAt);
        } else if (parseQueryString) {
            out.query = qsParse("");
        }

        const protoMatch = vmRegexExec(/^([a-zA-Z][a-zA-Z0-9+.-]*):/, rest);
        if (protoMatch) {
            out.protocol = `${stringToLowerCase(protoMatch[1])}:`;
            rest = stringSlice(rest, protoMatch[0].length);
        }

        const denote = !!slashesDenoteHost;
        const slashed = !!(out.protocol && SLASHED_PROTOCOLS[out.protocol]);
        const specialAuthority = !!(out.protocol && SPECIAL_AUTHORITY_PROTOCOLS[out.protocol]);
        const opaqueUnescaped = !!(out.protocol && LEGACY_OPAQUE_UNESCAPED_PROTOCOLS[out.protocol]);
        const hasSlashSlash = stringStartsWith(rest, "//");
        const parseAuthority = () => {
            // Node's host scan: characters that can never appear in a host
            // truncate it (the remainder becomes path), `@` resets that
            // truncation point, and `/`/`?`/`#` end the authority.
            let hostEnd = -1;
            let atSign = -1;
            let nonHost = -1;
            for (let i = 0; i < rest.length; i += 1) {
                const code = bootStringCharCodeAt(rest, i);
                if (code === 32 || code === 34 || code === 37 || code === 39 || code === 59
                    || code === 60 || code === 62 || code === 92 || code === 94 || code === 96
                    || code === 123 || code === 124 || code === 125) {
                    if (nonHost === -1) nonHost = i;
                } else if (code === 35 || code === 47 || code === 63) {
                    if (nonHost === -1) nonHost = i;
                    hostEnd = i;
                    break;
                } else if (code === 64) {
                    atSign = i;
                    nonHost = -1;
                }
            }
            void hostEnd;
            let start = 0;
            if (atSign !== -1) {
                out.auth = bootDecodeURIComponent(stringSlice(rest, 0, atSign));
                start = atSign + 1;
            }
            let hostRaw;
            let remainder;
            if (nonHost === -1) {
                hostRaw = stringSlice(rest, start);
                remainder = "";
            } else {
                hostRaw = stringSlice(rest, start, nonHost);
                remainder = stringSlice(rest, nonHost);
            }
            const remainderPrefix = parseHostRaw(out, hostRaw, rawInput);
            rest = remainderPrefix + remainder;
            if (out.host !== null && stringStartsWith(out.host, "[") && rest !== "" && rest[0] !== "/") {
                rest = `/${rest}`;
            }
        };
        const denoteHostPattern = (text) => {
            if (!stringStartsWith(text, "//")) return false;
            let i = 2;
            while (i < text.length && text[i] !== "/" && text[i] !== "@") i += 1;
            if (i >= text.length || text[i] !== "@" || i === 2) return false;
            let j = i + 1;
            while (j < text.length && text[j] !== "/" && text[j] !== "@") j += 1;
            return j > i + 1;
        };
        if (specialAuthority) {
            // Special schemes (http:, https:, ftp:, ws:, wss:) parse an
            // authority only when `//` is present (Node v26 legacy rules):
            // `http:foo/bar` and `http:/foo/bar` have `host: null` with the
            // remainder as pathname, while `http://host/…` has an authority.
            // A single leading slash must NOT be consumed as an authority
            // marker.
            if (hasSlashSlash) {
                out.slashes = true;
                rest = stringSlice(rest, 2);
                parseAuthority();
            }
        } else if (out.protocol === "file:" && hasSlashSlash && looksLikeWindowsDriveAuthority(stringSlice(rest, 2))) {
            // WHATWG treats `file://C:/docs` as an empty authority with the
            // drive letter in an absolute path: host "" / pathname "/C:/docs".
            out.slashes = true;
            out.host = "";
            out.hostname = "";
            let afterSlashes = stringSlice(rest, 2);
            if (afterSlashes.length >= 2 && bootStringCharCodeAt(afterSlashes, 1) === 124) {
                afterSlashes = `${stringSlice(afterSlashes, 0, 1)}:${stringSlice(afterSlashes, 2)}`;
            }
            rest = `/${afterSlashes}`;
        } else if (hasSlashSlash && (slashed || denote)) {
            out.slashes = true;
            rest = stringSlice(rest, 2);
            parseAuthority();
        } else if (out.protocol === "file:") {
            // A `file:` URL without `//` has no authority: WHATWG reports an
            // empty host and an absolute path.
            out.slashes = true;
            out.host = "";
            out.hostname = "";
            if (rest.length > 0 && stringSlice(rest, 0, 1) !== "/") {
                rest = `/${rest}`;
            }
        } else if (!out.protocol && hasSlashSlash && denoteHostPattern(rest)) {
            out.slashes = true;
            rest = stringSlice(rest, 2);
            parseAuthority();
        } else if (out.protocol && !opaqueUnescaped && !slashed) {
            // Non-slashed protocols (foo:, sc:, mailto:, data:, ...) parse
            // an authority with or without a leading `//` (NURL-10).
            if (hasSlashSlash) {
                out.slashes = true;
                rest = stringSlice(rest, 2);
            }
            parseAuthority();
        }

        if (rest && !opaqueUnescaped) {
            rest = autoEscapeLegacyRest(rest);
        }
        if (rest) {
            out.pathname = rest;
        } else if ((out.slashes || out.host) && (slashed || out.protocol === "file:")) {
            out.pathname = "/";
        }

        if (out.host === "") out.host = "";
        out.path = joinPathAndSearch(out.pathname, out.search);
        out.href = formatLegacy(out);
        if (out.protocol === "file:" && out.host === "") {
            out.href = formatLegacy(out);
        }
        return out;
    }

    function normalizeDotSegments(path, forceAbsolute) {
        const absolute = forceAbsolute || stringStartsWith(path, "/");
        const trailing = stringEndsWith(path, "/") || stringEndsWith(path, "/.") || stringEndsWith(path, "/..") || path === "." || path === "..";
        const parts = reflectApplyIntrinsic(bootProtos.stringSplitIntrinsic, undefined, [path, "/"]);
        const out = [];
        for (let i = 0; i < parts.length; i++) {
            const part = parts[i];
            if (part === "" || part === ".") continue;
            if (part === "..") {
                if (out.length > 0) out.length -= 1;
                else if (!absolute) defineDataProp(out, out.length, "..");
                continue;
            }
            defineDataProp(out, out.length, part);
        }
        let result = `${absolute ? "/" : ""}${reflectApplyIntrinsic(bootProtos.arrayJoinIntrinsic, undefined, [out, "/"])}`;
        if (trailing && !stringEndsWith(result, "/")) result += "/";
        if (result === "") return absolute ? "/" : "";
        return result;
    }

    function mergeUrlPaths(basePath, relPath) {
        if (!relPath) return basePath || null;
        if (stringStartsWith(relPath, "/")) return normalizeDotSegments(relPath, true);
        const base = basePath && basePath.length > 0 ? basePath : "/";
        const dir = stringEndsWith(base, "/") ? base : stringSlice(base, 0, stringLastIndexOf(base, "/") + 1);
        return normalizeDotSegments(`${dir}${relPath}`, stringStartsWith(dir, "/"));
    }

    function copyUrlFields(src) {
        const out = new Url();
        return applyParsed(out, src);
    }

    function resolveObject(base, relative) {
        if (relative.href === "" || (relative.pathname === null && relative.search === null && relative.protocol === null && relative.host === null && relative.hash === null && relative.slashes === null)) {
            const same = copyUrlFields(base);
            // Hash is always overridden, even by an empty reference.
            same.hash = relative.hash !== undefined ? relative.hash : null;
            same.href = formatLegacy(same);
            return same;
        }
        if (relative.protocol && relative.protocol !== base.protocol && (relative.slashes || relative.host || !SLASHED_PROTOCOLS[relative.protocol])) {
            const abs = copyUrlFields(relative);
            abs.href = formatLegacy(abs);
            return abs;
        }
        if (relative.slashes && relative.host && !relative.protocol) {
            const merged = copyUrlFields(relative);
            merged.protocol = base.protocol;
            merged.slashes = true;
            merged.href = formatLegacy(merged);
            return merged;
        }
        if (relative.protocol && relative.protocol === base.protocol && relative.host) {
            if (!relative.slashes && SLASHED_PROTOCOLS[relative.protocol]) {
                // Same slashed protocol with no `//` (e.g. `http:g`) is a
                // relative path reference, not a new authority.
                const merged = copyUrlFields(base);
                merged.hash = relative.hash !== undefined ? relative.hash : null;
                merged.search = relative.search;
                merged.query = relative.query;
                const relSeg = relative.host
                    + (relative.pathname && relative.pathname !== "/" ? relative.pathname : "");
                merged.pathname = mergeUrlPaths(base.pathname, relSeg);
                merged.path = joinPathAndSearch(merged.pathname, merged.search);
                merged.href = formatLegacy(merged);
                return merged;
            }
            if (relative.slashes) {
                const abs = copyUrlFields(relative);
                abs.href = formatLegacy(abs);
                return abs;
            }
        }
        if (relative.hash && relative.pathname === null && relative.search === null && relative.host === null && relative.protocol === null) {
            const merged = copyUrlFields(base);
            merged.hash = relative.hash;
            merged.href = formatLegacy(merged);
            return merged;
        }
        const merged = copyUrlFields(base);
        // Hash is always overridden; a reference with a path also drops
        // the base search/query (NURL-09).
        merged.hash = relative.hash !== undefined ? relative.hash : null;
        if (relative.pathname !== null) {
            merged.pathname = mergeUrlPaths(base.pathname, relative.pathname);
            merged.search = relative.search;
            merged.query = relative.query;
        } else if (relative.search !== null) {
            merged.search = relative.search;
            merged.query = relative.query;
        }
        merged.path = joinPathAndSearch(merged.pathname, merged.search);
        merged.href = formatLegacy(merged);
        return merged;
    }

    function resolveUrl(from, to) {
        assertUrlString(from, "from");
        assertUrlString(to, "to");
        const base = parseUrl(from, false, true);
        const rel = parseUrl(to, false, true);
        return resolveObject(base, rel).href;
    }

    Url.prototype.parse = function parse(urlString, parseQueryString, slashesDenoteHost) {
        return applyParsed(this, parseUrl(urlString, parseQueryString, slashesDenoteHost));
    };
    Url.prototype.format = function format() {
        return formatLegacy(this);
    };
    Url.prototype.resolve = function resolve(relative) {
        return resolveUrl(this.href || formatLegacy(this), assertUrlString(relative, "to"));
    };
    Url.prototype.resolveObject = function resolveObjectMethod(relative) {
        const rel = typeof relative === "string" ? parseUrl(relative, false, true) : relative;
        return resolveObject(this, rel);
    };

    function domainToASCII(domain) {
        if (arguments.length === 0) {
            throw makeNodeError(
                makeTypeError,
                "ERR_MISSING_ARGS",
                "The \"domain\" argument must be specified",
            );
        }
        return host.urlDomainToAscii(stringCoerce(domain));
    }

    function domainToUnicode(domain) {
        if (arguments.length === 0) {
            throw makeNodeError(
                makeTypeError,
                "ERR_MISSING_ARGS",
                "The \"domain\" argument must be specified",
            );
        }
        return host.urlDomainToUnicode(stringCoerce(domain));
    }

    function urlToHttpOptions(url) {
        if (url === null || typeof url !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "url" argument must be of type object.${formatArgTypeReceived(url)}`,
            );
        }
        const options = objectCreate(null);
        const keys = reflectOwnKeys(url);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            const desc = getOwnPropertyDescriptor(url, key);
            if (desc !== undefined && desc.enumerable === true) {
                defineDataProp(options, key, url[key]);
            }
        }
        // Each URL field is read exactly once (getters fire once).
        const hostname = url.hostname;
        const pathname = url.pathname;
        const search = url.search;
        const protocol = url.protocol;
        const hash = url.hash;
        const href = url.href;
        const port = url.port;
        const username = url.username;
        const password = url.password;
        defineDataProp(options, "protocol", protocol);
        defineDataProp(
            options,
            "hostname",
            typeof hostname === "string" && stringStartsWith(hostname, "[") && stringEndsWith(hostname, "]")
                ? stringSlice(hostname, 1, -1)
                : hostname,
        );
        defineDataProp(options, "hash", hash);
        defineDataProp(options, "search", search);
        defineDataProp(options, "pathname", pathname);
        defineDataProp(options, "path", `${pathname || ""}${search || ""}`);
        defineDataProp(options, "href", href);
        if (port !== "") {
            defineDataProp(options, "port", numberCoerce(port));
        }
        if (username || password) {
            const user = username ? bootDecodeURIComponent(username) : "";
            const pass = password ? bootDecodeURIComponent(password) : "";
            defineDataProp(options, "auth", `${user}:${pass}`);
        }
        return options;
    }

    function resolveObjectExport(source, relative) {
        if (!source) return relative;
        const base = parseUrl(source, false, true);
        return base.resolveObject(relative);
    }

    urlMod.URLPattern = web !== null && web !== undefined && web.url ? web.url.URLPattern : undefined;
    urlMod.parse = parseUrl;
    urlMod.format = formatUrl;
    urlMod.resolve = resolveUrl;
    urlMod.resolveObject = resolveObjectExport;
    urlMod.Url = Url;
    urlMod.domainToASCII = domainToASCII;
    urlMod.domainToUnicode = domainToUnicode;
    urlMod.urlToHttpOptions = urlToHttpOptions;
    Object.freeze(urlMod);
