function createVaelS3(host) {
    "use strict";

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeString = String;
    const makeNumber = Number;
    const makeBool = Boolean;
    const makePromise = Promise;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const getOpts = Object.getOwnPropertyDescriptor;
    const getProtoOf = Object.getPrototypeOf;
    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const hasOwn = Object.hasOwn;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const arrayIsArray = Array.isArray;
    const callBind = Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = (fn) => callBind(Function.prototype.call, fn);
    const weakMapGet = fnCallBind(WeakMap.prototype.get);
    const weakMapSet = fnCallBind(WeakMap.prototype.set);
    const weakMapHas = fnCallBind(WeakMap.prototype.has);
    const symbolToStringTag = Symbol.toStringTag;
    const symbolAsyncDispose = Symbol.asyncDispose;
    const symbolDispose = Symbol.dispose;
    const mapGet = fnCallBind(Map.prototype.get);
    const mapSet = fnCallBind(Map.prototype.set);
    const mapDelete = fnCallBind(Map.prototype.delete);
    const mapHas = fnCallBind(Map.prototype.has);
    void mapGet; void mapSet; void mapDelete; void mapHas;
    const numberIsSafeInteger = Number.isSafeInteger;
    const mathFloor = Math.floor;
    const mathMax = Math.max;
    const mathMin = Math.min;
    const dateNow = Date.now;
    const uint8 = Uint8Array;
    const arrayBufferCtor = ArrayBuffer;
    const textEncoderCtor = TextEncoder;
    const textDecoderCtor = TextDecoder;
    const readableStreamCtor = typeof ReadableStream === "function" ? ReadableStream : null;

    const hostCallSync = host.callSync;
    const hostCallAsync = host.callAsync;
    const hostEnvGet = host.envGet;
    const hostIsProxy = host.isProxy;
    const hostCancelOp = host.cancelOp;
    const hostStreamOpen = host.streamOpen;
    const hostStreamRead = host.streamRead;
    const hostStreamClose = host.streamClose;

    const DEFAULT_PART_SIZE = 8388608;
    const DEFAULT_THRESHOLD = 8388608;
    const DEFAULT_MAX_READ = 67108864;

    class S3Error extends makeError {
        constructor(code, message, extras) {
            super(message === undefined ? "" : makeString(message));
            defineOwn(this, "name", "S3Error", false, true);
            defineOwn(this, "code", code === undefined ? "VAEL_S3_INVALID_OPTION" : makeString(code), true, false);
            if (extras) {
                if (extras.status !== undefined) defineOwn(this, "status", extras.status, true, false);
                if (extras.s3Code !== undefined) defineOwn(this, "s3Code", extras.s3Code, true, false);
                if (extras.requestId !== undefined) defineOwn(this, "requestId", extras.requestId, true, false);
                if (extras.hostId !== undefined) defineOwn(this, "hostId", extras.hostId, true, false);
                if (extras.bucket !== undefined) defineOwn(this, "bucket", extras.bucket, true, false);
                if (extras.key !== undefined) defineOwn(this, "key", extras.key, true, false);
                defineOwn(this, "retryable", extras.retryable === true, true, false);
                if (extras.retryAfterMs !== undefined) defineOwn(this, "retryAfterMs", extras.retryAfterMs, true, false);
            } else {
                defineOwn(this, "retryable", false, true, false);
            }
        }
    }
    freeze(S3Error.prototype);
    freeze(S3Error);

    function defineOwn(target, key, value, enumerable = true, writable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = true;
        defineProperty(target, key, desc);
    }

    function isPlainObject(value) {
        if (value === null || typeof value !== "object" || arrayIsArray(value)) return false;
        if (hostIsProxy && hostIsProxy(value)) return false;
        const proto = getProtoOf(value);
        return proto === null || proto === Object.prototype;
    }

    function readOptions(value, label) {
        if (value === undefined) return objectCreate(null);
        if (!isPlainObject(value)) throw new makeTypeError(label + " must be a plain object");
        // Snapshot own enumerable string keys without invoking getters twice:
        // read descriptors so accessors are rejected outright.
        const out = objectCreate(null);
        const keys = objectKeys(value);
        for (let i = 0; i < keys.length; i++) {
            const k = keys[i];
            if (k === "__proto__" || k === "prototype" || k === "constructor") {
                throw new makeTypeError(label + " contains forbidden key " + k);
            }
            const desc = getOpts(value, k);
            if (!desc || !("value" in desc)) {
                throw new makeTypeError(label + "." + k + " must be a data property, not an accessor");
            }
            out[k] = desc.value;
        }
        return out;
    }

    // Reads an OWN data property only (never inherited, never via an
    // accessor). Returns undefined when the key is not an own property.
    function ownValue(obj, key, label) {
        if (!hasOwn(obj, key)) return undefined;
        const desc = getOpts(obj, key);
        if (!desc || !("value" in desc)) {
            throw new makeTypeError(label + "." + key + " must be a data property, not an accessor");
        }
        return desc.value;
    }

    function checkKeys(opts, allowed, label) {
        const keys = objectKeys(opts);
        for (let i = 0; i < keys.length; i++) {
            let found = false;
            for (let j = 0; j < allowed.length; j++) if (allowed[j] === keys[i]) { found = true; break; }
            if (!found) throw new makeTypeError(label + " has unknown option key: " + keys[i]);
        }
    }

    function optString(opts, key, label) {
        const v = opts[key];
        if (v === undefined) return undefined;
        if (typeof v !== "string") throw new makeTypeError(label + "." + key + " must be a string");
        return v;
    }

    function optBool(opts, key, label) {
        const v = opts[key];
        if (v === undefined) return undefined;
        if (typeof v !== "boolean") throw new makeTypeError(label + "." + key + " must be a boolean");
        return v;
    }

    function optInt(opts, key, label, min, max) {
        const v = opts[key];
        if (v === undefined) return undefined;
        if (typeof v !== "number" || !numberIsSafeInteger(v)) throw new makeRangeError(label + "." + key + " must be a safe integer");
        if (v < min || v > max) throw new makeRangeError(label + "." + key + " is out of range");
        return v;
    }

    function checkSignal(opts, label) {
        const signal = opts.signal;
        if (signal === undefined) return;
        if (signal === null || typeof signal !== "object") throw new makeTypeError(label + ".signal must be an AbortSignal");
        if (signal.aborted === true) {
            throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
        }
    }

    // Attaches the caller's AbortSignal non-enumerably so JSON args stay
    // clean; callAsync/callSync read it to wire a real native cancel token.
    function attachSignal(args, opts) {
        if (opts && opts.signal !== undefined) {
            defineOwn(args, "__signal", opts.signal, false, true);
        }
        return args;
    }

    function checkNoControl(value, label) {
        if (value === undefined) return undefined;
        for (let i = 0; i < value.length; i++) {
            const c = value.charCodeAt(i);
            if (c < 0x20 || c === 0x7f) {
                throw new S3Error("VAEL_S3_INVALID_OPTION", label + " must not contain control characters (CR/LF/NUL)");
            }
        }
        return value;
    }

    function checkVersionId(value, label) {
        if (value === undefined) return undefined;
        if (value.length === 0) throw new S3Error("VAEL_S3_INVALID_OPTION", label + " must not be empty");
        return checkNoControl(value, label);
    }

    function checkBucketName(value) {
        if (typeof value !== "string" || value.length === 0 || value.length > 63) {
            throw new S3Error("VAEL_S3_INVALID_OPTION", "bucket must be between 1 and 63 characters");
        }
        if (value.includes("..") || /[/\\@?#:\s\u0000-\u001f\u007f_]/.test(value)) {
            throw new S3Error("VAEL_S3_INVALID_OPTION", "bucket name is invalid");
        }
        return value;
    }

    const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    function bytesToBase64(bytes) {
        let out = "";
        for (let i = 0; i < bytes.length; i += 3) {
            const a = bytes[i];
            const hasB = i + 1 < bytes.length;
            const hasC = i + 2 < bytes.length;
            const b = hasB ? bytes[i + 1] : 0;
            const c = hasC ? bytes[i + 2] : 0;
            out += B64[a >> 2];
            out += B64[((a & 3) << 4) | (b >> 4)];
            out += hasB ? B64[((b & 15) << 2) | (c >> 6)] : "=";
            out += hasC ? B64[c & 63] : "=";
        }
        return out;
    }
    function base64ToBytes(text) {
        let clean = "";
        for (let i = 0; i < text.length; i++) {
            const ch = text[i];
            if (ch !== "=") clean += ch;
        }
        if (clean.length % 4 === 1) throw new S3Error("VAEL_S3_MALFORMED_RESPONSE", "invalid base64 in service response");
        const out = [];
        for (let i = 0; i < clean.length; i += 4) {
            const chunk = clean.slice(i, i + 4);
            let acc = 0;
            for (let j = 0; j < 4; j++) {
                const idx = j < chunk.length ? B64.indexOf(chunk[j]) : 0;
                if (idx < 0) throw new S3Error("VAEL_S3_MALFORMED_RESPONSE", "invalid base64 in service response");
                acc = (acc << 6) | idx;
            }
            const nbytes = chunk.length === 4 ? 3 : chunk.length - 1;
            if (nbytes >= 1) out.push((acc >> 16) & 255);
            if (nbytes >= 2) out.push((acc >> 8) & 255);
            if (nbytes >= 3) out.push(acc & 255);
        }
        return new uint8(out);
    }

    function toBytes(data, label) {
        if (typeof data === "string") return new textEncoderCtor().encode(data);
        if (data instanceof uint8) {
            const copy = new uint8(data.length);
            copy.set(data);
            return copy;
        }
        if (data instanceof arrayBufferCtor) return new uint8(data).slice();
        if (data && typeof data === "object" && data.buffer instanceof arrayBufferCtor && typeof data.byteLength === "number" && typeof data.byteOffset === "number") {
            // Other TypedArray views.
            return new uint8(new uint8(data.buffer, data.byteOffset, data.byteLength));
        }
        throw new makeTypeError(label + " must be a string, Uint8Array, ArrayBuffer, Blob-like, or ReadableStream");
    }

    async function collectStream(stream) {
        const reader = stream.getReader();
        const parts = [];
        let total = 0;
        for (;;) {
            const step = await reader.read();
            if (step.done) break;
            const chunk = toBytes(step.value, "stream chunk");
            parts.push(chunk);
            total += chunk.length;
        }
        const out = new uint8(total);
        let offset = 0;
        for (const p of parts) { out.set(p, offset); offset += p.length; }
        return out;
    }

    async function dataToBytes(data, label) {
        if (typeof data === "string" || data instanceof uint8 || data instanceof arrayBufferCtor) {
            return toBytes(data, label);
        }
        if (data && typeof data === "object") {
            if (typeof data.arrayBuffer === "function" && typeof data.size === "number") {
                return toBytes(await data.arrayBuffer(), label);
            }
            if (typeof data.getReader === "function") return collectStream(data);
        }
        return toBytes(data, label);
    }

    function isStreamLike(data) {
        return data && typeof data === "object" && typeof data.getReader === "function" && typeof data.arrayBuffer !== "function";
    }

    function unwrap(outcomeText) {
        let outcome;
        try { outcome = jsonParse(outcomeText); } catch (e) {
            throw new S3Error("VAEL_S3_MALFORMED_RESPONSE", "native s3 outcome was not valid JSON");
        }
        if (outcome && outcome.ok === true) return outcome.value;
        if (outcome && outcome.name === "TypeError") throw new makeTypeError(outcome.message);
        throw new S3Error(
            outcome && outcome.code ? outcome.code : "VAEL_S3_SERVICE",
            outcome && outcome.message ? outcome.message : "s3 operation failed",
            outcome || undefined,
        );
    }

    let cancelCounter = 0;
    const CRED_REFRESH_SKEW_MS = 30000;

    function isThenable(v) {
        return v !== null && (typeof v === "object" || typeof v === "function") && typeof v.then === "function";
    }

    function credsExpiresMs(value) {
        if (value === undefined || value === null) return 0;
        if (typeof value === "number") return value;
        if (value instanceof Date) return value.getTime();
        if (typeof value === "string") {
            const n = Date.parse(value);
            return Number.isNaN(n) ? 0 : n;
        }
        return 0;
    }

    function normalizeCreds(value) {
        if (!value || typeof value !== "object" || arrayIsArray(value)) {
            throw new makeTypeError("credentials provider must return an object");
        }
        const c = readOptions(value, "credentials");
        const out = objectCreate(null);
        const ak = c.accessKeyId !== undefined ? c.accessKeyId : c.accessKey;
        const sk = c.secretAccessKey !== undefined ? c.secretAccessKey : c.secretKey;
        const vak = secretString(ak, "accessKeyId");
        if (vak !== undefined) out.accessKeyId = vak;
        const vsk = secretString(sk, "secretAccessKey");
        if (vsk !== undefined) out.secretAccessKey = vsk;
        const vst = secretString(c.sessionToken, "sessionToken");
        if (vst !== undefined) out.sessionToken = vst;
        out.__expiresAt = credsExpiresMs(c.expiresAt);
        return out;
    }

    function mergedConfig(clientRec, creds) {
        const base = clientRec.config;
        if (!creds) return base;
        const out = objectCreate(null);
        for (const k of objectKeys(base)) out[k] = base[k];
        // Replace ALL credential fields atomically as one set: clear any
        // base (e.g. environment) values first, then apply the provider
        // set. An omitted sessionToken clears the old token instead of
        // mixing a stale temporary token with refreshed long-lived keys.
        delete out.accessKeyId;
        delete out.secretAccessKey;
        delete out.sessionToken;
        if (creds.accessKeyId !== undefined) out.accessKeyId = creds.accessKeyId;
        if (creds.secretAccessKey !== undefined) out.secretAccessKey = creds.secretAccessKey;
        if (creds.sessionToken !== undefined) out.sessionToken = creds.sessionToken;
        return out;
    }

    function credsCacheValid(clientRec) {
        return clientRec.credsCache !== null && clientRec.credsExpiresAt > 0 &&
            dateNow() < clientRec.credsExpiresAt - CRED_REFRESH_SKEW_MS;
    }

    function resolveCredsSync(clientRec) {
        const provider = clientRec.credsProvider;
        if (provider === undefined) return clientRec.config;
        if (credsCacheValid(clientRec)) return mergedConfig(clientRec, clientRec.credsCache);
        const value = provider();
        if (isThenable(value)) {
            throw new S3Error("VAEL_S3_INVALID_OPTION", "credentials provider returned a Promise in a synchronous operation; use the async method");
        }
        const creds = normalizeCreds(value);
        clientRec.credsCache = creds;
        clientRec.credsExpiresAt = creds.__expiresAt;
        return mergedConfig(clientRec, creds);
    }

    function resolveCredsAsync(clientRec) {
        const provider = clientRec.credsProvider;
        if (provider === undefined) return makePromise.resolve(clientRec.config);
        if (credsCacheValid(clientRec)) return makePromise.resolve(mergedConfig(clientRec, clientRec.credsCache));
        let value;
        try { value = provider(); } catch (e) { return makePromise.reject(e); }
        const done = (v) => {
            const creds = normalizeCreds(v);
            clientRec.credsCache = creds;
            clientRec.credsExpiresAt = creds.__expiresAt;
            return mergedConfig(clientRec, creds);
        };
        if (isThenable(value)) return makePromise.resolve(value).then(done);
        return makePromise.resolve(done(value));
    }

    function argsForHost(args, cancelId) {
        const out = objectCreate(null);
        for (const k of objectKeys(args)) out[k] = args[k];
        if (cancelId !== undefined) out.__cancelId = cancelId;
        return out;
    }

    function callSync(clientRec, op, args) {
        const config = resolveCredsSync(clientRec);
        const signal = args.__signal;
        let cancelId;
        if (signal !== undefined && signal !== null) {
            if (signal.aborted === true) throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
            cancelCounter += 1;
            cancelId = "vael-s3-" + cancelCounter;
        }
        return unwrap(hostCallSync(op, jsonStringify(config), jsonStringify(argsForHost(args, cancelId))));
    }
    function callAsync(clientRec, op, args) {
        const signal = args.__signal;
        return resolveCredsAsync(clientRec).then((config) => {
            let cancelId;
            let onAbort = null;
            if (signal !== undefined && signal !== null && typeof signal.addEventListener === "function") {
                if (signal.aborted === true) {
                    throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
                }
                cancelCounter += 1;
                cancelId = "vael-s3-" + cancelCounter;
                onAbort = () => {
                    if (hostCancelOp) {
                        try { hostCancelOp(cancelId); } catch (e) { /* token registry may be gone */ }
                    }
                };
                try { signal.addEventListener("abort", onAbort, { once: true }); } catch (e) { onAbort = null; }
            } else if (signal !== undefined && signal !== null && signal.aborted === true) {
                throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
            }
            const cleanup = () => {
                if (onAbort && signal && typeof signal.removeEventListener === "function") {
                    try { signal.removeEventListener("abort", onAbort); } catch (e) { /* ignore */ }
                }
            };
            let promise;
            try {
                promise = hostCallAsync(op, jsonStringify(config), jsonStringify(argsForHost(args, cancelId)));
            } catch (e) {
                cleanup();
                throw e;
            }
            return makePromise.resolve(promise).then(
                (text) => { cleanup(); return unwrap(text); },
                (e) => { cleanup(); throw e; },
            );
        });
    }

    function metadataRecord(pairs) {
        const rec = objectCreate(null);
        if (pairs) {
            for (let i = 0; i < pairs.length; i++) rec[pairs[i][0]] = pairs[i][1];
        }
        return freeze(rec);
    }

    function statFromValue(v, keyFallback) {
        const checksums = objectCreate(null);
        if (Array.isArray(v.checksums)) {
            for (const c of v.checksums) checksums[c.algorithm] = c.value;
        }
        const meta = objectCreate(null);
        if (v.metadata && typeof v.metadata === "object") {
            for (const k of objectKeys(v.metadata)) meta[k] = v.metadata[k];
        }
        const out = objectCreate(null);
        out.key = v.key !== undefined ? v.key : keyFallback;
        out.size = v.size;
        out.etag = v.etag;
        out.lastModified = new Date(v.lastModifiedMs || 0);
        out.type = v.type;
        if (v.versionId != null) out.versionId = v.versionId;
        if (v.storageClass != null) out.storageClass = v.storageClass;
        out.checksums = freeze(checksums);
        out.metadata = freeze(meta);
        return freeze(out);
    }

    function listFromValue(v) {
        const contents = [];
        for (const c of v.contents || []) {
            const item = objectCreate(null);
            item.key = c.key;
            item.size = c.size;
            item.etag = c.etag;
            item.lastModified = new Date(c.lastModifiedMs || 0);
            if (c.storageClass != null) item.storageClass = c.storageClass;
            if (c.owner) {
                const owner = objectCreate(null);
                if (c.owner.id != null) owner.id = c.owner.id;
                if (c.owner.displayName != null) owner.displayName = c.owner.displayName;
                item.owner = freeze(owner);
            }
            contents.push(freeze(item));
        }
        const prefixes = [];
        for (const p of v.commonPrefixes || []) prefixes.push(freeze({ prefix: p.prefix }));
        const out = objectCreate(null);
        out.name = v.name;
        if (v.prefix != null) out.prefix = v.prefix;
        if (v.delimiter != null) out.delimiter = v.delimiter;
        out.maxKeys = v.maxKeys;
        out.keyCount = v.keyCount;
        out.isTruncated = v.isTruncated === true;
        if (v.nextContinuationToken != null) out.nextContinuationToken = v.nextContinuationToken;
        out.contents = freeze(contents);
        out.commonPrefixes = freeze(prefixes);
        return freeze(out);
    }

    function writeResultFromValue(v, fallbackKey, fallbackBucket) {
        const out = objectCreate(null);
        out.key = v.key !== undefined ? v.key : fallbackKey;
        out.bucket = v.bucket !== undefined ? v.bucket : fallbackBucket;
        out.etag = v.etag;
        out.size = v.size;
        if (v.versionId != null) out.versionId = v.versionId;
        if (v.checksum) out.checksum = freeze({ algorithm: v.checksum.algorithm, value: v.checksum.value });
        return freeze(out);
    }

    const CLIENTS = new WeakMap();
    const FILES = new WeakMap();
    const WRITERS = new WeakMap();
    const CLIENT_TOKEN = Symbol("vaeljs.s3.client");
    const FILE_CTOR = Symbol("vaeljs.s3.file-ctor");
    const WRITER_CTOR = Symbol("vaeljs.s3.writer-ctor");
    const FILE_TOKEN = Symbol("vaeljs.s3.file");
    const WRITER_TOKEN = Symbol("vaeljs.s3.writer");

    const CLIENT_OPTION_KEYS = ["bucket", "endpoint", "region", "accessKeyId", "secretAccessKey", "sessionToken", "credentials", "anonymous", "addressingStyle", "virtualHostedStyle", "forcePathStyle", "requestPayer", "checksumPolicy", "checksumAlgorithm", "unsignedPayload", "allowInsecureHttp", "allowPrivateIps", "timeoutMs", "connectTimeoutMs", "maxReadBytes", "partSize", "multipartThreshold", "queueSize", "retry"];
    const CALL_KEYS = ["bucket", "signal", "requestPayer", "versionId"];
    const READ_KEYS = CALL_KEYS.concat(["maxBytes", "ifMatch", "ifNoneMatch", "ifModifiedSince", "ifUnmodifiedSince"]);
    const WRITE_KEYS = CALL_KEYS.concat(["type", "contentDisposition", "contentEncoding", "cacheControl", "acl", "storageClass", "metadata", "ifMatch", "ifNoneMatch", "partSize", "queueSize", "multipartThreshold", "checksumAlgorithm"]);

    function secretString(value, label) {
        if (value === undefined) return undefined;
        if (typeof value === "string") return value;
        if (value && typeof value === "object" && typeof value.reveal === "function") {
            const revealed = value.reveal();
            if (typeof revealed !== "string") throw new makeTypeError(label + " secret must reveal a string");
            return revealed;
        }
        if (value && typeof value === "object" && typeof value.getSecret === "function") {
            const revealed = value.getSecret();
            if (typeof revealed !== "string") throw new makeTypeError(label + " secret must reveal a string");
            return revealed;
        }
        throw new makeTypeError(label + " must be a string or SecretValue");
    }

    function validateMetadata(value, label) {
        if (value === undefined) return undefined;
        if (!isPlainObject(value)) throw new makeTypeError(label + ".metadata must be a plain object");
        const out = objectCreate(null);
        for (const k of objectKeys(value)) {
            const desc = getOpts(value, k);
            if (!desc || !("value" in desc)) throw new makeTypeError(label + ".metadata." + k + " must be a data property");
            if (typeof desc.value !== "string") throw new makeTypeError(label + ".metadata." + k + " must be a string");
            checkNoControl(k, label + ".metadata name");
            if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(k)) throw new S3Error("VAEL_S3_INVALID_OPTION", label + ".metadata name is invalid");
            checkNoControl(desc.value, label + ".metadata." + k);
            out[k] = desc.value;
        }
        return out;
    }

    function normalizeCallOptions(rawOpts, allowed, label) {
        const opts = readOptions(rawOpts, label);
        checkKeys(opts, allowed, label);
        checkSignal(opts, label);
        return opts;
    }

    function buildWriteArgs(opts) {
        const args = objectCreate(null);
        const type = optString(opts, "type", "options");
        if (type !== undefined) { checkNoControl(type, "options.type"); args.type = type; }
        const cd = optString(opts, "contentDisposition", "options");
        if (cd !== undefined) { checkNoControl(cd, "options.contentDisposition"); args.contentDisposition = cd; }
        const ce = optString(opts, "contentEncoding", "options");
        if (ce !== undefined) { checkNoControl(ce, "options.contentEncoding"); args.contentEncoding = ce; }
        const cc = optString(opts, "cacheControl", "options");
        if (cc !== undefined) { checkNoControl(cc, "options.cacheControl"); args.cacheControl = cc; }
        const acl = optString(opts, "acl", "options");
        if (acl !== undefined) { checkNoControl(acl, "options.acl"); args.acl = acl; }
        const sc = optString(opts, "storageClass", "options");
        if (sc !== undefined) { checkNoControl(sc, "options.storageClass"); args.storageClass = sc; }
        const meta = validateMetadata(opts.metadata, "options");
        if (meta !== undefined) args.metadata = meta;
        const im = optString(opts, "ifMatch", "options");
        if (im !== undefined) { checkNoControl(im, "options.ifMatch"); args.ifMatch = im; }
        const inm = optString(opts, "ifNoneMatch", "options");
        if (inm !== undefined) { checkNoControl(inm, "options.ifNoneMatch"); args.ifNoneMatch = inm; }
        const ps = optInt(opts, "partSize", "options", 1024, 536870912);
        if (ps !== undefined) args.partSize = ps;
        const mt = optInt(opts, "multipartThreshold", "options", 1, 5368709120);
        if (mt !== undefined) args.multipartThreshold = mt;
        const algo = optString(opts, "checksumAlgorithm", "options");
        if (algo !== undefined) {
            if (algo !== "crc32" && algo !== "crc32c" && algo !== "sha256") throw new makeRangeError("options.checksumAlgorithm is invalid");
            args.checksumAlgorithm = algo;
        }
        const qs = optInt(opts, "queueSize", "options", 1, 16);
        if (qs !== undefined) args.queueSize = qs;
        const rp = optString(opts, "requestPayer", "options");
        if (rp !== undefined) {
            if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\"");
            args.requestPayer = rp;
        }
        return attachSignal(args, opts);
    }

    function bucketOf(rec, opts) {
        const b = (opts && opts.bucket !== undefined ? optString(opts, "bucket", "options") : undefined) || rec.config.bucket;
        if (b === undefined) throw new S3Error("VAEL_S3_INVALID_OPTION", "bucket is required (client option or per-call option)");
        return checkBucketName(b);
    }

    function clientConfigFromOptions(rawOpts) {
        const opts = rawOpts === undefined ? objectCreate(null) : readOptions(rawOpts, "S3Client options");
        checkKeys(opts, CLIENT_OPTION_KEYS, "S3Client options");
        const config = objectCreate(null);
        const bucket = optString(opts, "bucket", "options");
        if (bucket !== undefined) config.bucket = bucket;
        const endpoint = optString(opts, "endpoint", "options");
        if (endpoint !== undefined) config.endpoint = endpoint;
        const region = optString(opts, "region", "options");
        if (region !== undefined) config.region = region;
        const ak = typeof opts.accessKeyId === "string"
            ? opts.accessKeyId
            : secretString(opts.accessKeyId, "accessKeyId");
        if (ak !== undefined) config.accessKeyId = ak;
        const sk = secretString(opts.secretAccessKey, "secretAccessKey");
        if (sk !== undefined) config.secretAccessKey = sk;
        const st = secretString(opts.sessionToken, "sessionToken");
        if (st !== undefined) config.sessionToken = st;
        const creds = opts.credentials;
        if (creds !== undefined) {
            if (typeof creds !== "function" && creds !== null && typeof creds === "object") {
                const c = readOptions(creds, "credentials");
                const cak = secretString(c.accessKeyId, "accessKeyId");
                if (cak !== undefined) config.accessKeyId = cak;
                const csk = secretString(c.secretAccessKey, "secretAccessKey");
                if (csk !== undefined) config.secretAccessKey = csk;
                const cst = secretString(c.sessionToken, "sessionToken");
                if (cst !== undefined) config.sessionToken = cst;
            } else if (typeof creds === "function") {
                // Refreshing provider: () => S3Credentials | Promise<S3Credentials>,
                // optionally with expiresAt (epoch ms / Date / ISO string).
                // Stored non-enumerably; resolved per call below.
                defineOwn(config, "__credsProvider", creds, false, true);
            } else {
                throw new makeTypeError("credentials must be an object");
            }
        }
        const anon = optBool(opts, "anonymous", "options");
        if (anon !== undefined) config.anonymous = anon;
        const style = optString(opts, "addressingStyle", "options");
        if (style !== undefined) {
            if (style !== "auto" && style !== "path" && style !== "virtual-hosted") throw new makeRangeError("addressingStyle must be auto, path, or virtual-hosted");
            config.addressingStyle = style;
        }
        const vh = optBool(opts, "virtualHostedStyle", "options");
        if (vh !== undefined) config.forcePathStyle = !vh;
        const fps = optBool(opts, "forcePathStyle", "options");
        if (fps !== undefined) config.forcePathStyle = fps;
        const rp = optString(opts, "requestPayer", "options");
        if (rp !== undefined && rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\"");
        if (rp !== undefined) config.requestPayer = rp;
        const cp = optString(opts, "checksumPolicy", "options");
        if (cp !== undefined) {
            if (cp !== "when-required" && cp !== "always") throw new makeRangeError("checksumPolicy must be when-required or always");
            config.checksumPolicy = cp;
        }
        const ca = optString(opts, "checksumAlgorithm", "options");
        if (ca !== undefined) {
            if (ca !== "crc32" && ca !== "crc32c" && ca !== "sha256") throw new makeRangeError("checksumAlgorithm is invalid");
            config.checksumAlgorithm = ca;
        }
        const up = optBool(opts, "unsignedPayload", "options");
        if (up !== undefined) config.unsignedPayload = up;
        const insecure = optBool(opts, "allowInsecureHttp", "options");
        if (insecure !== undefined) config.allowInsecureHttp = insecure;
        const priv = optBool(opts, "allowPrivateIps", "options");
        if (priv !== undefined) config.allowPrivateIps = priv;
        const tms = optInt(opts, "timeoutMs", "options", 1, 600000);
        if (tms !== undefined) config.timeoutMs = tms;
        const ctms = optInt(opts, "connectTimeoutMs", "options", 1, 600000);
        if (ctms !== undefined) config.connectTimeoutMs = ctms;
        const mr = optInt(opts, "maxReadBytes", "options", 1, 536870912);
        if (mr !== undefined) config.maxReadBytes = mr;
        const ps = optInt(opts, "partSize", "options", 1024, 536870912);
        if (ps !== undefined) config.partSize = ps;
        const mt = optInt(opts, "multipartThreshold", "options", 1, 5368709120);
        if (mt !== undefined) config.multipartThreshold = mt;
        const qs = optInt(opts, "queueSize", "options", 1, 16);
        if (qs !== undefined) config.queueSize = qs;
        const retry = optInt(opts, "retry", "options", 0, 8);
        if (retry !== undefined) config.retry = retry;
        return config;
    }

    function makeClientRecord(config) {
        const providerDesc = getOpts(config, "__credsProvider");
        const rec = {
            token: CLIENT_TOKEN,
            config,
            credsProvider: providerDesc && "value" in providerDesc ? providerDesc.value : undefined,
            credsCache: null,
            credsExpiresAt: 0,
            closed: false,
        };
        return rec;
    }

    function mergeOverrides(base, overrides) {
        const out = objectCreate(null);
        for (const k of objectKeys(base)) out[k] = base[k];
        if (overrides) for (const k of objectKeys(overrides)) out[k] = overrides[k];
        return out;
    }

    class S3Client {
        constructor(options) {
            if (!new.target) throw new makeTypeError("S3Client constructor requires new");
            if (arguments.length !== 1) throw new makeTypeError("S3Client takes exactly one options argument");
            const config = clientConfigFromOptions(options);
            // Validate eagerly via a presign-free probe? Config validation
            // happens in Rust on first use; validate here for fail-fast by
            // round-tripping a lightweight endpoint check through host when
            // available is unnecessary: Rust errors surface on first call.
            weakMapSet(CLIENTS, this, makeClientRecord(config));
            defineOwn(this, "bucket", config.bucket, true, false);
            // endpoint/region/addressingStyle are informational defaults;
            // Rust resolves the effective values.
            // Raw endpoints are not enumerable: an endpoint string can
            // embed userinfo and must not surface in JSON/spread output.
            defineOwn(this, "endpoint", config.endpoint !== undefined ? config.endpoint : "https://s3.amazonaws.com", false, false);
            defineOwn(this, "region", config.region !== undefined ? config.region : "us-east-1", true, false);
            defineOwn(this, "addressingStyle", config.addressingStyle !== undefined ? config.addressingStyle : "auto", true, false);
        }

        static fromEnv(overrides) {
            const env = (name) => {
                if (hostEnvGet) {
                    const v = hostEnvGet(name);
                    if (v !== undefined && v !== null) return v;
                }
                return undefined;
            };
            const base = objectCreate(null);
            const put = (key, names) => {
                for (const n of names) {
                    const v = env(n);
                    if (v !== undefined) { base[key] = v; return; }
                }
            };
            put("accessKeyId", ["S3_ACCESS_KEY_ID", "AWS_ACCESS_KEY_ID"]);
            put("secretAccessKey", ["S3_SECRET_ACCESS_KEY", "AWS_SECRET_ACCESS_KEY"]);
            put("sessionToken", ["S3_SESSION_TOKEN", "AWS_SESSION_TOKEN"]);
            put("region", ["S3_REGION", "AWS_REGION", "AWS_DEFAULT_REGION"]);
            put("endpoint", ["S3_ENDPOINT", "AWS_ENDPOINT_URL_S3", "AWS_ENDPOINT_URL"]);
            put("bucket", ["S3_BUCKET"]);
            const fps = env("S3_FORCE_PATH_STYLE");
            if (fps !== undefined) base.forcePathStyle = fps === "true" || fps === "1";
            const ov = overrides === undefined ? null : readOptions(overrides, "fromEnv overrides");
            return new S3Client(mergeOverrides(base, ov));
        }

        static fromConfig(config, prefix) {
            if (!config || typeof config.get !== "function") throw new makeTypeError("fromConfig requires a ConfigSnapshot");
            const p = prefix === undefined ? "" : makeString(prefix);
            const read = (key) => {
                try {
                    const v = config.get(p + key);
                    return v === undefined || v === null ? undefined : v;
                } catch (e) { return undefined; }
            };
            const secret = (key) => {
                try {
                    const v = typeof config.getSecret === "function" ? config.getSecret(p + key) : undefined;
                    if (v === undefined || v === null) return undefined;
                    if (typeof v === "string") return v;
                    if (typeof v.reveal === "function") return v.reveal();
                    return undefined;
                } catch (e) { return undefined; }
            };
            const opts = objectCreate(null);
            const bucket = read("bucket"); if (bucket !== undefined) opts.bucket = bucket;
            const endpoint = read("endpoint"); if (endpoint !== undefined) opts.endpoint = endpoint;
            const region = read("region"); if (region !== undefined) opts.region = region;
            const style = read("addressingStyle"); if (style !== undefined) opts.addressingStyle = style;
            const ak = secret("accessKeyId"); if (ak !== undefined) opts.accessKeyId = ak;
            const sk = secret("secretAccessKey"); if (sk !== undefined) opts.secretAccessKey = sk;
            const st = secret("sessionToken"); if (st !== undefined) opts.sessionToken = st;
            const insecure = read("allowInsecureHttp"); if (insecure !== undefined) opts.allowInsecureHttp = insecure === true || insecure === "true";
            const priv = read("allowPrivateIps"); if (priv !== undefined) opts.allowPrivateIps = priv === true || priv === "true";
            return new S3Client(opts);
        }

        #rec() {
            const rec = weakMapGet(CLIENTS, this);
            if (!rec || rec.token !== CLIENT_TOKEN) throw new makeTypeError("S3Client method called on incompatible receiver");
            if (rec.closed) throw new S3Error("VAEL_S3_CLOSED", "S3Client is closed");
            return rec;
        }

        file(key, options) {
            const rec = this.#rec();
            if (typeof key !== "string") throw new makeTypeError("file key must be a string");
            const opts = options === undefined ? objectCreate(null) : readOptions(options, "file options");
            checkKeys(opts, ["bucket", "type"], "file options");
            const bucket = opts.bucket !== undefined ? optString(opts, "bucket", "options") : undefined;
            const type = opts.type !== undefined ? optString(opts, "type", "options") : undefined;
            return makeFile(rec, this, key, bucket, type);
        }

        stat(key, options) { return this.#fileOf(key, options).stat(options); }
        statSync(key, options) { return this.#fileOf(key, options).statSync(options); }
        exists(key, options) { return this.#fileOf(key, options).exists(options); }
        existsSync(key, options) { return this.#fileOf(key, options).existsSync(options); }
        bytes(key, options) { return this.#fileOf(key, options).bytes(options); }
        bytesSync(key, options) { return this.#fileOf(key, options).bytesSync(options); }
        text(key, options) { return this.#fileOf(key, options).text(options); }
        textSync(key, options) { return this.#fileOf(key, options).textSync(options); }
        json(key, options) { return this.#fileOf(key, options).json(options); }
        jsonSync(key, options) { return this.#fileOf(key, options).jsonSync(options); }
        arrayBuffer(key, options) { return this.#fileOf(key, options).arrayBuffer(options); }
        arrayBufferSync(key, options) { return this.#fileOf(key, options).arrayBufferSync(options); }
        stream(key, options) { return this.#fileOf(key, options).stream(options); }
        write(key, data, options) {
            if (arguments.length < 2) throw new makeTypeError("write requires key and data");
            const f = this.#fileOf(key, options);
            return f.write(data, options);
        }
        writeSync(key, data, options) {
            if (arguments.length < 2) throw new makeTypeError("writeSync requires key and data");
            return this.#fileOf(key, options).writeSync(data, options);
        }
        writer(key, options) { return this.#fileOf(key, options).writer(options); }
        delete(key, options) { return this.#fileOf(key, options).delete(options); }
        deleteSync(key, options) { return this.#fileOf(key, options).deleteSync(options); }
        deleteMany(keys, options) { return clientDeleteMany(this.#rec(), keys, options, false); }
        deleteManySync(keys, options) { return clientDeleteMany(this.#rec(), keys, options, true); }
        copyObject(source, dest, options) { return clientCopyObject(this.#rec(), source, dest, options, false); }
        copyObjectSync(source, dest, options) { return clientCopyObject(this.#rec(), source, dest, options, true); }
        list(options) { return clientList(this.#rec(), options, false); }
        listSync(options) { return clientList(this.#rec(), options, true); }
        async *listAll(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS.concat(["prefix", "delimiter", "startAfter", "continuationToken", "maxKeys", "fetchOwner", "maxObjects"]), "list options");
            const maxObjects = optInt(opts, "maxObjects", "options", 1, 100000000) || 100000;
            let yielded = 0;
            let token = opts.continuationToken;
            for (;;) {
                const args = objectCreate(null);
                args.bucket = bucketOf(this.#rec(), opts);
                if (opts.prefix !== undefined) args.prefix = opts.prefix;
                if (opts.delimiter !== undefined) args.delimiter = opts.delimiter;
                if (opts.startAfter !== undefined) args.startAfter = opts.startAfter;
                if (token !== undefined) args.continuationToken = token;
                if (opts.maxKeys !== undefined) args.maxKeys = opts.maxKeys;
                if (opts.fetchOwner !== undefined) args.fetchOwner = opts.fetchOwner;
                attachSignal(args, opts);
                const page = listFromValue(await callAsync(this.#rec(), "list", args));
                for (const item of page.contents) {
                    if (yielded >= maxObjects) return;
                    yielded += 1;
                    yield item;
                }
                if (!page.isTruncated || page.nextContinuationToken === undefined) return;
                token = page.nextContinuationToken;
            }
        }
        presign(key, options) { return this.#fileOf(key, options).presign(options); }

        #fileOf(key, options) {
            const rec = this.#rec();
            if (typeof key !== "string") throw new makeTypeError("key must be a string");
            let bucket;
            let type;
            if (options && typeof options === "object") {
                // Bucket may ride along on call options for client-level ops.
                const probe = readOptions(options, "options");
                if (probe.bucket !== undefined) bucket = optString(probe, "bucket", "options");
            }
            return makeFile(rec, this, key, bucket, type);
        }

        close() {
            const rec = weakMapGet(CLIENTS, this);
            if (rec && rec.token === CLIENT_TOKEN) rec.closed = true;
        }
        [symbolDispose]() { this.close(); }
    }
    freeze(S3Client.prototype);
    freeze(S3Client);

    function clientDeleteMany(rec, keys, rawOptions, sync) {
        if (!Array.isArray(keys) || keys.length === 0) throw new makeTypeError("deleteMany keys must be a non-empty array");
        const normalized = [];
        for (const item of keys) {
            if (typeof item === "string") normalized.push(item);
            else if (isPlainObject(item)) {
                const itemKey = ownValue(item, "key", "deleteMany entry");
                if (typeof itemKey !== "string") throw new makeTypeError("deleteMany keys must be strings or {key, versionId} objects");
                const o = objectCreate(null); o.key = itemKey;
                const itemVersion = ownValue(item, "versionId", "deleteMany entry");
                if (itemVersion !== undefined) o.versionId = checkVersionId(itemVersion, "deleteMany versionId");
                normalized.push(freeze(o));
            } else throw new makeTypeError("deleteMany keys must be strings or {key, versionId} objects");
        }
        const opts = normalizeCallOptions(rawOptions, CALL_KEYS.concat(["quiet", "sequentialFallback"]), "deleteMany options");
        checkSignal(opts, "options");
        const args = objectCreate(null);
        args.bucket = bucketOf(rec, opts);
        args.keys = normalized;
        if (opts.quiet !== undefined) args.quiet = optBool(opts, "quiet", "options");
        if (opts.sequentialFallback !== undefined) args.sequentialFallback = optBool(opts, "sequentialFallback", "options");
        const rp = optString(opts, "requestPayer", "options");
        if (rp !== undefined) { if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\""); args.requestPayer = rp; }
        attachSignal(args, opts);
        const run = (isSync) => isSync ? callSync(rec, "deleteMany", args) : callAsync(rec, "deleteMany", args);
        const finish = (v) => freeze({
            deleted: freeze((v.deleted || []).map((d) => freeze(d))),
            errors: freeze((v.errors || []).map((e) => freeze(e))),
        });
        if (sync) return finish(run(true));
        return makePromise.resolve(run(false)).then(finish);
    }

    function clientCopyObject(rec, source, dest, rawOptions, sync) {
        const parseSide = (side, label) => {
            if (typeof side === "string") return { key: side };
            if (!isPlainObject(side)) throw new makeTypeError(label + " must be a string key or {bucket, key} object");
            const sideKey = ownValue(side, "key", label);
            if (typeof sideKey !== "string") throw new makeTypeError(label + ".key must be a string");
            return {
                key: sideKey,
                bucket: ownValue(side, "bucket", label),
                versionId: ownValue(side, "versionId", label),
            };
        };
        const src = parseSide(source, "copyObject source");
        const dst = parseSide(dest, "copyObject dest");
        const opts = normalizeCallOptions(rawOptions, CALL_KEYS.concat(["sourceBucket", "sourceKey", "sourceVersionId", "metadataDirective", "metadata", "type", "storageClass", "acl"]), "copyObject options");
        checkSignal(opts, "options");
        const args = objectCreate(null);
        args.sourceBucket = src.bucket !== undefined ? src.bucket : (opts.sourceBucket !== undefined ? opts.sourceBucket : bucketOf(rec, opts));
        args.sourceKey = src.key;
        if (src.versionId !== undefined) args.sourceVersionId = src.versionId;
        if (opts.sourceVersionId !== undefined) args.sourceVersionId = opts.sourceVersionId;
        args.bucket = dst.bucket !== undefined ? dst.bucket : bucketOf(rec, opts);
        args.destKey = dst.key;
        if (opts.metadataDirective !== undefined) args.metadataDirective = optString(opts, "metadataDirective", "options");
        const meta = validateMetadata(opts.metadata, "options");
        if (meta !== undefined) args.metadata = meta;
        const t = optString(opts, "type", "options"); if (t !== undefined) args.type = t;
        const sc = optString(opts, "storageClass", "options"); if (sc !== undefined) { checkNoControl(sc, "options.storageClass"); args.storageClass = sc; }
        const acl = optString(opts, "acl", "options"); if (acl !== undefined) { checkNoControl(acl, "options.acl"); args.acl = acl; }
        if (args.sourceVersionId !== undefined) args.sourceVersionId = checkVersionId(args.sourceVersionId, "sourceVersionId");
        const rp = optString(opts, "requestPayer", "options");
        if (rp !== undefined) { if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\""); args.requestPayer = rp; }
        attachSignal(args, opts);
        const run = sync ? callSync(rec, "copyObject", args) : callAsync(rec, "copyObject", args);
        const finish = (v) => {
            const out = objectCreate(null);
            out.etag = v.etag;
            if (v.lastModifiedMs != null) out.lastModified = new Date(v.lastModifiedMs);
            if (v.versionId != null) out.versionId = v.versionId;
            return freeze(out);
        };
        if (sync) return finish(run);
        return makePromise.resolve(run).then(finish);
    }

    function clientList(rec, rawOptions, sync) {
        const opts = normalizeCallOptions(rawOptions, CALL_KEYS.concat(["prefix", "delimiter", "startAfter", "continuationToken", "maxKeys", "fetchOwner"]), "list options");
        checkSignal(opts, "options");
        const args = objectCreate(null);
        args.bucket = bucketOf(rec, opts);
        const prefix = optString(opts, "prefix", "options"); if (prefix !== undefined) args.prefix = prefix;
        const delimiter = optString(opts, "delimiter", "options"); if (delimiter !== undefined) args.delimiter = delimiter;
        const startAfter = optString(opts, "startAfter", "options"); if (startAfter !== undefined) args.startAfter = startAfter;
        const token = optString(opts, "continuationToken", "options"); if (token !== undefined) args.continuationToken = token;
        const maxKeys = optInt(opts, "maxKeys", "options", 1, 1000); if (maxKeys !== undefined) args.maxKeys = maxKeys;
        const fo = optBool(opts, "fetchOwner", "options"); if (fo !== undefined) args.fetchOwner = fo;
        const rp = optString(opts, "requestPayer", "options");
        if (rp !== undefined) { if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\""); args.requestPayer = rp; }
        attachSignal(args, opts);
        if (sync) return listFromValue(callSync(rec, "list", args));
        return makePromise.resolve(callAsync(rec, "list", args)).then(listFromValue);
    }

    function makeFile(rec, client, key, bucketOpt, typeOpt) {
        const file = new S3File(FILE_CTOR);
        weakMapSet(FILES, file, {
            token: FILE_TOKEN, rec, client, key, bucket: bucketOpt, type: typeOpt, range: undefined,
        });
        return file;
    }

    function fileRec(self) {
        const rec = weakMapGet(FILES, self);
        if (!rec || rec.token !== FILE_TOKEN) throw new makeTypeError("S3File method called on incompatible receiver");
        if (rec.rec.closed) throw new S3Error("VAEL_S3_CLOSED", "S3Client is closed");
        return rec;
    }

    class S3File {
        constructor(token) {
            if (token !== FILE_CTOR) throw new makeTypeError("S3File is constructed via S3Client.file(key)");
        }
        get key() { return fileRec(this).key; }
        get bucket() {
            const rec = fileRec(this);
            return rec.bucket !== undefined ? rec.bucket : rec.rec.config.bucket;
        }
        get range() {
            const rec = fileRec(this);
            return rec.range ? freeze({ start: rec.range.start, end: rec.range.end }) : undefined;
        }

        slice(start, end, options) {
            const rec = fileRec(this);
            let sRel = 0;
            let eRel;
            if (start !== undefined) {
                if (typeof start !== "number" || !numberIsSafeInteger(start) || start < 0) throw new makeRangeError("slice start must be a non-negative safe integer");
                sRel = start;
            }
            if (end !== undefined) {
                if (typeof end !== "number" || !numberIsSafeInteger(end) || end < 0) throw new makeRangeError("slice end must be a non-negative safe integer");
                eRel = end;
            }
            if (eRel !== undefined && eRel < sRel) throw new makeRangeError("slice end must be >= slice start");
            // Compose with the parent range and clamp to it:
            // file.slice(100,200).slice(10,20) -> absolute 110..120.
            const parentStart = rec.range ? rec.range.start : 0;
            const parentEnd = rec.range ? rec.range.end : undefined;
            let absStart = parentStart + sRel;
            let absEnd;
            if (eRel !== undefined) absEnd = parentStart + eRel;
            else absEnd = parentEnd;
            if (parentEnd !== undefined && (absEnd === undefined || absEnd > parentEnd)) absEnd = parentEnd;
            if (parentEnd !== undefined && absStart > parentEnd) absStart = parentEnd;
            if (absEnd !== undefined && absEnd < absStart) absEnd = absStart;
            const child = new S3File(FILE_CTOR);
            weakMapSet(FILES, child, {
                token: FILE_TOKEN, rec: rec.rec, client: rec.client, key: rec.key,
                bucket: rec.bucket, type: rec.type,
                range: { start: absStart, end: absEnd },
            });
            return child;
        }

        #readArgs(opts) {
            const rec = fileRec(this);
            const args = objectCreate(null);
            args.bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            args.key = rec.key;
            if (rec.range) {
                args.rangeStart = rec.range.start;
                if (rec.range.end !== undefined) args.rangeEnd = rec.range.end - 1;
            }
            const maxBytes = optInt(opts, "maxBytes", "options", 1, 536870912);
            if (maxBytes !== undefined) args.maxBytes = maxBytes;
            const im = optString(opts, "ifMatch", "options"); if (im !== undefined) { checkNoControl(im, "options.ifMatch"); args.ifMatch = im; }
            const inm = optString(opts, "ifNoneMatch", "options"); if (inm !== undefined) { checkNoControl(inm, "options.ifNoneMatch"); args.ifNoneMatch = inm; }
            const ims = optString(opts, "ifModifiedSince", "options"); if (ims !== undefined) { checkNoControl(ims, "options.ifModifiedSince"); args.ifModifiedSince = ims; }
            const ius = optString(opts, "ifUnmodifiedSince", "options"); if (ius !== undefined) { checkNoControl(ius, "options.ifUnmodifiedSince"); args.ifUnmodifiedSince = ius; }
            const vid = checkVersionId(optString(opts, "versionId", "options"), "options.versionId");
            if (vid !== undefined) args.versionId = vid;
            const rp = optString(opts, "requestPayer", "options");
            if (rp !== undefined) {
                if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\"");
                args.requestPayer = rp;
            }
            return attachSignal(args, opts);
        }
        #callArgs(opts) {
            const rec = fileRec(this);
            const args = objectCreate(null);
            args.bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            args.key = rec.key;
            const vid = checkVersionId(optString(opts, "versionId", "options"), "options.versionId");
            if (vid !== undefined) args.versionId = vid;
            const rp = optString(opts, "requestPayer", "options");
            if (rp !== undefined) {
                if (rp !== "requester") throw new makeRangeError("requestPayer must be \"requester\"");
                args.requestPayer = rp;
            }
            return attachSignal(args, opts);
        }
        #isEmptyRange() {
            const rec = fileRec(this);
            return !!(rec.range && rec.range.end !== undefined && rec.range.end <= rec.range.start);
        }

        stat(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "stat options");
            return makePromise.resolve(callAsync(fileRec(this).rec, "stat", this.#callArgs(opts))).then((v) => statFromValue(v, fileRec(this).key));
        }
        statSync(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "stat options");
            return statFromValue(callSync(fileRec(this).rec, "stat", this.#callArgs(opts)), fileRec(this).key);
        }
        exists(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "exists options");
            return callAsync(fileRec(this).rec, "exists", this.#callArgs(opts));
        }
        existsSync(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "exists options");
            return callSync(fileRec(this).rec, "exists", this.#callArgs(opts)) === true;
        }
        #emptyArgs(opts) {
            // Validate read options/signal/preconditions BEFORE any
            // empty-range shortcut is taken.
            const args = this.#readArgs(opts);
            const hasPre = args.ifMatch !== undefined || args.ifNoneMatch !== undefined ||
                args.ifModifiedSince !== undefined || args.ifUnmodifiedSince !== undefined;
            return { args, hasPre };
        }
        #validateEmptySync(opts) {
            const { args, hasPre } = this.#emptyArgs(opts);
            if (hasPre) {
                // Enforce preconditions against HEAD; a failing
                // precondition throws instead of returning empty data.
                const statArgs = objectCreate(null);
                statArgs.bucket = args.bucket;
                statArgs.key = args.key;
                if (args.ifMatch !== undefined) statArgs.ifMatch = args.ifMatch;
                if (args.ifNoneMatch !== undefined) statArgs.ifNoneMatch = args.ifNoneMatch;
                if (args.ifModifiedSince !== undefined) statArgs.ifModifiedSince = args.ifModifiedSince;
                if (args.ifUnmodifiedSince !== undefined) statArgs.ifUnmodifiedSince = args.ifUnmodifiedSince;
                if (args.versionId !== undefined) statArgs.versionId = args.versionId;
                if (args.requestPayer !== undefined) statArgs.requestPayer = args.requestPayer;
                attachSignal(statArgs, opts);
                callSync(fileRec(this).rec, "stat", statArgs);
            }
            return undefined;
        }
        #validateEmptyAsync(opts) {
            const { args, hasPre } = this.#emptyArgs(opts);
            if (!hasPre) return makePromise.resolve();
            const statArgs = objectCreate(null);
            statArgs.bucket = args.bucket;
            statArgs.key = args.key;
            if (args.ifMatch !== undefined) statArgs.ifMatch = args.ifMatch;
            if (args.ifNoneMatch !== undefined) statArgs.ifNoneMatch = args.ifNoneMatch;
            if (args.ifModifiedSince !== undefined) statArgs.ifModifiedSince = args.ifModifiedSince;
            if (args.ifUnmodifiedSince !== undefined) statArgs.ifUnmodifiedSince = args.ifUnmodifiedSince;
            if (args.versionId !== undefined) statArgs.versionId = args.versionId;
            if (args.requestPayer !== undefined) statArgs.requestPayer = args.requestPayer;
            attachSignal(statArgs, opts);
            return makePromise.resolve(callAsync(fileRec(this).rec, "stat", statArgs)).then(() => undefined);
        }
        bytes(options) {
            const opts = normalizeCallOptions(options, READ_KEYS, "read options");
            if (this.#isEmptyRange()) {
                return this.#validateEmptyAsync(opts).then(() => new uint8(0));
            }
            return makePromise.resolve(callAsync(fileRec(this).rec, "getBytes", this.#readArgs(opts))).then((v) => base64ToBytes(v.dataBase64));
        }
        bytesSync(options) {
            const opts = normalizeCallOptions(options, READ_KEYS, "read options");
            if (this.#isEmptyRange()) {
                this.#validateEmptySync(opts);
                return new uint8(0);
            }
            return base64ToBytes(callSync(fileRec(this).rec, "getBytes", this.#readArgs(opts)).dataBase64);
        }
        text(options) {
            return this.bytes(options).then((b) => {
                try { return new textDecoderCtor("utf-8", { fatal: true }).decode(b); }
                catch (e) { throw new S3Error("VAEL_S3_INVALID_UTF8", "object body is not valid UTF-8"); }
            });
        }
        textSync(options) {
            const b = this.bytesSync(options);
            try { return new textDecoderCtor("utf-8", { fatal: true }).decode(b); }
            catch (e) { throw new S3Error("VAEL_S3_INVALID_UTF8", "object body is not valid UTF-8"); }
        }
        json(options) {
            return this.text(options).then((t) => {
                try { return jsonParse(t); } catch (e) { throw new S3Error("VAEL_S3_INVALID_JSON", "object body is not valid JSON: " + e.message); }
            });
        }
        jsonSync(options) {
            const t = this.textSync(options);
            try { return jsonParse(t); } catch (e) { throw new S3Error("VAEL_S3_INVALID_JSON", "object body is not valid JSON: " + e.message); }
        }
        arrayBuffer(options) { return this.bytes(options).then((b) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength)); }
        arrayBufferSync(options) { const b = this.bytesSync(options); return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength); }

        stream(options) {
            const rec = fileRec(this);
            const opts = normalizeCallOptions(options, READ_KEYS, "stream options");
            if (!readableStreamCtor) throw new S3Error("VAEL_S3_INVALID_OPTION", "ReadableStream is not available in this runtime");
            if (this.#isEmptyRange()) {
                // Validate options/signal/preconditions first; with
                // preconditions, HEAD-check before closing as empty.
                this.#emptyArgs(opts);
                const selfFile = this;
                let emptyChecked = false;
                return new readableStreamCtor({
                    pull(controller) {
                        if (!emptyChecked) {
                            emptyChecked = true;
                            return selfFile.#validateEmptyAsync(opts).then(() => {
                                controller.close();
                            }, (err) => { controller.error(err); });
                        }
                        controller.close();
                        return undefined;
                    },
                    cancel() {},
                });
            }
            const args = this.#readArgs(opts);
            const clientRec = rec.rec;
            const signal = opts.signal;
            let handleId = null;
            let opened = false;
            let finished = false;
            let cancelRequested = false;
            // Generate the open's cancel token id up front so an abort
            // during a pending stream_open cancels the native open too.
            let openCancelId = null;
            if (signal !== undefined && signal !== null) {
                cancelCounter += 1;
                openCancelId = "vael-s3-" + cancelCounter;
            }
            const closeHandle = () => {
                if (handleId !== null && hostStreamClose) {
                    const h = handleId;
                    handleId = null;
                    try { hostStreamClose(h); } catch (e) { /* already gone */ }
                }
            };
            const onAbort = () => {
                cancelRequested = true;
                if (openCancelId !== null && hostCancelOp) {
                    try { hostCancelOp(openCancelId); } catch (e) { /* token registry may be gone */ }
                }
                closeHandle();
            };
            if (signal && typeof signal.addEventListener === "function") {
                try { signal.addEventListener("abort", onAbort, { once: true }); } catch (e) { /* ignore */ }
            }
            const detach = () => {
                if (signal && typeof signal.removeEventListener === "function") {
                    try { signal.removeEventListener("abort", onAbort); } catch (e) { /* ignore */ }
                }
            };
            const openStream = () => {
                // Resolve (possibly refreshing) credentials, then ask the
                // host for a native reader handle. The object body is
                // never buffered whole and is not under maxReadBytes.
                return resolveCredsAsync(clientRec).then((config) => {
                    const hostArgs = argsForHost(args, openCancelId !== null ? openCancelId : undefined);
                    return makePromise.resolve(hostStreamOpen(jsonStringify(config), jsonStringify(hostArgs)))
                        .then((text) => unwrap(text));
                });
            };
            return new readableStreamCtor({
                pull(controller) {
                    if (finished) { controller.close(); return undefined; }
                    if (cancelRequested) {
                        finished = true;
                        detach();
                        controller.error(new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal"));
                        return undefined;
                    }
                    const step = () => {
                        if (cancelRequested) {
                            finished = true;
                            detach();
                            controller.error(new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal"));
                            return undefined;
                        }
                        if (!opened) {
                            opened = true;
                            return openStream().then((v) => {
                                handleId = v.handle;
                                if (cancelRequested) {
                                    closeHandle();
                                    finished = true;
                                    detach();
                                    controller.error(new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal"));
                                    return undefined;
                                }
                                return step();
                            }, (err) => {
                                finished = true;
                                detach();
                                controller.error(err);
                            });
                        }
                        return makePromise.resolve(hostStreamRead(handleId, 262144))
                            .then((text) => unwrap(text))
                            .then((v) => {
                                if (cancelRequested) {
                                    closeHandle();
                                    finished = true;
                                    detach();
                                    controller.error(new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal"));
                                    return undefined;
                                }
                                if (v.done) {
                                    finished = true;
                                    closeHandle();
                                    detach();
                                    controller.close();
                                    return undefined;
                                }
                                const bytes = base64ToBytes(v.dataBase64);
                                if (bytes.length > 0) controller.enqueue(bytes);
                                return undefined;
                            }, (err) => {
                                finished = true;
                                closeHandle();
                                detach();
                                controller.error(err);
                            });
                    };
                    return step();
                },
                cancel() {
                    // Drop the native reader immediately.
                    cancelRequested = true;
                    finished = true;
                    detach();
                    closeHandle();
                },
            });
        }

        write(data, options) {
            const rec = fileRec(this);
            if (arguments.length < 1) throw new makeTypeError("write requires data");
            const opts = normalizeCallOptions(options, WRITE_KEYS, "write options");
            const bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            if (rec.type !== undefined && opts.type === undefined) opts.type = rec.type;
            const build = (bytes) => {
                const args = buildWriteArgs(opts);
                args.bucket = bucket;
                args.key = rec.key;
                args.dataBase64 = bytesToBase64(bytes);
                return callAsync(rec.rec, "putBytes", args).then((v) => writeResultFromValue(v, rec.key, bucket));
            };
            if (isStreamLike(data)) {
                // Pipe chunks incrementally into the multipart writer
                // with bounded backpressure: each writer.write() is
                // awaited (flushing full parts) before reading more, so
                // the whole stream is never collected into memory.
                const writer = this.writer(opts);
                const reader = data.getReader();
                const signal = opts.signal;
                let failed = false;
                // Race each read against abort and cancel the reader on
                // abort, so a producer whose pull() never resolves (a
                // stalled read) still rejects promptly instead of hanging
                // past writer cleanup.
                let onAbort = null;
                let abortPromise = null;
                if (signal && typeof signal.addEventListener === "function") {
                    let rejectAbort = null;
                    abortPromise = new makePromise((_resolve, reject) => { rejectAbort = reject; });
                    // Racing attaches handlers per read; this keeps a
                    // rejection that lands while writer.write() is in
                    // flight from surfacing as unhandled.
                    abortPromise.catch(() => undefined);
                    onAbort = () => {
                        const err = new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
                        // Reject the race before cancelling: cancel()
                        // resolves a pending read() as done, which would
                        // otherwise win the race and mask the abort.
                        rejectAbort(err);
                        try {
                            const c = reader.cancel(err);
                            if (c && typeof c.catch === "function") c.catch(() => undefined);
                        } catch (e) { /* already gone */ }
                    };
                    try { signal.addEventListener("abort", onAbort, { once: true }); } catch (e) { onAbort = null; abortPromise = null; }
                }
                const run = (async () => {
                    for (;;) {
                        if (signal && signal.aborted === true) {
                            throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
                        }
                        const step = abortPromise !== null
                            ? await makePromise.race([reader.read(), abortPromise])
                            : await reader.read();
                        if (signal && signal.aborted === true) {
                            throw new S3Error("VAEL_S3_ABORTED", "operation aborted via AbortSignal");
                        }
                        if (step.done) break;
                        await writer.write(toBytes(step.value, "stream chunk"));
                    }
                    return writer.end();
                })();
                return run.catch(async (err) => {
                    failed = true;
                    try { await writer.abort(); } catch (e) { /* abort is best-effort */ }
                    throw err;
                }).then((v) => v, (err) => { throw err; }).finally(() => {
                    if (onAbort !== null && signal && typeof signal.removeEventListener === "function") {
                        try { signal.removeEventListener("abort", onAbort); } catch (e) { /* already gone */ }
                    }
                    if (failed) {
                        try {
                            const c = reader.cancel();
                            if (c && typeof c.catch === "function") c.catch(() => undefined);
                        } catch (e) { /* already gone */ }
                    }
                    try { reader.releaseLock(); } catch (e) { /* already gone */ }
                });
            }
            if (data && typeof data === "object" && typeof data.arrayBuffer === "function") {
                return dataToBytes(data, "write data").then(build);
            }
            return build(toBytes(data, "write data"));
        }
        writeSync(data, options) {
            const rec = fileRec(this);
            if (arguments.length < 1) throw new makeTypeError("writeSync requires data");
            const opts = normalizeCallOptions(options, WRITE_KEYS, "write options");
            const bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            if (rec.type !== undefined && opts.type === undefined) opts.type = rec.type;
            const args = buildWriteArgs(opts);
            args.bucket = bucket;
            args.key = rec.key;
            args.dataBase64 = bytesToBase64(toBytes(data, "write data"));
            return writeResultFromValue(callSync(rec.rec, "putBytes", args), rec.key, bucket);
        }
        writer(options) {
            const rec = fileRec(this);
            const opts = normalizeCallOptions(options, WRITE_KEYS.concat(["abortOnDispose"]), "writer options");
            const bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            if (rec.type !== undefined && opts.type === undefined) opts.type = rec.type;
            return makeWriter(rec, bucket, opts);
        }
        delete(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "delete options");
            return callAsync(fileRec(this).rec, "delete", this.#callArgs(opts)).then(() => undefined);
        }
        deleteSync(options) {
            const opts = normalizeCallOptions(options, CALL_KEYS, "delete options");
            callSync(fileRec(this).rec, "delete", this.#callArgs(opts));
            return undefined;
        }
        copyTo(dest, options) { return this.#copy(dest, options, false); }
        copyToSync(dest, options) { return this.#copy(dest, options, true); }
        #copy(dest, options, sync) {
            const rec = fileRec(this);
            let destBucket;
            let destKey;
            if (typeof dest === "string") destKey = dest;
            else if (isPlainObject(dest)) {
                const dk = ownValue(dest, "key", "copyTo dest");
                if (typeof dk !== "string") throw new makeTypeError("copyTo dest must be a string key or {bucket, key} object");
                destKey = dk;
                destBucket = ownValue(dest, "bucket", "copyTo dest");
            } else throw new makeTypeError("copyTo dest must be a string key or {bucket, key} object");
            const opts = normalizeCallOptions(options, CALL_KEYS.concat(["sourceVersionId", "sourceIfMatch", "metadataDirective", "metadata", "type", "storageClass", "acl"]), "copyTo options");
            checkSignal(opts, "options");
            const args = objectCreate(null);
            args.sourceBucket = bucketOf(rec.rec, rec.bucket !== undefined ? { bucket: rec.bucket } : undefined);
            args.sourceKey = rec.key;
            const copySrcVersion = opts.sourceVersionId !== undefined ? opts.sourceVersionId : opts.versionId;
            if (copySrcVersion !== undefined) args.sourceVersionId = checkVersionId(copySrcVersion, "options.sourceVersionId");
            if (opts.sourceIfMatch !== undefined) { checkNoControl(opts.sourceIfMatch, "options.sourceIfMatch"); args.sourceIfMatch = opts.sourceIfMatch; }
            const copyRp = optString(opts, "requestPayer", "options");
            if (copyRp !== undefined) { if (copyRp !== "requester") throw new makeRangeError("requestPayer must be \"requester\""); args.requestPayer = copyRp; }
            attachSignal(args, opts);
            args.bucket = destBucket !== undefined ? destBucket : args.sourceBucket;
            args.destKey = destKey;
            if (opts.metadataDirective !== undefined) args.metadataDirective = optString(opts, "metadataDirective", "options");
            const meta = validateMetadata(opts.metadata, "options");
            if (meta !== undefined) args.metadata = meta;
            const t = optString(opts, "type", "options"); if (t !== undefined) args.type = t;
            const sc = optString(opts, "storageClass", "options"); if (sc !== undefined) { checkNoControl(sc, "options.storageClass"); args.storageClass = sc; }
            const acl = optString(opts, "acl", "options"); if (acl !== undefined) { checkNoControl(acl, "options.acl"); args.acl = acl; }
            const finish = (v) => {
                const out = objectCreate(null);
                out.etag = v.etag;
                if (v.lastModifiedMs != null) out.lastModified = new Date(v.lastModifiedMs);
                if (v.versionId != null) out.versionId = v.versionId;
                return freeze(out);
            };
            if (sync) return finish(callSync(rec.rec, "copyObject", args));
            return makePromise.resolve(callAsync(rec.rec, "copyObject", args)).then(finish);
        }
        presign(options) {
            const rec = fileRec(this);
            const opts = normalizeCallOptions(options, ["bucket", "method", "expiresIn", "type", "contentDisposition", "acl", "responseContentType", "responseContentDisposition", "versionId", "query"], "presign options");
            const args = objectCreate(null);
            args.bucket = bucketOf(rec.rec, opts.bucket !== undefined ? { bucket: opts.bucket } : (rec.bucket !== undefined ? { bucket: rec.bucket } : undefined));
            args.key = rec.key;
            const method = optString(opts, "method", "options");
            if (method !== undefined) args.method = method;
            const exp = optInt(opts, "expiresIn", "options", 1, 604800);
            if (exp !== undefined) args.expiresIn = exp;
            const t = optString(opts, "type", "options"); if (t !== undefined) args.type = t;
            const cd = optString(opts, "contentDisposition", "options");
            if (cd !== undefined) args.responseContentDisposition = cd;
            const acl = optString(opts, "acl", "options"); if (acl !== undefined) { checkNoControl(acl, "options.acl"); args.acl = acl; }
            const rct = optString(opts, "responseContentType", "options"); if (rct !== undefined) args.responseContentType = rct;
            const rcd = optString(opts, "responseContentDisposition", "options"); if (rcd !== undefined) args.responseContentDisposition = rcd;
            const vid = checkVersionId(optString(opts, "versionId", "options"), "options.versionId"); if (vid !== undefined) args.versionId = vid;
            if (opts.query !== undefined) {
                if (!isPlainObject(opts.query)) throw new makeTypeError("presign query must be a plain object");
                const q = objectCreate(null);
                for (const k of objectKeys(opts.query)) {
                    const v = ownValue(opts.query, k, "presign query");
                    if (typeof v !== "string") throw new makeTypeError("presign query values must be strings");
                    checkNoControl(v, "presign query value");
                    q[k] = v;
                }
                args.query = q;
            }
            return callSync(rec.rec, "presign", args).url;
        }
    }
    freeze(S3File.prototype);
    freeze(S3File);

    function makeWriter(fileRecValue, bucket, opts) {
        const writer = new S3MultipartWriter(WRITER_CTOR);
        weakMapSet(WRITERS, writer, {
            token: WRITER_TOKEN,
            rec: fileRecValue.rec,
            bucket,
            key: fileRecValue.key,
            opts,
            buffer: [],
            bufferedBytes: 0,
            queuedBytes: 0,
            abortPromise: null,
            uploadId: undefined,
            parts: [],
            bytesWritten: 0,
            ended: false,
            aborted: false,
            abortOnDispose: opts.abortOnDispose !== false,
            queue: makePromise.resolve(),
            initPromise: null,
            signal: opts.signal,
            onAbort: null,
        });
        // An idle writer still reacts to its AbortSignal: abort (and
        // server-side cleanup) without waiting for the next write.
        if (opts.signal && typeof opts.signal.addEventListener === "function") {
            const recRef = weakMapGet(WRITERS, writer);
            recRef.onAbort = () => {
                writerAbortInternal(recRef).then(() => undefined, () => undefined);
            };
            try { opts.signal.addEventListener("abort", recRef.onAbort, { once: true }); } catch (e) { recRef.onAbort = null; }
        }
        return writer;
    }

    function writerDetachSignal(rec) {
        if (rec.onAbort && rec.signal && typeof rec.signal.removeEventListener === "function") {
            try { rec.signal.removeEventListener("abort", rec.onAbort); } catch (e) { /* ignore */ }
        }
        rec.onAbort = null;
    }

    function writerRec(self) {
        const rec = weakMapGet(WRITERS, self);
        if (!rec || rec.token !== WRITER_TOKEN) throw new makeTypeError("S3MultipartWriter method called on incompatible receiver");
        return rec;
    }

    function writerPartSize(rec) {
        if (rec.opts.partSize !== undefined) return rec.opts.partSize;
        if (rec.rec.config.partSize !== undefined) return rec.rec.config.partSize;
        return DEFAULT_PART_SIZE;
    }

    function writerQueueSize(rec) {
        if (rec.opts.queueSize !== undefined) return rec.opts.queueSize;
        if (rec.rec.config.queueSize !== undefined) return rec.rec.config.queueSize;
        return 1;
    }

    // Ceiling on bytes submitted but not yet uploaded as a finished part:
    // buffered remainder plus parts queued/in-flight. Bounded write()
    // submissions must stay within this, so firing writes without
    // awaiting them cannot accumulate unbounded memory.
    function writerMaxPendingBytes(rec) {
        return writerPartSize(rec) * mathMax(2, writerQueueSize(rec));
    }

    function writerQueuedDecrement(rec, n) {
        rec.queuedBytes -= n;
        if (rec.queuedBytes < 0) rec.queuedBytes = 0;
    }

    function writerUploadBuffer(rec, sync) {
        const args = objectCreate(null);
        args.bucket = rec.bucket;
        args.key = rec.key;
        const writeArgs = buildWriteArgs(rec.opts);
        for (const k of objectKeys(writeArgs)) args[k] = writeArgs[k];
        attachSignal(args, rec.opts);
        if (rec.aborted) {
            throw new S3Error("VAEL_S3_CLOSED", "S3MultipartWriter is closed");
        }
        if (rec.uploadId === undefined) {
            const created = sync ? callSync(rec.rec, "createMultipart", args) : null;
            if (sync) {
                rec.uploadId = created.uploadId;
                return writerUploadPart(rec, sync);
            }
            if (rec.initPromise === null) {
                rec.initPromise = callAsync(rec.rec, "createMultipart", args).then((v) => {
                    rec.uploadId = v.uploadId;
                    return v.uploadId;
                });
            }
            const initPromise = rec.initPromise;
            return initPromise.then(() => {
                // Abort/dispose may have run while initiation was in
                // flight: never upload a part for an aborted writer.
                // writerAbortInternal (queued behind this task) issues
                // the AbortMultipartUpload for the late upload id.
                if (rec.aborted) {
                    throw new S3Error("VAEL_S3_CLOSED", "S3MultipartWriter is closed");
                }
                return writerUploadPart(rec, false);
            });
        }
        return writerUploadPart(rec, sync);
    }

    function writerUploadPart(rec, sync) {
        const chunk = rec.buffer;
        const bytes = new uint8(rec.bufferedBytes);
        // buffer is an array of Uint8Array chunks
        let offset = 0;
        for (const piece of chunk) { bytes.set(piece, offset); offset += piece.length; }
        rec.buffer = [];
        rec.bufferedBytes = 0;
        const args = objectCreate(null);
        args.bucket = rec.bucket;
        args.key = rec.key;
        args.uploadId = rec.uploadId;
        args.partNumber = rec.parts.length + 1;
        args.dataBase64 = bytesToBase64(bytes);
        if (rec.opts.checksumAlgorithm !== undefined) args.checksumAlgorithm = rec.opts.checksumAlgorithm;
        if (rec.opts.requestPayer !== undefined) args.requestPayer = rec.opts.requestPayer;
        attachSignal(args, rec.opts);
        const done = (v) => { rec.parts.push(freeze({ partNumber: args.partNumber, etag: v.etag })); };
        const byteLen = bytes.length;
        if (sync) { done(callSync(rec.rec, "uploadPart", args)); writerQueuedDecrement(rec, byteLen); return undefined; }
        return callAsync(rec.rec, "uploadPart", args).then(done).then(
            () => { writerQueuedDecrement(rec, byteLen); },
            (err) => { writerQueuedDecrement(rec, byteLen); throw err; },
        );
    }

    function writerAssertOpen(rec) {
        if (rec.ended || rec.aborted) throw new S3Error("VAEL_S3_CLOSED", "S3MultipartWriter is closed");
    }

    function writerDrain(rec, sync, force) {
        const partSize = writerPartSize(rec);
        if (sync) {
            while (rec.bufferedBytes >= partSize || (force && rec.bufferedBytes > 0)) {
                if (rec.bufferedBytes > partSize) {
                    // split oversized buffer into one part and keep the rest
                    let remaining = partSize;
                    let taken = 0;
                    const head = [];
                    while (rec.buffer.length > 0 && remaining > 0) {
                        const piece = rec.buffer[0];
                        if (piece.length <= remaining) {
                            head.push(piece); remaining -= piece.length; taken += piece.length;
                            rec.buffer.shift();
                        } else {
                            head.push(piece.slice(0, remaining));
                            rec.buffer[0] = piece.slice(remaining);
                            taken += remaining;
                            remaining = 0;
                        }
                    }
                    const savedBuffer = rec.buffer;
                    const savedBytes = rec.bufferedBytes;
                    rec.buffer = head;
                    rec.bufferedBytes = taken;
                    writerUploadBuffer(rec, true);
                    rec.buffer = savedBuffer;
                    rec.bufferedBytes = savedBytes - taken;
                } else {
                    writerUploadBuffer(rec, true);
                }
            }
            return undefined;
        }
        const step = () => {
            if (rec.aborted) {
                throw new S3Error("VAEL_S3_CLOSED", "S3MultipartWriter is closed");
            }
            if ((rec.bufferedBytes >= partSize || (force && rec.bufferedBytes > 0)) && rec.bufferedBytes > 0) {
                if (rec.bufferedBytes > partSize) {
                    let remaining = partSize;
                    let taken = 0;
                    const head = [];
                    while (rec.buffer.length > 0 && remaining > 0) {
                        const piece = rec.buffer[0];
                        if (piece.length <= remaining) {
                            head.push(piece); remaining -= piece.length; taken += piece.length;
                            rec.buffer.shift();
                        } else {
                            head.push(piece.slice(0, remaining));
                            rec.buffer[0] = piece.slice(remaining);
                            taken += remaining;
                            remaining = 0;
                        }
                    }
                    const savedBuffer = rec.buffer;
                    const savedBytes = rec.bufferedBytes;
                    rec.buffer = head;
                    rec.bufferedBytes = taken;
                    return writerUploadBuffer(rec, false).then(() => {
                        rec.buffer = savedBuffer;
                        rec.bufferedBytes = savedBytes - taken;
                        return step();
                    });
                }
                return writerUploadBuffer(rec, false).then(step);
            }
            return undefined;
        };
        return step();
    }

    function writerEnqueue(rec, task) {
        const result = rec.queue.then(task, task);
        rec.queue = result.then(() => undefined, () => undefined);
        return result;
    }

    function writerGuarded(rec, result) {
        return makePromise.resolve(result).then((v) => v, (err) => {
            // Best-effort abort cleanup; never mask the original error.
            return writerAbortInternal(rec).then(() => { throw err; }, () => { throw err; });
        });
    }

    class S3MultipartWriter {
        constructor(token) {
            if (token !== WRITER_CTOR) throw new makeTypeError("S3MultipartWriter is constructed via S3File.writer()");
        }
        get key() { return writerRec(this).key; }
        get bucket() { return writerRec(this).bucket; }
        get bytesWritten() { return writerRec(this).bytesWritten; }
        get partsUploaded() { return writerRec(this).parts.length; }

        write(chunk) {
            const rec = writerRec(this);
            writerAssertOpen(rec);
            const bytes = toBytes(chunk, "writer chunk");
            // Bound concurrent submissions BEFORE buffering/enqueuing:
            // queuedBytes tracks buffered + queued/in-flight chunk bytes
            // (decremented as each part finishes uploading, zeroed on
            // abort), so unawaited writes reject with VAEL_S3_LIMIT
            // instead of accumulating unbounded memory. The writer stays
            // usable for the admitted writes.
            if (rec.queuedBytes + bytes.length > writerMaxPendingBytes(rec)) {
                return makePromise.reject(new S3Error("VAEL_S3_LIMIT", "S3MultipartWriter pending bytes exceed queue limit; await writes or flush"));
            }
            rec.queuedBytes += bytes.length;
            rec.bytesWritten += bytes.length;
            rec.buffer.push(bytes);
            rec.bufferedBytes += bytes.length;
            // Flush parts incrementally as buffered bytes reach partSize,
            // serialized on the writer queue (never whole-upload buffering).
            const result = writerEnqueue(rec, () => writerDrain(rec, false, false));
            return writerGuarded(rec, result).then(() => undefined);
        }
        flush() {
            const rec = writerRec(this);
            writerAssertOpen(rec);
            if (rec.bufferedBytes === 0) return makePromise.resolve();
            const result = writerEnqueue(rec, () => writerDrain(rec, false, true));
            return writerGuarded(rec, result).then(() => undefined);
        }
        end() {
            const rec = writerRec(this);
            writerAssertOpen(rec);
            const finish = () => {
                writerAssertOpen(rec);
                if (rec.uploadId === undefined && rec.parts.length === 0) {
                    // Single PUT through the buffered bytes.
                    const bytes = new uint8(rec.bufferedBytes);
                    let offset = 0;
                    for (const piece of rec.buffer) { bytes.set(piece, offset); offset += piece.length; }
                    rec.buffer = [];
                    rec.bufferedBytes = 0;
                    const args = buildWriteArgs(rec.opts);
                    args.bucket = rec.bucket;
                    args.key = rec.key;
                    args.dataBase64 = bytesToBase64(bytes);
                    const byteLen = bytes.length;
                    return callAsync(rec.rec, "putBytes", args).then((v) => {
                        writerQueuedDecrement(rec, byteLen);
                        rec.ended = true;
                        writerDetachSignal(rec);
                        return writeResultFromValue(v, rec.key, rec.bucket);
                    }, (err) => { writerQueuedDecrement(rec, byteLen); throw err; });
                }
                return makePromise.resolve(writerDrain(rec, false, true)).then(() => {
                    const args = objectCreate(null);
                    args.bucket = rec.bucket;
                    args.key = rec.key;
                    args.uploadId = rec.uploadId;
                    args.parts = rec.parts;
                    args.size = rec.bytesWritten;
                    // Forward write preconditions to completion so a
                    // conditional multipart write stays conditional.
                    if (rec.opts.ifMatch !== undefined) args.ifMatch = rec.opts.ifMatch;
                    if (rec.opts.ifNoneMatch !== undefined) args.ifNoneMatch = rec.opts.ifNoneMatch;
                    if (rec.opts.requestPayer !== undefined) args.requestPayer = rec.opts.requestPayer;
                    attachSignal(args, rec.opts);
                    return callAsync(rec.rec, "completeMultipart", args).then((v) => {
                        // Only now (completion succeeded) is the writer ended;
                        // until here it remains abortable so failures clean up.
                        rec.ended = true;
                        writerDetachSignal(rec);
                        return writeResultFromValue(v, rec.key, rec.bucket);
                    });
                });
            };
            const result = writerEnqueue(rec, finish);
            return writerGuarded(rec, result);
        }
        abort() {
            const rec = writerRec(this);
            return writerAbortInternal(rec);
        }
        [symbolAsyncDispose]() {
            const rec = writerRec(this);
            if (rec.ended) return makePromise.resolve();
            // An abort already in flight (explicit, signal-triggered, or
            // failure cleanup) must be awaited here too, even when
            // abortOnDispose is false: disposal must not report done
            // while remote cleanup is still running.
            if (rec.abortPromise !== null) return rec.abortPromise;
            if (!rec.abortOnDispose) return makePromise.resolve();
            return writerAbortInternal(rec);
        }
    }
    freeze(S3MultipartWriter.prototype);
    freeze(S3MultipartWriter);

    function writerAbortInternal(rec) {
        if (rec.ended) return makePromise.resolve();
        // Idempotent shared cleanup: the first abort (explicit, signal,
        // or failure cleanup) queues remote AbortMultipartUpload behind
        // pending work; every repeated abort()/asyncDispose awaits that
        // same promise, so no caller reports completion early while
        // cleanup (or a late initiation) is still in flight.
        if (rec.abortPromise !== null) return rec.abortPromise;
        rec.aborted = true;
        rec.queuedBytes = 0;
        writerDetachSignal(rec);
        const cleanup = () => {
            if (rec.ended) return undefined;
            // If initiation is still in flight, wait for it, then abort
            // the late upload id under its own short cleanup deadline.
            const afterInit = rec.initPromise !== null
                ? rec.initPromise.then(() => undefined, () => undefined)
                : makePromise.resolve();
            return afterInit.then(() => {
                if (rec.ended || rec.uploadId === undefined) return undefined;
                const args = objectCreate(null);
                args.bucket = rec.bucket;
                args.key = rec.key;
                args.uploadId = rec.uploadId;
                args.cleanup = true;
                if (rec.opts.requestPayer !== undefined) args.requestPayer = rec.opts.requestPayer;
                return callAsync(rec.rec, "abortMultipart", args).then(() => undefined);
            });
        };
        // Serialize against queued writes/initiation: this runs after
        // any in-flight task settles, so no upload can be orphaned.
        rec.abortPromise = writerEnqueue(rec, cleanup);
        return rec.abortPromise;
    }

    const namespace = objectCreate(null);
    namespace.S3Client = S3Client;
    namespace.S3File = S3File;
    namespace.S3MultipartWriter = S3MultipartWriter;
    namespace.S3Error = S3Error;
    namespace.DEFAULT_MULTIPART_THRESHOLD_BYTES = DEFAULT_THRESHOLD;
    namespace.DEFAULT_PART_SIZE_BYTES = DEFAULT_PART_SIZE;
    namespace.MAX_PART_COUNT = 10000;
    namespace.DEFAULT_MAX_READ_BYTES = DEFAULT_MAX_READ;
    namespace.DEFAULT_MAX_KEYS = 1000;
    freeze(namespace);
    return namespace;
}
