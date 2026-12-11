    // -------------------------------------------------------------------------
    // node:url legacy API (url.parse / url.format / url.resolve / Url)
    // -------------------------------------------------------------------------
    // Matches `vaeljs-node-core` `url::MAX_URL_BYTES` (64 KiB). Legacy parse
    // measures UTF-16 code units, which equals bytes for the ASCII inputs the
    // host cap is tested with. Reject before trim/slice.
    const MAX_URL_LENGTH = 64 * 1024;

    const SLASHED_PROTOCOLS = objectCreate(null);
    SLASHED_PROTOCOLS["http:"] = true;
    SLASHED_PROTOCOLS["https:"] = true;
    SLASHED_PROTOCOLS["ftp:"] = true;
    SLASHED_PROTOCOLS["gopher:"] = true;
    SLASHED_PROTOCOLS["file:"] = true;
    SLASHED_PROTOCOLS["ws:"] = true;
    SLASHED_PROTOCOLS["wss:"] = true;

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
        const text = String(value);
        return text.startsWith(prefix) ? text : prefix + text;
    }

    function stringifyQueryObject(query) {
        if (query === null || typeof query !== "object") return "";
        return qsStringify(query);
    }

    function parseHostInto(out, authority) {
        let host = authority;
        let hostname = authority;
        let port = null;
        if (host.startsWith("[")) {
            const end = host.indexOf("]");
            if (end !== -1) {
                hostname = host.slice(1, end);
                const rest = host.slice(end + 1);
                if (rest.startsWith(":")) {
                    port = rest.slice(1);
                    host = `${host.slice(0, end + 1)}:${port}`;
                } else {
                    host = host.slice(0, end + 1);
                }
            }
        } else {
            const colon = host.lastIndexOf(":");
            if (colon !== -1 && host.indexOf(":") === colon) {
                hostname = host.slice(0, colon);
                port = host.slice(colon + 1);
            }
        }
        if (hostname) hostname = hostname.toLowerCase();
        if (host && !host.startsWith("[")) {
            const colon = host.lastIndexOf(":");
            if (colon !== -1 && host.indexOf(":") === colon) {
                host = `${hostname}:${host.slice(colon + 1)}`;
            } else {
                host = hostname;
            }
        }
        out.host = host;
        out.hostname = hostname;
        out.port = port === "" ? null : port;
    }

    function joinPathAndSearch(pathname, search) {
        if (pathname === null && (search === null || search === undefined || search === "")) return null;
        return `${pathname || ""}${search || ""}`;
    }

    function formatLegacy(urlObject) {
        if (urlObject instanceof URL) {
            return urlObject.href;
        }
        const protocolRaw = ownUrlField(urlObject, "protocol");
        let protocol = protocolRaw === undefined || protocolRaw === null ? "" : String(protocolRaw);
        if (protocol && !protocol.endsWith(":")) protocol += ":";
        protocol = protocol.toLowerCase();

        const slashesOwn = ownUrlField(urlObject, "slashes");
        const authRaw = ownUrlField(urlObject, "auth");
        const auth = authRaw ? `${authRaw}@` : "";

        let host = ownUrlField(urlObject, "host");
        if (host === undefined || host === null || host === "") {
            const hostname = ownUrlField(urlObject, "hostname");
            const port = ownUrlField(urlObject, "port");
            if (hostname !== undefined && hostname !== null && hostname !== "") {
                const name = String(hostname);
                const wrapped = name.includes(":") && !name.startsWith("[") ? `[${name}]` : name;
                host = port !== undefined && port !== null && port !== "" ? `${wrapped}:${port}` : wrapped;
            } else if (host === "") {
                host = "";
            } else {
                host = "";
            }
        } else {
            host = String(host);
        }

        const hasHost = host !== undefined && host !== null && (host !== "" || ownUrlField(urlObject, "host") === "");
        const slashedProtocol = Boolean(SLASHED_PROTOCOLS[protocol]);
        const slashes = slashesOwn === true || (slashedProtocol && hasHost && host !== undefined && (host !== "" || protocol === "file:"));

        let pathname = ownUrlField(urlObject, "pathname");
        pathname = pathname === undefined || pathname === null ? "" : String(pathname);
        if (pathname && hasHost && host !== "" && !pathname.startsWith("/") && !pathname.startsWith("\\")) {
            pathname = `/${pathname}`;
        }
        if (!pathname && slashes && slashedProtocol && protocol !== "file:") {
            pathname = "/";
        }
        if (!pathname && protocol === "file:" && slashes) {
            pathname = "/";
        }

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

        let hash = ownUrlField(urlObject, "hash");
        hash = hash === undefined || hash === null || hash === "" ? "" : ensureLeading(hash, "#");

        const slash = slashes ? "//" : "";
        const hostPart = slashes || hasHost ? String(host || "") : "";
        return `${protocol}${slash}${auth}${hostPart}${pathname}${search}${hash}`;
    }

    function formatUrl(urlObject, options) {
        if (typeof urlObject === "string") {
            return formatUrl(parseUrl(urlObject), options);
        }
        if (urlObject instanceof URL) {
            const opts = options && typeof options === "object" ? options : null;
            if (!opts) return urlObject.href;
            const auth = ownUrlField(opts, "auth");
            const fragment = ownUrlField(opts, "fragment");
            const search = ownUrlField(opts, "search");
            if (auth === undefined && fragment === undefined && search === undefined) {
                return urlObject.href;
            }
            const copy = new URL(urlObject.href);
            if (auth === false) {
                copy.username = "";
                copy.password = "";
            }
            if (fragment === false) copy.hash = "";
            if (search === false) copy.search = "";
            return copy.href;
        }
        if (urlObject === null || typeof urlObject !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "urlObject" argument must be of type object.${formatArgTypeReceived(urlObject)}`,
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
        const raw = rawInput.trim();
        const out = new Url();
        let rest = raw;

        const hashAt = rest.indexOf("#");
        if (hashAt !== -1) {
            out.hash = rest.slice(hashAt);
            rest = rest.slice(0, hashAt);
        }

        const searchAt = rest.indexOf("?");
        if (searchAt !== -1) {
            out.search = rest.slice(searchAt);
            const queryText = rest.slice(searchAt + 1);
            out.query = parseQueryString ? qsParse(queryText) : queryText;
            rest = rest.slice(0, searchAt);
        } else if (parseQueryString) {
            out.query = qsParse("");
        }

        const protoMatch = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(rest);
        if (protoMatch) {
            out.protocol = `${protoMatch[1].toLowerCase()}:`;
            rest = rest.slice(protoMatch[0].length);
        }

        const denote = Boolean(slashesDenoteHost);
        const slashed = Boolean(out.protocol && SLASHED_PROTOCOLS[out.protocol]);
        const hasSlashSlash = rest.startsWith("//");
        if (hasSlashSlash && (slashed || denote)) {
            out.slashes = true;
            rest = rest.slice(2);
            const slashAt = rest.indexOf("/");
            const authority = slashAt === -1 ? rest : rest.slice(0, slashAt);
            rest = slashAt === -1 ? "" : rest.slice(slashAt);
            const at = authority.lastIndexOf("@");
            const hostPart = at === -1 ? authority : authority.slice(at + 1);
            if (at !== -1) out.auth = authority.slice(0, at);
            if (hostPart || out.protocol === "file:") {
                parseHostInto(out, hostPart);
            }
        } else if (out.protocol === "mailto:") {
            const at = rest.indexOf("@");
            if (at !== -1) {
                out.auth = rest.slice(0, at) || null;
                const hostPart = rest.slice(at + 1);
                out.host = hostPart || null;
                out.hostname = hostPart ? hostPart.toLowerCase() : null;
                rest = "";
            }
        }

        if (rest) {
            out.pathname = rest;
        } else if (out.slashes && (slashed || out.protocol === "file:")) {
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
        const absolute = forceAbsolute || path.startsWith("/");
        const trailing = path.endsWith("/") || path.endsWith("/.") || path.endsWith("/..") || path === "." || path === "..";
        const parts = path.split("/");
        const out = [];
        for (let i = 0; i < parts.length; i++) {
            const part = parts[i];
            if (part === "" || part === ".") continue;
            if (part === "..") {
                if (out.length > 0) out.pop();
                else if (!absolute) out.push("..");
                continue;
            }
            out.push(part);
        }
        let result = `${absolute ? "/" : ""}${out.join("/")}`;
        if (trailing && !result.endsWith("/")) result += "/";
        if (result === "") return absolute ? "/" : "";
        return result;
    }

    function mergeUrlPaths(basePath, relPath) {
        if (!relPath) return basePath || null;
        if (relPath.startsWith("/")) return normalizeDotSegments(relPath, true);
        const base = basePath && basePath.length > 0 ? basePath : "/";
        const dir = base.endsWith("/") ? base : base.slice(0, base.lastIndexOf("/") + 1);
        return normalizeDotSegments(`${dir}${relPath}`, dir.startsWith("/"));
    }

    function copyUrlFields(src) {
        const out = new Url();
        return applyParsed(out, src);
    }

    function resolveObject(base, relative) {
        if (relative.href === "" || (relative.pathname === null && relative.search === null && relative.protocol === null && relative.host === null && relative.hash === null && relative.slashes === null)) {
            const same = copyUrlFields(base);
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
        if (relative.hash && relative.pathname === null && relative.search === null && relative.host === null && relative.protocol === null) {
            const merged = copyUrlFields(base);
            merged.hash = relative.hash;
            merged.href = formatLegacy(merged);
            return merged;
        }
        const merged = copyUrlFields(base);
        merged.hash = relative.hash !== null ? relative.hash : base.hash;
        if (relative.search !== null) {
            merged.search = relative.search;
            merged.query = relative.query;
        }
        if (relative.pathname !== null) {
            merged.pathname = mergeUrlPaths(base.pathname, relative.pathname);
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
        return host.urlDomainToAscii(String(domain));
    }

    function domainToUnicode(domain) {
        if (arguments.length === 0) {
            throw makeNodeError(
                makeTypeError,
                "ERR_MISSING_ARGS",
                "The \"domain\" argument must be specified",
            );
        }
        return host.urlDomainToUnicode(String(domain));
    }

    function urlToHttpOptions(url) {
        if (url === null || typeof url !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "url" argument must be of type object.${formatArgTypeReceived(url)}`,
            );
        }
        const options = {};
        const keys = reflectOwnKeys(url);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            const desc = getOwnPropertyDescriptor(url, key);
            if (desc !== undefined && desc.enumerable === true) {
                defineDataProp(options, key, url[key]);
            }
        }
        const hostname = url.hostname;
        const pathname = url.pathname;
        const search = url.search;
        defineDataProp(options, "protocol", url.protocol);
        defineDataProp(
            options,
            "hostname",
            typeof hostname === "string" && stringStartsWith(hostname, "[") && stringEndsWith(hostname, "]")
                ? stringSlice(hostname, 1, -1)
                : hostname,
        );
        defineDataProp(options, "hash", url.hash);
        defineDataProp(options, "search", search);
        defineDataProp(options, "pathname", pathname);
        defineDataProp(options, "path", `${pathname || ""}${search || ""}`);
        defineDataProp(options, "href", url.href);
        if (url.port !== "") {
            defineDataProp(options, "port", numberCoerce(url.port));
        }
        if (url.username || url.password) {
            const user = url.username ? bootDecodeURIComponent(url.username) : "";
            const pass = url.password ? bootDecodeURIComponent(url.password) : "";
            defineDataProp(options, "auth", `${user}:${pass}`);
        }
        return options;
    }

    urlMod.parse = parseUrl;
    urlMod.format = formatUrl;
    urlMod.resolve = resolveUrl;
    urlMod.Url = Url;
    urlMod.domainToASCII = domainToASCII;
    urlMod.domainToUnicode = domainToUnicode;
    urlMod.urlToHttpOptions = urlToHttpOptions;
    Object.freeze(urlMod);
