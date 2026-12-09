    // -------------------------------------------------------------------------
    // node:http (V8 only)
    // -------------------------------------------------------------------------
    let httpMod = null;
    let attachHttpConnection = null;

    if (isV8 && netMod !== null) {
        const HTTP_MAX_HEADER_SIZE = 16384;
        const HTTP_MAX_CHUNK_BYTES = 16 * 1024 * 1024;
        const HTTP_HEADER_TOKEN_RE = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
        const HTTP_HEADER_VAL_INVALID_RE = /[\x00-\x08\x0a-\x1f\x7f\u0100-\uffff]/;
        const HTTP_PATH_INVALID_RE = /[^\u0021-\u007e\u0080-\u00ff]/;
        const HTTP_CL_DIGITS_RE = /^\d+$/;

        const HTTP_METHODS = Object.freeze([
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

        const HTTP_STATUS_CODES = Object.freeze({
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
            if (typeof name !== "string" || name.length === 0 || !HTTP_HEADER_TOKEN_RE.test(name)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_HTTP_TOKEN",
                    `${label} must be a valid HTTP token`,
                );
            }
        }

        function validateHeaderValueFn(name, value) {
            if (value === undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_HTTP_INVALID_HEADER_VALUE",
                    `Invalid value "undefined" for header "${name}"`,
                );
            }
            if (arrayIsArray(value)) {
                for (let i = 0; i < value.length; i++) {
                    validateHeaderValueFn(name, value[i]);
                }
                return;
            }
            const str = String(value);
            if (HTTP_HEADER_VAL_INVALID_RE.test(str)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_CHAR",
                    `Invalid character in header content ["${name}"]`,
                );
            }
        }

        function concatBytes(a, b) {
            if (a.length === 0) return b;
            if (b.length === 0) return a;
            const out = new makeUint8Array(a.length + b.length);
            out.set(a, 0);
            out.set(b, a.length);
            return out;
        }

        function findHeaderTerminator(buf) {
            for (let i = 0; i + 3 < buf.length; i++) {
                if (buf[i] === 13 && buf[i + 1] === 10 && buf[i + 2] === 13 && buf[i + 3] === 10) {
                    return { end: i, bodyStart: i + 4 };
                }
            }
            return null;
        }

        function parseRawHeaderLines(headerLines) {
            const headers = objectCreate(null);
            const rawHeaders = [];
            const headersDistinct = objectCreate(null);
            let duplicateContentLength = false;
            for (let i = 0; i < headerLines.length; i++) {
                const line = headerLines[i];
                const colon = line.indexOf(":");
                if (colon <= 0) {
                    throw makeNodeError(makeError, "HPE_INVALID_HEADER_TOKEN", "Malformed HTTP header line");
                }
                const rawName = line.slice(0, colon);
                validateHeaderNameFn(rawName);
                const rawVal = line.slice(colon + 1).replace(/^[ \t]+|[ \t]+$/g, "");
                validateHeaderValueFn(rawName, rawVal);

                rawHeaders.push(rawName, rawVal);
                const lower = rawName.toLowerCase();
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
                const rawTe = String(headers["transfer-encoding"]);
                const parts = rawTe.split(",");
                const tokens = [];
                let chunkedCount = 0;
                for (let i = 0; i < parts.length; i++) {
                    const tok = parts[i].trim().toLowerCase();
                    if (tok.length === 0 || !HTTP_HEADER_TOKEN_RE.test(tok)) {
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
                const clStr = String(headers["content-length"]).trim();
                if (!HTTP_CL_DIGITS_RE.test(clStr)) {
                    throw makeNodeError(makeError, "HPE_INVALID_CONTENT_LENGTH", "Invalid Content-Length");
                }
                const len = Number(clStr);
                if (!Number.isSafeInteger(len) || len < 0) {
                    throw makeNodeError(makeError, "HPE_INVALID_CONTENT_LENGTH", "Invalid Content-Length");
                }
                return { mode: "length", length: len };
            }
            return { mode: "none", length: 0 };
        }

        function createChunkedBodyDecoder(onChunk, onEnd, onError) {
            let mode = "size"; // "size" | "data" | "data-cr" | "data-lf" | "trailer-start" | "trailer-line" | "done"
            let sizeLineBytes = [];
            let remaining = 0;
            let trailerBytes = 0;
            let sawCr = false;

            function fail(code, msg) {
                if (mode === "done") return new makeUint8Array(0);
                mode = "done";
                onError(makeNodeError(makeError, code, msg));
                return new makeUint8Array(0);
            }

            return {
                push(data) {
                    if (mode === "done" || data.length === 0) return new makeUint8Array(0);
                    let pos = 0;
                    while (pos < data.length && mode !== "done") {
                        if (mode === "size") {
                            const b = data[pos++];
                            if (b === 10 && sawCr) {
                                sawCr = false;
                                // Strip trailing CR accumulated into sizeLineBytes.
                                if (sizeLineBytes.length > 0 && sizeLineBytes[sizeLineBytes.length - 1] === 13) {
                                    sizeLineBytes.pop();
                                }
                                let sizeLine = "";
                                for (let i = 0; i < sizeLineBytes.length; i++) {
                                    sizeLine += String.fromCharCode(sizeLineBytes[i]);
                                }
                                sizeLineBytes.length = 0;
                                const semi = sizeLine.indexOf(";");
                                const hexPart = (semi === -1 ? sizeLine : sizeLine.slice(0, semi)).trim();
                                if (hexPart.length === 0 || hexPart.length > 12 || !/^[0-9a-fA-F]+$/.test(hexPart)) {
                                    return fail("HPE_INVALID_CHUNK_SIZE", "Invalid HTTP chunk size");
                                }
                                const chunkSize = parseInt(hexPart, 16);
                                if (!Number.isSafeInteger(chunkSize) || chunkSize < 0 || chunkSize > HTTP_MAX_CHUNK_BYTES) {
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
                            const slice = data.subarray(pos, pos + take);
                            pos += take;
                            remaining -= take;
                            if (take > 0) {
                                onChunk(toBuffer(slice));
                            }
                            if (remaining === 0) {
                                mode = "data-cr";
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
                            trailerBytes += 1;
                            if (trailerBytes > HTTP_MAX_HEADER_SIZE) {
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
                            if (trailerBytes > HTTP_MAX_HEADER_SIZE) {
                                return fail("HPE_HEADER_OVERFLOW", "HTTP chunked trailers exceed maxHeaderSize");
                            }
                            if (b !== 10) {
                                return fail("HPE_INVALID_CHUNK_SIZE", "Invalid HTTP chunked trailer");
                            }
                            const leftover = data.subarray(pos);
                            mode = "done";
                            onEnd(leftover);
                            return leftover;
                        } else if (mode === "trailer-line") {
                            const b = data[pos++];
                            trailerBytes += 1;
                            if (trailerBytes > HTTP_MAX_HEADER_SIZE) {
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
                this.rawTrailers = [];
                this.method = null;
                this.url = "";
                this.statusCode = null;
                this.statusMessage = null;
            }

            _read() {}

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
                this._headers = new Map();
                this._headerNames = new Map();
                this._bodyWritten = false;
            }

            setHeader(name, value) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot set headers after they are sent to the client");
                }
                validateHeaderNameFn(name);
                validateHeaderValueFn(name, value);
                const lower = name.toLowerCase();
                this._headers.set(lower, arrayIsArray(value) ? value.map(String) : String(value));
                this._headerNames.set(lower, name);
                return this;
            }

            appendHeader(name, value) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot append headers after they are sent to the client");
                }
                validateHeaderNameFn(name);
                validateHeaderValueFn(name, value);
                const lower = name.toLowerCase();
                const existing = this._headers.get(lower);
                const incoming = arrayIsArray(value) ? value.map(String) : [String(value)];
                if (existing === undefined) {
                    this._headers.set(lower, incoming.length === 1 ? incoming[0] : incoming);
                    this._headerNames.set(lower, name);
                } else {
                    const arr = arrayIsArray(existing) ? existing.slice() : [existing];
                    arr.push(...incoming);
                    this._headers.set(lower, arr);
                }
                return this;
            }

            getHeader(name) {
                return this._headers.get(String(name).toLowerCase());
            }

            getHeaders() {
                const out = objectCreate(null);
                for (const [k, v] of this._headers) {
                    out[k] = arrayIsArray(v) ? v.slice() : v;
                }
                return out;
            }

            getHeaderNames() {
                return Array.from(this._headers.keys());
            }

            hasHeader(name) {
                return this._headers.has(String(name).toLowerCase());
            }

            removeHeader(name) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot remove headers after they are sent");
                }
                const lower = String(name).toLowerCase();
                this._headers.delete(lower);
                this._headerNames.delete(lower);
            }

            _formatHeadersLines() {
                const lines = [];
                for (const [lower, val] of this._headers) {
                    const name = this._headerNames.get(lower) || lower;
                    if (arrayIsArray(val)) {
                        for (let i = 0; i < val.length; i++) {
                            lines.push(`${name}: ${val[i]}`);
                        }
                    } else {
                        lines.push(`${name}: ${val}`);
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
                this.useChunkedEncodingByDefault = true;
                this._hasBody = req.method !== "HEAD";
                const reqConn = String(req.headers.connection || "").toLowerCase();
                if (req.httpVersionMinor === 0) {
                    this.shouldKeepAlive = reqConn === "keep-alive";
                } else {
                    this.shouldKeepAlive = reqConn !== "close";
                }
            }

            writeHead(statusCode, statusMessageOrHeaders, maybeHeaders) {
                if (this.headersSent) {
                    throw makeNodeError(makeError, "ERR_HTTP_HEADERS_SENT", "Cannot write headers after they are sent to the client");
                }
                const code = Number(statusCode);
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
                            this.setHeader(String(headers[i]), headers[i + 1]);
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

            writeContinue() {
                if (!this.headersSent && this.socket && !this.socket.destroyed) {
                    this.socket.write("HTTP/1.1 100 Continue\r\n\r\n");
                }
            }

            writeEarlyHints(hints) {
                if (!this.headersSent && this.socket && !this.socket.destroyed && hints && typeof hints === "object") {
                    let msg = "HTTP/1.1 103 Early Hints\r\n";
                    const keys = objectKeys(hints);
                    for (let i = 0; i < keys.length; i++) {
                        validateHeaderNameFn(keys[i]);
                        validateHeaderValueFn(keys[i], hints[keys[i]]);
                        msg += `${keys[i]}: ${hints[keys[i]]}\r\n`;
                    }
                    msg += "\r\n";
                    this.socket.write(msg);
                }
            }

            setTimeout(msecs, cb) {
                if (this.socket && typeof this.socket.setTimeout === "function") {
                    this.socket.setTimeout(msecs, cb);
                }
                return this;
            }

            _sendHead(bodyLenHint) {
                if (this.headersSent) return;
                this.headersSent = true;
                if (this.statusCode === 204 || this.statusCode === 304 || (this.statusCode >= 100 && this.statusCode < 200)) {
                    this._hasBody = false;
                }
                if (this.sendDate && !this.hasHeader("date")) {
                    this._headers.set("date", new Date().toUTCString());
                    this._headerNames.set("date", "Date");
                }
                if (!this.hasHeader("connection")) {
                    this._headers.set("connection", this.shouldKeepAlive ? "keep-alive" : "close");
                    this._headerNames.set("connection", "Connection");
                } else if (String(this.getHeader("connection")).toLowerCase() === "close") {
                    this.shouldKeepAlive = false;
                }
                if (this._hasBody && !this.hasHeader("content-length") && !this.hasHeader("transfer-encoding")) {
                    if (bodyLenHint !== undefined) {
                        this._headers.set("content-length", String(bodyLenHint));
                        this._headerNames.set("content-length", "Content-Length");
                        this.chunkedEncoding = false;
                    } else if (this.useChunkedEncodingByDefault) {
                        this._headers.set("transfer-encoding", "chunked");
                        this._headerNames.set("transfer-encoding", "Transfer-Encoding");
                        this.chunkedEncoding = true;
                    }
                } else if (String(this.getHeader("transfer-encoding") || "").toLowerCase().includes("chunked")) {
                    this.chunkedEncoding = true;
                }
                const statusNum = Number(this.statusCode);
                if (!numberIsInteger(statusNum) || statusNum < 100 || statusNum > 999) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_HTTP_INVALID_STATUS_CODE",
                        `Invalid status code: ${this.statusCode}`,
                    );
                }
                const reason = String(this.statusMessage ?? HTTP_STATUS_CODES[statusNum] ?? "OK");
                validateHeaderValueFn("statusMessage", reason);
                const head = `HTTP/1.1 ${statusNum} ${reason}\r\n${this._formatHeadersLines().join("\r\n")}\r\n\r\n`;
                if (this.socket && !this.socket.destroyed) {
                    this.socket.write(head);
                }
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                if (!this.headersSent) {
                    this._sendHead();
                }
                if (!this._hasBody || bytes.length === 0) {
                    callback();
                    return;
                }
                if (!this.socket || this.socket.destroyed) {
                    callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket is destroyed"));
                    return;
                }
                if (this.chunkedEncoding) {
                    const prefix = `${bytes.length.toString(16)}\r\n`;
                    this.socket.write(prefix);
                    this.socket.write(bytes);
                    this.socket.write("\r\n", callback);
                } else {
                    this.socket.write(bytes, callback);
                }
            }

            _final(callback) {
                if (!this.headersSent) {
                    this._sendHead(0);
                }
                if (this._hasBody && this.chunkedEncoding && this.socket && !this.socket.destroyed) {
                    this.socket.write("0\r\n\r\n", () => {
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
                this.keepAliveMsecs = Number(ownOpt(opts, "keepAliveMsecs") ?? 1000);
                this.maxSockets = ownOpt(opts, "maxSockets") ?? Infinity;
                this.maxTotalSockets = ownOpt(opts, "maxTotalSockets") ?? Infinity;
                this.maxFreeSockets = ownOpt(opts, "maxFreeSockets") ?? 256;
                this.timeout = ownOpt(opts, "timeout");
                this.defaultPort = 80;
                this.protocol = "http:";
                this.freeSockets = {};
                this.sockets = {};
                this.requests = {};
                this._idleCleanups = new WeakMap();
            }

            getName(options = {}) {
                const hostName = options.host || options.hostname || "localhost";
                const port = options.port || this.defaultPort;
                const localAddress = options.localAddress || "";
                const family = options.family || "";
                return `${hostName}:${port}:${localAddress}:${family}`;
            }

            createConnection(options, cb) {
                const connectOpts = options && typeof options === "object"
                    ? { ...options, path: options.socketPath }
                    : options;
                return netMod.connect(connectOpts, cb);
            }

            _detachIdleListeners(socket) {
                const cleanup = this._idleCleanups.get(socket);
                if (cleanup) {
                    this._idleCleanups.delete(socket);
                    cleanup();
                }
            }

            _acquireSocket(options) {
                const name = this.getName(options);
                const freeList = this.freeSockets[name];
                if (this.keepAlive && arrayIsArray(freeList)) {
                    while (freeList.length > 0) {
                        const sock = freeList.pop();
                        if (sock) {
                            this._detachIdleListeners(sock);
                            if (!sock.destroyed && sock.readable && sock.writable) {
                                return { socket: sock, reused: true, name };
                            }
                            if (!sock.destroyed) sock.destroy();
                        }
                    }
                }
                const sock = this.createConnection(options);
                if (this.keepAlive && typeof sock.setKeepAlive === "function") {
                    sock.setKeepAlive(true, this.keepAliveMsecs);
                }
                if (this.timeout !== undefined && typeof sock.setTimeout === "function") {
                    sock.setTimeout(this.timeout);
                }
                return { socket: sock, reused: false, name };
            }

            _releaseSocket(name, socket) {
                if (typeof socket?.setTimeout === "function") {
                    socket.setTimeout(0);
                }
                if (this.keepAlive && socket && !socket.destroyed && socket.readable && socket.writable) {
                    if (!this.freeSockets[name]) this.freeSockets[name] = [];
                    if (this.freeSockets[name].length < this.maxFreeSockets) {
                        const list = this.freeSockets[name];
                        const evict = () => {
                            this._detachIdleListeners(socket);
                            const idx = list.indexOf(socket);
                            if (idx !== -1) list.splice(idx, 1);
                            if (!socket.destroyed) socket.destroy();
                        };
                        socket.on("data", evict);
                        socket.on("end", evict);
                        socket.on("error", evict);
                        socket.on("close", evict);
                        this._idleCleanups.set(socket, () => {
                            socket.removeListener("data", evict);
                            socket.removeListener("end", evict);
                            socket.removeListener("error", evict);
                            socket.removeListener("close", evict);
                        });
                        list.push(socket);
                        return true;
                    }
                }
                if (socket && !socket.destroyed) {
                    socket.end();
                }
                return false;
            }

            destroy() {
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

        const globalHttpAgent = new Agent();

        function parseHttpRequestArgs(urlOrOpts, optsOrCb, maybeCb, defaultProtocol, defaultPort, defaultAgent) {
            let options = {};
            let cb = null;
            if (typeof urlOrOpts === "string" || urlOrOpts instanceof URL) {
                const u = urlOrOpts instanceof URL ? urlOrOpts : new URL(urlOrOpts);
                options.protocol = u.protocol;
                options.hostname = u.hostname;
                options.port = u.port ? Number(u.port) : undefined;
                options.path = u.pathname + u.search;
                if (u.username || u.password) {
                    options.auth = `${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}`;
                }
                if (optsOrCb && typeof optsOrCb === "object") {
                    options = { ...options, ...optsOrCb };
                    if (typeof maybeCb === "function") cb = maybeCb;
                } else if (typeof optsOrCb === "function") {
                    cb = optsOrCb;
                }
            } else if (urlOrOpts && typeof urlOrOpts === "object") {
                options = { ...urlOrOpts };
                if (typeof optsOrCb === "function") cb = optsOrCb;
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "url or options must be provided");
            }

            options.protocol = options.protocol || defaultProtocol;
            options.port = Number(options.port || (options.protocol === "https:" ? 443 : defaultPort));
            options.host = options.hostname || options.host || "localhost";
            options.hostname = options.host;
            options.method = String(options.method || "GET").toUpperCase();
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
                if (HTTP_PATH_INVALID_RE.test(options.path)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_CHAR", "Invalid character in request path");
                }

                this.method = options.method;
                this.path = options.path;
                this.host = options.host;
                this.port = options.port;
                this.protocol = options.protocol;
                this.aborted = false;
                this.reusedSocket = false;
                this._options = options;
                this._responseEmitted = false;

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
                if (!this.hasHeader("host")) {
                    const isDefaultPort = (this.protocol === "http:" && this.port === 80)
                        || (this.protocol === "https:" && this.port === 443);
                    this.setHeader("Host", isDefaultPort ? this.host : `${this.host}:${this.port}`);
                }
                if (cb) {
                    this.once("response", bindAsyncContinuation(cb));
                }

                const AgentCtor = cfg.agentCtor || Agent;
                const agent = options.agent === false ? new AgentCtor({ keepAlive: false }) : (options.agent || cfg.agent);
                this._agent = agent;
                const acquired = agent._acquireSocket(options);
                this.socket = acquired.socket;
                this.reusedSocket = acquired.reused;
                this._agentKey = acquired.name;

                if (options.timeout !== undefined) {
                    this.setTimeout(options.timeout);
                }

                this._attachSocket(this.socket);
                this.emit("socket", this.socket);
            }

            _attachSocket(socket) {
                let headerBuf = new makeUint8Array(0);
                let headersParsed = false;
                let incoming = null;
                let mode = "eof";
                let remaining = 0;
                let chunkDecoder = null;
                let finished = false;

                const clearReqTimeout = () => {
                    if (this._socketTimeoutHandler && typeof socket.removeListener === "function") {
                        socket.removeListener("timeout", this._socketTimeoutHandler);
                        this._socketTimeoutHandler = null;
                    }
                    if (typeof socket.setTimeout === "function") {
                        socket.setTimeout(0);
                    }
                };

                const finishResponse = (hasTrailing = false) => {
                    if (finished) return;
                    finished = true;
                    socket.removeListener("data", onData);
                    socket.removeListener("end", onEnd);
                    socket.removeListener("error", onError);
                    clearReqTimeout();
                    if (incoming) {
                        incoming.complete = true;
                        incoming.push(null);
                    }
                    const connHeader = String((incoming && incoming.headers.connection) || "").toLowerCase();
                    if (!hasTrailing && this._agent && this._agent.keepAlive && connHeader !== "close") {
                        this._agent._releaseSocket(this._agentKey, socket);
                    } else if (!socket.destroyed) {
                        if (hasTrailing) socket.destroy();
                        else socket.end();
                    }
                };

                const onError = (err) => {
                    socket.removeListener("data", onData);
                    socket.removeListener("end", onEnd);
                    clearReqTimeout();
                    if (!this.destroyed) {
                        this.destroy(err);
                    }
                };

                const onEnd = () => {
                    if (!headersParsed) {
                        onError(makeNodeError(makeError, "ECONNRESET", "socket hang up"));
                        return;
                    }
                    finishResponse();
                };

                const onData = (chunk) => {
                    const bytes = chunk instanceof makeUint8Array ? chunk : toBytes(chunk, "utf8");
                    if (!headersParsed) {
                        headerBuf = concatBytes(headerBuf, bytes);
                        if (headerBuf.length > HTTP_MAX_HEADER_SIZE) {
                            onError(makeNodeError(makeError, "HPE_HEADER_OVERFLOW", "HTTP response headers exceed maxHeaderSize"));
                            socket.destroy();
                            return;
                        }
                        const term = findHeaderTerminator(headerBuf);
                        if (!term) return;
                        headersParsed = true;
                        const headText = host.bufferEncode(headerBuf.subarray(0, term.end), "latin1");
                        const lines = headText.split("\r\n");
                        const statusLine = lines.shift() || "";
                        const match = /^HTTP\/(\d+)\.(\d+) (\d{3})(?: ([^\r\n\x00]*))?$/.exec(statusLine);
                        if (!match) {
                            onError(makeNodeError(makeError, "HPE_INVALID_STATUS", "Invalid HTTP response status line"));
                            socket.destroy();
                            return;
                        }
                        let parsedHeaders;
                        let framing;
                        try {
                            parsedHeaders = parseRawHeaderLines(lines);
                            framing = resolveFramingMode(parsedHeaders);
                        } catch (e) {
                            onError(e);
                            socket.destroy();
                            return;
                        }

                        incoming = new IncomingMessage(socket);
                        incoming.httpVersion = `${match[1]}.${match[2]}`;
                        incoming.httpVersionMajor = Number(match[1]);
                        incoming.httpVersionMinor = Number(match[2]);
                        incoming.statusCode = Number(match[3]);
                        incoming.statusMessage = match[4] || "";
                        incoming.headers = parsedHeaders.headers;
                        incoming.rawHeaders = parsedHeaders.rawHeaders;
                        incoming.headersDistinct = parsedHeaders.headersDistinct;

                        this._responseEmitted = true;
                        this.emit("response", incoming);

                        const bodyFirst = headerBuf.subarray(term.bodyStart);
                        headerBuf = new makeUint8Array(0);

                        if (this.method === "HEAD" || incoming.statusCode === 204 || incoming.statusCode === 304) {
                            finishResponse(bodyFirst.length > 0);
                            return;
                        }
                        if (framing.mode === "chunked") {
                            mode = "chunked";
                            chunkDecoder = createChunkedBodyDecoder(
                                (c) => incoming.push(c),
                                (leftover) => finishResponse(Boolean(leftover && leftover.length > 0)),
                                (err) => onError(err),
                            );
                            if (bodyFirst.length > 0) chunkDecoder.push(bodyFirst);
                        } else if (framing.mode === "length") {
                            mode = "length";
                            remaining = framing.length;
                            if (remaining === 0) {
                                finishResponse(bodyFirst.length > 0);
                            } else if (bodyFirst.length > 0) {
                                const take = bodyFirst.subarray(0, Math.min(remaining, bodyFirst.length));
                                remaining -= take.length;
                                incoming.push(toBuffer(take));
                                if (remaining === 0) finishResponse(bodyFirst.length > take.length);
                            }
                        } else {
                            mode = "eof";
                            if (bodyFirst.length > 0) {
                                incoming.push(toBuffer(bodyFirst));
                            }
                        }
                        return;
                    }

                    if (mode === "chunked") {
                        chunkDecoder.push(bytes);
                    } else if (mode === "length") {
                        const take = bytes.subarray(0, Math.min(remaining, bytes.length));
                        remaining -= take.length;
                        if (take.length > 0) incoming.push(toBuffer(take));
                        if (remaining === 0) finishResponse(bytes.length > take.length);
                    } else {
                        if (bytes.length > 0) incoming.push(toBuffer(bytes));
                    }
                };

                socket.on("data", onData);
                socket.on("end", onEnd);
                socket.on("error", onError);
            }

            _sendHead(bodyLenHint) {
                if (this.headersSent) return;
                this.headersSent = true;
                if (!this.hasHeader("connection")) {
                    const keep = this._agent && this._agent.keepAlive;
                    this._headers.set("connection", keep ? "keep-alive" : "close");
                    this._headerNames.set("connection", "Connection");
                }
                if (this.method !== "GET" && this.method !== "HEAD"
                    && !this.hasHeader("content-length") && !this.hasHeader("transfer-encoding")) {
                    if (bodyLenHint !== undefined) {
                        if (bodyLenHint > 0 || this.method === "POST" || this.method === "PUT" || this.method === "PATCH") {
                            this._headers.set("content-length", String(bodyLenHint));
                            this._headerNames.set("content-length", "Content-Length");
                        }
                    } else {
                        this._headers.set("transfer-encoding", "chunked");
                        this._headerNames.set("transfer-encoding", "Transfer-Encoding");
                        this.chunkedEncoding = true;
                    }
                } else if (String(this.getHeader("transfer-encoding") || "").toLowerCase().includes("chunked")) {
                    this.chunkedEncoding = true;
                }
                const head = `${this.method} ${this.path} HTTP/1.1\r\n${this._formatHeadersLines().join("\r\n")}\r\n\r\n`;
                if (this.socket && !this.socket.destroyed) {
                    this.socket.write(head);
                }
            }

            _write(chunk, encoding, callback) {
                const bytes = toBytes(chunk, encoding || "utf8");
                if (!this.headersSent) this._sendHead();
                if (!this.socket || this.socket.destroyed) {
                    callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Socket destroyed"));
                    return;
                }
                if (bytes.length === 0) {
                    callback();
                    return;
                }
                if (this.chunkedEncoding) {
                    this.socket.write(`${bytes.length.toString(16)}\r\n`);
                    this.socket.write(bytes);
                    this.socket.write("\r\n", callback);
                } else {
                    this.socket.write(bytes, callback);
                }
            }

            _final(callback) {
                if (!this.headersSent) this._sendHead(0);
                if (this.chunkedEncoding && this.socket && !this.socket.destroyed) {
                    this.socket.write("0\r\n\r\n", callback);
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
                if (this.socket && !this.socket.destroyed) {
                    this.socket.destroy(err);
                }
                callback(err);
            }

            setTimeout(timeout, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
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
            let buffer = new makeUint8Array(0);
            let activeReq = null;
            let activeRes = null;
            let bodyMode = null;
            let bodyRemaining = 0;
            let chunkDecoder = null;
            let waitingForResFinish = false;
            let failed = false;

            function sendBadRequest(status, msg) {
                if (failed) return;
                failed = true;
                buffer = new makeUint8Array(0);
                activeReq = null;
                activeRes = null;
                bodyMode = null;
                chunkDecoder = null;
                if (!socket.destroyed) {
                    socket.end(`HTTP/1.1 ${status} ${msg}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`, () => {
                        if (!socket.destroyed) socket.destroy();
                    });
                }
            }

            function finishRequestBody(leftover) {
                if (activeReq) {
                    activeReq.complete = true;
                    activeReq.push(null);
                }
                activeReq = null;
                bodyMode = null;
                chunkDecoder = null;
                buffer = leftover || new makeUint8Array(0);
                if (buffer.length > HTTP_MAX_HEADER_SIZE) {
                    sendBadRequest(431, "Request Header Fields Too Large");
                    return;
                }
                if (activeRes && activeRes.writableFinished) {
                    const keep = activeRes.shouldKeepAlive;
                    activeRes = null;
                    if (!keep) {
                        failed = true;
                        buffer = new makeUint8Array(0);
                    } else if (buffer.length > 0) {
                        processBuffer();
                    }
                } else {
                    waitingForResFinish = true;
                }
            }

            function processBuffer() {
                while (!failed && !socket.destroyed && activeReq === null && activeRes === null) {
                    const term = findHeaderTerminator(buffer);
                    if (!term) {
                        if (buffer.length > HTTP_MAX_HEADER_SIZE) {
                            sendBadRequest(431, "Request Header Fields Too Large");
                        }
                        return;
                    }
                    if (term.end > HTTP_MAX_HEADER_SIZE) {
                        sendBadRequest(431, "Request Header Fields Too Large");
                        return;
                    }
                    const headText = host.bufferEncode(buffer.subarray(0, term.end), "latin1");
                    const lines = headText.split("\r\n");
                    const reqLine = lines.shift() || "";
                    const m = /^([!#$%&'*+\-.^_`|~0-9A-Za-z]+) ([\x21-\x7e]+) HTTP\/(\d+)\.(\d+)$/.exec(reqLine);
                    if (!m) {
                        sendBadRequest(400, "Bad Request");
                        return;
                    }
                    let parsed;
                    let framing;
                    try {
                        parsed = parseRawHeaderLines(lines);
                        framing = resolveFramingMode(parsed);
                    } catch {
                        sendBadRequest(400, "Bad Request");
                        return;
                    }

                    const req = new IncomingMessage(socket);
                    req.method = m[1];
                    req.url = m[2];
                    req.httpVersion = `${m[3]}.${m[4]}`;
                    req.httpVersionMajor = Number(m[3]);
                    req.httpVersionMinor = Number(m[4]);
                    req.headers = parsed.headers;
                    req.rawHeaders = parsed.rawHeaders;
                    req.headersDistinct = parsed.headersDistinct;

                    const res = new ServerResponse(req);
                    activeReq = req;
                    activeRes = res;
                    waitingForResFinish = false;

                    res.once("finish", () => {
                        if (waitingForResFinish && activeRes === res) {
                            const keep = res.shouldKeepAlive;
                            activeRes = null;
                            waitingForResFinish = false;
                            if (!keep) {
                                failed = true;
                                buffer = new makeUint8Array(0);
                            } else if (buffer.length > 0) {
                                processBuffer();
                            }
                        }
                    });

                    const bodyStart = buffer.subarray(term.bodyStart);
                    buffer = new makeUint8Array(0);
                    server.emit("request", req, res);

                    if (framing.mode === "chunked") {
                        bodyMode = "chunked";
                        chunkDecoder = createChunkedBodyDecoder(
                            (c) => req.push(c),
                            (leftover) => finishRequestBody(leftover),
                            () => sendBadRequest(400, "Bad Request"),
                        );
                        if (bodyStart.length > 0) chunkDecoder.push(bodyStart);
                        if (activeReq !== null) return;
                    } else if (framing.mode === "length") {
                        bodyMode = "length";
                        bodyRemaining = framing.length;
                        if (bodyRemaining === 0) {
                            finishRequestBody(bodyStart);
                        } else if (bodyStart.length > 0) {
                            const takeLen = Math.min(bodyRemaining, bodyStart.length);
                            bodyRemaining -= takeLen;
                            req.push(toBuffer(bodyStart.subarray(0, takeLen)));
                            const leftover = bodyStart.subarray(takeLen);
                            if (bodyRemaining === 0) {
                                finishRequestBody(leftover);
                            } else {
                                return;
                            }
                        } else {
                            return;
                        }
                    } else {
                        finishRequestBody(bodyStart);
                    }
                }
            }

            socket.on("data", (chunk) => {
                if (failed) return;
                const bytes = chunk instanceof makeUint8Array ? chunk : toBytes(chunk, "utf8");
                if (activeReq === null) {
                    if (buffer.length + bytes.length > HTTP_MAX_HEADER_SIZE) {
                        sendBadRequest(431, "Request Header Fields Too Large");
                        return;
                    }
                    buffer = concatBytes(buffer, bytes);
                    if (activeRes === null) {
                        processBuffer();
                    }
                } else if (bodyMode === "chunked") {
                    chunkDecoder.push(bytes);
                } else if (bodyMode === "length") {
                    const takeLen = Math.min(bodyRemaining, bytes.length);
                    bodyRemaining -= takeLen;
                    if (takeLen > 0) activeReq.push(toBuffer(bytes.subarray(0, takeLen)));
                    const leftover = bytes.subarray(takeLen);
                    if (bodyRemaining === 0) {
                        finishRequestBody(leftover);
                    }
                }
            });

            socket.on("end", () => {
                if (activeReq && !activeReq.complete) {
                    activeReq.complete = true;
                    activeReq.push(null);
                } else if (activeReq === null && activeRes === null && !socket.destroyed) {
                    if (buffer.length > 0) socket.destroy();
                    else socket.end();
                }
            });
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
                this.timeout = 0;
                this.keepAliveTimeout = 5000;
                this.headersTimeout = 60000;
                this.requestTimeout = 300000;
                this.maxHeadersCount = null;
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
                return this;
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

        httpMod = Object.freeze({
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
