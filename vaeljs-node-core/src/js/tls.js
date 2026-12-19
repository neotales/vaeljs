    // -------------------------------------------------------------------------
    // node:tls
    // -------------------------------------------------------------------------
    let tlsMod = null;
    const tlsHttp1Only = Symbol();
    // Private brand for genuine TLSSocket instances. Public mutable flags like
    // `socket.encrypted` can be forged, so protocol checks use this WeakSet
    // with captured intrinsic methods, so mutating `WeakSet.prototype.has` or
    // `.add` cannot forge TLS socket identity.
    const tlsSocketInstances = new WeakSet();
    const tlsBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
    // M3/R4: array appends must never consult mutable
    // `Array.prototype.push`: even the boot-captured intrinsic performs
    // `[[Set]]` on the target index, so an `Array.prototype[0]`
    // setter/getter could intercept the write (and a later read) and
    // bypass `checkServerIdentity`. `defineDataProp` installs an own
    // data property directly, consulting no prototype setter/getter.
    function tlsPush(arr, value) {
        defineDataProp(arr, arr.length, value);
    }
    // Boot-captured `Map.prototype.forEach` (via the boot protos bag):
    // iterating a Map through `Map.prototype[Symbol.iterator]` (or an
    // array iterator) would consult tamperable intrinsics.
    const tlsMapForEach = tlsBootProtos && typeof tlsBootProtos.mapForEach === "function"
        ? tlsBootProtos.mapForEach
        : fnCallBind(Map.prototype.forEach);
    // Boot-captured `String.fromCharCode` (captured before guest code
    // runs in the outer factory), never the live `String.fromCharCode`.
    const tlsStringFromCharCode = typeof stringFromCharCode === "function"
        ? stringFromCharCode
        : String.fromCharCode;
    // Species-free fire-and-forget promise reactions for host promises:
    // `bootPromiseThen` goes through `Promise.prototype.then`, which
    // consults `promise.constructor[Symbol.species]`. The native attach
    // op creates a base-%Promise% derived promise without reading the
    // species, and marks it handled - matching every call site here,
    // which ignores the derived promise and handles rejection through
    // its own `onRejected` callback. Falls back to the boot-captured
    // intrinsic only when no native op is exposed (non-genuine
    // thenables from foreign hosts).
    function tlsAttachPromise(promise, onFulfilled, onRejected) {
        if (typeof host.utilAttachPromiseReaction === "function") {
            try {
                if (host.utilAttachPromiseReaction(promise, onFulfilled, onRejected)) return;
            } catch { /* fall through to the intrinsic below */ }
        }
        bootPromiseThen(promise, onFulfilled, onRejected);
    }
    const tlsWeakSetAdd = fnCallBind(
        tlsBootProtos && typeof tlsBootProtos.weakSetAdd === "function"
            ? tlsBootProtos.weakSetAdd
            : WeakSet.prototype.add,
    );
    const tlsWeakSetHas = fnCallBind(
        tlsBootProtos && typeof tlsBootProtos.weakSetHas === "function"
            ? tlsBootProtos.weakSetHas
            : WeakSet.prototype.has,
    );
    // R5-M2: boot-captured Map/Set intrinsics. Live `.set`/`.add`/`.delete`
    // on Map/Set consults the mutable prototype, so a poisoned
    // `Map.prototype.set` could intercept SNI registration (and a
    // poisoned `Set.prototype.add/delete` server connection tracking).
    const tlsMapSet = tlsBootProtos && typeof tlsBootProtos.mapSetIntrinsic === "function"
        ? tlsBootProtos.mapSetIntrinsic
        : fnCallBind(Map.prototype.set);
    const tlsSetAdd = tlsBootProtos && typeof tlsBootProtos.setAddIntrinsic === "function"
        ? tlsBootProtos.setAddIntrinsic
        : fnCallBind(Set.prototype.add);
    const tlsSetDelete = tlsBootProtos && typeof tlsBootProtos.setDeleteIntrinsic === "function"
        ? tlsBootProtos.setDeleteIntrinsic
        : fnCallBind(Set.prototype.delete);
    const tlsSetSizeGet = tlsBootProtos && typeof tlsBootProtos.setSizeGet === "function"
        ? tlsBootProtos.setSizeGet
        : null;
    function tlsSetSize(set) {
        if (tlsSetSizeGet) {
            try { return tlsSetSizeGet(set); } catch { /* fall through */ }
        }
        return set.size;
    }
    function tlsSetSnapshot(set) {
        const out = [];
        if (tlsBootProtos && typeof tlsBootProtos.setValuesIntrinsic === "function"
            && typeof tlsBootProtos.setIterProtoNext === "function") {
            const iter = tlsBootProtos.setValuesIntrinsic(set);
            for (;;) {
                const step = tlsBootProtos.setIterProtoNext(iter);
                if (step.done) break;
                tlsPush(out, step.value);
            }
            return out;
        }
        for (const value of set) tlsPush(out, value);
        return out;
    }
    // R5-M1: null-prototype option bags. Every field is installed with
    // `defineDataProp` (own data property, no setter consultation), so a
    // polluted `Object.prototype` (data or accessor `rejectUnauthorized`,
    // `ca`, `key`, `passphrase`, `ticketKeys`, `host`, `port`, ...) can
    // neither bleed into nor intercept the bag.
    function tlsCopyOwnIntoNull(target, source) {
        if (!source || typeof source !== "object") return target;
        const keys = typeof objectKeys === "function" ? objectKeys(source) : Object.keys(source);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            defineDataProp(target, key, source[key]);
        }
        if (hasOwn(source, tlsHttp1Only)) defineDataProp(target, tlsHttp1Only, source[tlsHttp1Only]);
        return target;
    }
    function tlsNullCopy(source) {
        return tlsCopyOwnIntoNull(objectCreate(null), source);
    }
    // R5-M2: boot-captured Uint8Array. `new Uint8Array(plainArray)` walks
    // `Array.prototype[Symbol.iterator]`; an indexed copy loop consults
    // no iterator at all.
    const BootUint8Array = typeof makeUint8Array === "function" ? makeUint8Array : Uint8Array;
    function tlsBytesFromArray(arr) {
        const bytes = new BootUint8Array(arr.length);
        for (let i = 0; i < arr.length; i++) bytes[i] = arr[i];
        return bytes;
    }
    function tlsCapabilityBlocked() {
        try {
            if (typeof isBlockedNodeBuiltin === "function" && isBlockedNodeBuiltin("node:tls")) return true;
        } catch { /* fall through to other signals */ }
        try {
            if (typeof isBuiltinBlockedFn === "function" && isBuiltinBlockedFn("node:tls")) return true;
        } catch { /* fall through */ }
        try {
            if (typeof isBuiltinBlocked === "function" && isBuiltinBlocked("node:tls")) return true;
        } catch { /* fall through */ }
        const blocked = host.blockedBuiltins;
        if (blocked && typeof blocked.length === "number") {
            for (let i = 0; i < blocked.length; i++) {
                const entry = blocked[i];
                if (entry === "node:tls" || entry === "tls") return true;
            }
        }
        return false;
    }

    function isGenuineTlsSocket(socket) {
        return socket !== null && typeof socket === "object" && tlsWeakSetHas(tlsSocketInstances, socket);
    }

    // Private native-handle storage (NTLS-03): TLS socket/server ids live in
    // WeakMaps inside this closure, never as forgeable own properties and
    // never read from user-supplied options.
    const tlsSocketStateMap = new makeWeakMap();
    function getTlsSocketId(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        return weakMapGet(tlsSocketStateMap, obj) ?? null;
    }
    function setTlsSocketId(obj, id) {
        weakMapSet(tlsSocketStateMap, obj, id);
    }
    const tlsServerStateMap = new makeWeakMap();
    function getTlsServerId(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        return weakMapGet(tlsServerStateMap, obj) ?? null;
    }
    function setTlsServerId(obj, id) {
        weakMapSet(tlsServerStateMap, obj, id);
    }
    // Pending `tls.connect` dial cancel tokens (H2): allocated from the
    // shared net/tls high-bit namespace and stored privately per socket,
    // never as an (enumerable or forgeable) own property.
    const tlsConnectTokenMap = new makeWeakMap();
    function getTlsConnectToken(obj) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return null;
        return weakMapGet(tlsConnectTokenMap, obj) ?? null;
    }
    function setTlsConnectToken(obj, token) {
        weakMapSet(tlsConnectTokenMap, obj, token);
    }
    // Internal factory used by the accept paths of the TLS server and the
    // HTTP/2 1.1-fallback (wired through the lazy-group internal exports).
    let makeTlsSocketFromId = null;

    if (typeof host.netTcpConnect === "function" && netMod != null && !tlsCapabilityBlocked()) {
        // Preserve view boundaries. The Lite host rejects shared and detached
        // backing stores before copying; do not turn either into ordinary bytes.
        function tlsMaterial(value, limit = 0) {
            if (host.tlsAcceptsByteViews !== true) return value;
            const view = (item) => readViewSlice(item) ?? item;
            if (limit !== 0 && arrayIsArray(value) && value.length <= limit) {
                const out = [];
                for (let i = 0; i < value.length; i++) tlsPush(out, view(value[i]));
                return out;
            }
            return view(value);
        }
        const DEFAULT_CIPHERS =
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:"
            + "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256";
        const DEFAULT_ECDH_CURVE = "auto";
        const DEFAULT_MIN_VERSION = "TLSv1.2";
        const DEFAULT_MAX_VERSION = "TLSv1.3";

        function readTlsAuthorization(tlsId) {
            if (tlsId === null || typeof host.tlsGetAuthorized !== "function") {
                return { authorized: false, authorizationError: null };
            }
            const info = host.tlsGetAuthorized(tlsId);
            if (info && typeof info === "object") {
                return {
                    authorized: info.authorized === true,
                    authorizationError: typeof info.authorizationError === "string"
                        ? info.authorizationError
                        : null,
                };
            }
            return { authorized: info === true, authorizationError: null };
        }

        const TLS_CIPHERS_LIST = objectFreeze([
            "tls_aes_256_gcm_sha384",
            "tls_chacha20_poly1305_sha256",
            "tls_aes_128_gcm_sha256",
            "ecdhe-rsa-aes128-gcm-sha256",
            "ecdhe-ecdsa-aes128-gcm-sha256",
        ]);

        const rootCertificates = objectFreeze((() => {
            if (typeof host.tlsRootCertificates !== "function") return [];
            const src = host.tlsRootCertificates();
            const out = [];
            for (let i = 0; i < src.length; i++) defineDataProp(out, i, src[i]);
            return out;
        })());

        function getCiphersFn() {
            // `defineDataProp` copy loop: a live `.slice()` would consult
            // `Array.prototype.slice` and `Array[Symbol.species]`.
            const out = [];
            for (let i = 0; i < TLS_CIPHERS_LIST.length; i++) {
                defineDataProp(out, i, TLS_CIPHERS_LIST[i]);
            }
            return out;
        }

        // ---- SecureContext plumbing (NTLS-20/21) ----
        const secureContextParamsMap = new makeWeakMap();
        const secureContextBrand = new WeakSet();
        const tlsServerParamsMap = new makeWeakMap();
        // M6/REV-4/REV-5: SNI contexts and ticket key bytes live ONLY in
        // these module-private WeakMaps — never on public server objects.
        const tlsServerSniMap = new makeWeakMap();
        const tlsServerTicketKeysMap = new makeWeakMap();
        function tlsServerParamsOf(server) {
            return weakMapGet(tlsServerParamsMap, server) ?? objectCreate(null);
        }
        function tlsServerSniOf(server) {
            let m = weakMapGet(tlsServerSniMap, server);
            if (m === undefined) {
                m = new makeMap();
                weakMapSet(tlsServerSniMap, server, m);
            }
            return m;
        }
        function tlsServerTicketKeysOf(server) {
            return weakMapGet(tlsServerTicketKeysMap, server) ?? null;
        }
        function copyTicketBytes(bytes) {
            return new Uint8Array(uint8ViewSlice(bytes, 0, bytes.length));
        }
        function generateTicketKeys() {
            return new Uint8Array(cryptoMod.getRandomValues(new Uint8Array(48)));
        }
        const peerCertCacheMap = new makeWeakMap();

        function bytesToLatin1String(bytes) {
            let out = "";
            for (let i = 0; i < bytes.length; i++) out += tlsStringFromCharCode(bytes[i]);
            return out;
        }

        function pemMaterialToString(value) {
            if (typeof value === "string") return value;
            if (arrayIsArray(value)) return value.length ? pemMaterialToString(value[0]) : null;
            if (value && typeof value === "object") {
                const pem = ownOpt(value, "pem");
                if (pem !== undefined) return pemMaterialToString(pem);
                const bytes = readViewSlice(value);
                if (bytes) return bytesToLatin1String(bytes);
            }
            return null;
        }

        function base64Decode(text) {
            const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            // R5-M2: hand-filter with char codes — a RegExp replace would
            // consult poisonable `RegExp.prototype[Symbol.replace]`.
            const sourceText = typeof text === "string" ? text : stringCoerce(text);
            let clean = "";
            for (let ci = 0; ci < sourceText.length; ci++) {
                const code = bootStringCharCodeAt(sourceText, ci);
                const keep = (code >= 65 && code <= 90) || (code >= 97 && code <= 122)
                    || (code >= 48 && code <= 57) || code === 43 || code === 47 || code === 61;
                if (keep) clean += stringSlice(sourceText, ci, ci + 1);
            }
            const out = [];
            let buffer = 0;
            let bits = 0;
            for (let i = 0; i < clean.length; i++) {
                const ch = stringSlice(clean, i, i + 1);
                if (ch === "=") break;
                const value = stringIndexOf(alphabet, ch);
                if (value < 0) continue;
                buffer = (buffer << 6) | value;
                bits += 6;
                if (bits >= 8) {
                    bits -= 8;
                    tlsPush(out, (buffer >> bits) & 0xff);
                }
            }
            return tlsBytesFromArray(out);
        }

        function derReadTlv(buf, offset) {
            if (offset + 2 > buf.length) return null;
            const tag = buf[offset];
            let length = buf[offset + 1];
            let header = 2;
            if (length & 0x80) {
                const count = length & 0x7f;
                if (count === 0 || count > 4 || offset + 2 + count > buf.length) return null;
                length = 0;
                for (let i = 0; i < count; i++) length = (length << 8) | buf[offset + 2 + i];
                header = 2 + count;
            }
            const start = offset + header;
            const end = start + length;
            if (end > buf.length) return null;
            return { tag, start, end, next: end };
        }

        function derOidText(bytes) {
            if (!bytes.length) return "";
            let parts = [];
            let value = 0;
            for (let i = 0; i < bytes.length; i++) {
                value = (value << 7) | (bytes[i] & 0x7f);
                if ((bytes[i] & 0x80) === 0) {
                    tlsPush(parts, value);
                    value = 0;
                }
            }
            const first = parts[0];
            const out = [`${Math.floor(first / 40)}`, `${first % 40}`];
            for (let i = 1; i < parts.length; i++) tlsPush(out, `${parts[i]}`);
            let joined = out[0];
            for (let i = 1; i < out.length; i++) joined += "." + out[i];
            return joined;
        }

        function derInteger(bytes) {
            let value = 0;
            for (let i = 0; i < bytes.length; i++) value = value * 256 + bytes[i];
            return value;
        }


        function md5Bytes(input) {
            const K = [0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391];
            const S = [
                7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
                5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
                4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
                6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
            ];
            const bitLen = input.length * 8;
            const paddedLen = (((input.length + 8) >> 6) + 1) << 6;
            const padded = new Uint8Array(paddedLen);
            typedArraySet(padded, input);
            padded[input.length] = 0x80;
            const view = new DataView(padded.buffer);
            view.setUint32(paddedLen - 8, bitLen >>> 0, true);
            view.setUint32(paddedLen - 4, Math.floor(bitLen / 4294967296), true);
            let a0 = 0x67452301;
            let b0 = 0xefcdab89;
            let c0 = 0x98badcfe;
            let d0 = 0x10325476;
            const words = new Uint32Array(16);
            for (let block = 0; block < paddedLen; block += 64) {
                for (let i = 0; i < 16; i++) words[i] = view.getUint32(block + i * 4, true);
                let a = a0; let b = b0; let c = c0; let d = d0;
                for (let i = 0; i < 64; i++) {
                    let f; let g;
                    if (i < 16) { f = (b & c) | (~b & d); g = i; }
                    else if (i < 32) { f = (d & b) | (~d & c); g = (5 * i + 1) % 16; }
                    else if (i < 48) { f = b ^ c ^ d; g = (3 * i + 5) % 16; }
                    else { f = c ^ (b | ~d); g = (7 * i) % 16; }
                    const sum = (a + (f | 0) + K[i] + words[g]) | 0;
                    const rotated = (sum << S[i]) | (sum >>> (32 - S[i]));
                    a = d; d = c; c = b;
                    b = (b + rotated) | 0;
                }
                a0 = (a0 + a) | 0; b0 = (b0 + b) | 0; c0 = (c0 + c) | 0; d0 = (d0 + d) | 0;
            }
            const out = new Uint8Array(16);
            const outView = new DataView(out.buffer);
            outView.setUint32(0, a0 >>> 0, true);
            outView.setUint32(4, b0 >>> 0, true);
            outView.setUint32(8, c0 >>> 0, true);
            outView.setUint32(12, d0 >>> 0, true);
            return out;
        }

        function evpBytesToKey(passphrase, salt, keyLen, ivLen) {
            const passBytes = typeof passphrase === "string"
                ? Buffer.from(passphrase, "utf8")
                : passphrase;
            const chunks = [];
            let previous = new Uint8Array(0);
            let total = 0;
            while (total < keyLen + ivLen) {
                const joinedInput = new Uint8Array(previous.length + passBytes.length + salt.length);
                typedArraySet(joinedInput, previous, 0);
                typedArraySet(joinedInput, passBytes, previous.length);
                typedArraySet(joinedInput, salt, previous.length + passBytes.length);
                previous = md5Bytes(joinedInput);
                tlsPush(chunks, previous);
                total += previous.length;
            }
            const joined = new Uint8Array(total);
            let offset = 0;
            for (let i = 0; i < chunks.length; i++) {
                typedArraySet(joined, chunks[i], offset);
                offset += chunks[i].length;
            }
            return { key: uint8ViewSlice(joined, 0, keyLen), iv: uint8ViewSlice(joined, keyLen, keyLen + ivLen) };
        }

        // R5-M2: PEM parsing with plain charCode / indexOf / slice loops.
        // `String.prototype.match` with a RegExp consults poisonable
        // `RegExp.prototype[Symbol.match]`; these helpers consult none.
        function tlsIsHexCode(code) {
            return (code >= 48 && code <= 57) || (code >= 65 && code <= 70) || (code >= 97 && code <= 102);
        }
        function tlsParseDekInfo(text) {
            const marker = stringIndexOf(text, "DEK-Info:");
            if (marker < 0) return null;
            let i = marker + "DEK-Info:".length;
            while (i < text.length) {
                const code = bootStringCharCodeAt(text, i);
                if (code === 32 || code === 9 || code === 13 || code === 10 || code === 11 || code === 12) i++;
                else break;
            }
            const cipherStart = i;
            while (i < text.length && stringSlice(text, i, i + 1) !== ",") i++;
            if (i >= text.length) return null;
            const cipher = stringSlice(text, cipherStart, i);
            i++;
            const ivStart = i;
            while (i < text.length && tlsIsHexCode(bootStringCharCodeAt(text, i))) i++;
            if (i === ivStart) return null;
            return { cipher, ivHex: stringSlice(text, ivStart, i) };
        }
        function tlsParsePemBlock(text, expectedLabel) {
            const beginAt = stringIndexOf(text, "-----BEGIN ");
            if (beginAt < 0) return null;
            const labelStart = beginAt + "-----BEGIN ".length;
            const labelEnd = stringIndexOf(text, "-----", labelStart);
            if (labelEnd < 0) return null;
            const label = stringSlice(text, labelStart, labelEnd);
            if (expectedLabel !== null && label !== expectedLabel) return null;
            if (label.length === 0) return null;
            let pos = labelEnd + 5;
            if (stringSlice(text, pos, pos + 1) === "\r") pos++;
            if (stringSlice(text, pos, pos + 1) !== "\n") return null;
            pos++;
            const endMarker = "\n-----END " + label + "-----";
            const endAt = stringIndexOf(text, endMarker, pos);
            if (endAt < 0) return null;
            let bodyEnd = endAt;
            if (bodyEnd > pos && stringSlice(text, bodyEnd - 1, bodyEnd) === "\r") bodyEnd--;
            return { label, body: stringSlice(text, pos, bodyEnd) };
        }

        function decryptEncryptedPrivateKeyPem(pemText, passphrase) {
            const badDecrypt = (message) => makeNodeError(makeError, "ERR_OSSL_EVP_BAD_DECRYPT", message);
            if (passphrase === undefined || passphrase === null) {
                throw badDecrypt("Encrypted private key requires a passphrase");
            }
            const corrupted = () => badDecrypt("Failed to decrypt private key (wrong passphrase or unsupported format)");
            // M4: cap input size BEFORE any regex/base64 work.
            if (typeof pemText !== "string" || pemText.length > 1024 * 1024) {
                throw corrupted();
            }
            // Legacy PEM encryption headers.
            if (stringIndexOf(pemText, "Proc-Type: 4,ENCRYPTED") >= 0) {
                const dek = tlsParseDekInfo(pemText);
                const bodyMatch = tlsParsePemBlock(pemText, null);
                if (!dek || !bodyMatch) throw corrupted();
                const cipherName = stringTrim(stringToUpperCase(dek.cipher));
                const ivHex = stringTrim(dek.ivHex);
                // M4: even-length hex IV only (a 1-char IV used to throw an
                // uncaught TypeError from `match(/../g).map`).
                let ivHexOk = ivHex.length > 0 && ivHex.length % 2 === 0;
                for (let hi = 0; ivHexOk && hi < ivHex.length; hi++) {
                    if (!tlsIsHexCode(bootStringCharCodeAt(ivHex, hi))) ivHexOk = false;
                }
                if (!ivHexOk) {
                    throw corrupted();
                }
                const ivBytes = [];
                for (let i = 0; i < ivHex.length; i += 2) {
                    tlsPush(ivBytes, parseInt(stringSlice(ivHex, i, i + 2), 16));
                }
                const iv = tlsBytesFromArray(ivBytes);
                const algoMap = objectCreate(null);
                algoMap["AES-128-CBC"] = ["aes-128-cbc", 16];
                algoMap["AES-192-CBC"] = ["aes-192-cbc", 24];
                algoMap["AES-256-CBC"] = ["aes-256-cbc", 32];
                algoMap["DES-EDE3-CBC"] = ["des-ede3-cbc", 24];
                const entry = algoMap[cipherName];
                if (!entry) throw badDecrypt(`Unsupported encrypted key cipher: ${cipherName}`);
                const salt = uint8ViewSlice(iv, 0, 8);
                // DEK-Info carries the CBC IV directly; EVP_BytesToKey with
                // the IV's first 8 bytes as salt derives only the key.
                const { key } = evpBytesToKey(passphrase, salt, entry[1], 0);
                let b64data = bodyMatch.body;
                // Drop any PEM header lines above the blank separator.
                let blankAt = -1;
                for (let i = 0; i + 1 < b64data.length; i++) {
                    if (stringSlice(b64data, i, i + 1) === "\n"
                        && (stringSlice(b64data, i + 1, i + 2) === "\n"
                            || stringSlice(b64data, i + 1, i + 2) === "\r")) {
                        blankAt = i + 1;
                        break;
                    }
                }
                if (blankAt >= 0) {
                    const nl = stringIndexOf(b64data, "\n", blankAt);
                    if (nl >= 0) b64data = stringSlice(b64data, nl + 1);
                }
                const der = base64Decode(b64data);
                try {
                    const decipher = cryptoMod.createDecipheriv(entry[0], key, iv);
                    const plain = Buffer.concat([decipher.update(der), decipher.final()]);
                    return derToPem(stringTrim(bodyMatch.label), plain);
                } catch (legacyErr) {
                    throw corrupted();
                }
            }
            const match = tlsParsePemBlock(pemText, "ENCRYPTED PRIVATE KEY");
            if (!match) return pemText;
            const buf = base64Decode(match.body);
            try {
                const outer = derReadTlv(buf, 0);
                if (!outer || outer.tag !== 0x30) throw corrupted();
                const algId = derReadTlv(buf, outer.start);
                if (!algId || algId.tag !== 0x30) throw corrupted();
                const algOidTlv = derReadTlv(buf, algId.start);
                if (!algOidTlv || algOidTlv.tag !== 0x06) throw corrupted();
                const algOid = derOidText(uint8ViewSlice(buf, algOidTlv.start, algOidTlv.end));
                // M4: only PBES2 is supported; reject anything else loudly.
                if (algOid !== "1.2.840.113549.1.5.13") throw corrupted();
                const paramsSeq = derReadTlv(buf, algOidTlv.end);
                if (!paramsSeq || paramsSeq.tag !== 0x30) throw corrupted();
                const kdfId = derReadTlv(buf, paramsSeq.start);
                if (!kdfId || kdfId.tag !== 0x30) throw corrupted();
                const kdfOidTlv = derReadTlv(buf, kdfId.start);
                if (!kdfOidTlv || kdfOidTlv.tag !== 0x06) throw corrupted();
                const kdfOid = derOidText(uint8ViewSlice(buf, kdfOidTlv.start, kdfOidTlv.end));
                if (kdfOid !== "1.2.840.113549.1.5.12") throw corrupted();
                const kdfParams = derReadTlv(buf, kdfOidTlv.end);
                if (!kdfParams || kdfParams.tag !== 0x30) throw corrupted();
                const encId = derReadTlv(buf, kdfId.end);
                if (!encId || encId.tag !== 0x30) throw corrupted();
                const saltTlv = derReadTlv(buf, kdfParams.start);
                if (!saltTlv || saltTlv.tag !== 0x04) throw corrupted();
                const iterTlv = derReadTlv(buf, saltTlv.end);
                if (!iterTlv || iterTlv.tag !== 0x02) throw corrupted();
                const salt = uint8ViewSlice(buf, saltTlv.start, saltTlv.end);
                if (salt.length === 0 || salt.length > 64) throw corrupted();
                const iterations = derInteger(uint8ViewSlice(buf, iterTlv.start, iterTlv.end));
                // M4: cap PBKDF2 work before deriving anything.
                if (!(iterations >= 1 && iterations <= 1000000)) throw corrupted();
                let cursor = iterTlv.end;
                let keyLen = 32;
                const maybeKeyLen = derReadTlv(buf, cursor);
                if (maybeKeyLen && maybeKeyLen.tag === 0x02) {
                    keyLen = derInteger(uint8ViewSlice(buf, maybeKeyLen.start, maybeKeyLen.end));
                    cursor = maybeKeyLen.end;
                }
                // M4: key length, when present, must be an exact cipher key size.
                if (keyLen !== 16 && keyLen !== 24 && keyLen !== 32) throw corrupted();
                let prfDigest = "sha1";
                const prfId = derReadTlv(buf, cursor);
                if (prfId && prfId.tag === 0x30) {
                    const prfOidTlv = derReadTlv(buf, prfId.start);
                    if (!prfOidTlv || prfOidTlv.tag !== 0x06) throw corrupted();
                    const prfOid = derOidText(uint8ViewSlice(buf, prfOidTlv.start, prfOidTlv.end));
                    const digestByOid = objectCreate(null);
                    digestByOid["1.2.840.113549.2.7"] = "sha1";
                    digestByOid["1.2.840.113549.2.8"] = "sha224";
                    digestByOid["1.2.840.113549.2.9"] = "sha256";
                    digestByOid["1.2.840.113549.2.10"] = "sha384";
                    digestByOid["1.2.840.113549.2.11"] = "sha512";
                    // M4: unknown PRF OIDs are rejected, never defaulted.
                    if (!hasOwn(digestByOid, prfOid)) throw corrupted();
                    prfDigest = digestByOid[prfOid];
                }
                const encOidTlv = derReadTlv(buf, encId.start);
                if (!encOidTlv || encOidTlv.tag !== 0x06) throw corrupted();
                const encOid = derOidText(uint8ViewSlice(buf, encOidTlv.start, encOidTlv.end));
                const aesByOid = objectCreate(null);
                aesByOid["2.16.840.1.101.3.4.1.2"] = ["aes-128-cbc", 16, false];
                aesByOid["2.16.840.1.101.3.4.1.22"] = ["aes-192-cbc", 24, false];
                aesByOid["2.16.840.1.101.3.4.1.42"] = ["aes-256-cbc", 32, false];
                aesByOid["2.16.840.1.101.3.4.1.6"] = ["aes-128-gcm", 16, true];
                aesByOid["2.16.840.1.101.3.4.1.26"] = ["aes-192-gcm", 24, true];
                aesByOid["2.16.840.1.101.3.4.1.46"] = ["aes-256-gcm", 32, true];
                aesByOid["1.2.840.113549.3.7"] = ["des-ede3-cbc", 24, false];
                const encEntry = aesByOid[encOid];
                if (!encEntry) throw badDecrypt(`Unsupported encrypted key cipher OID: ${encOid}`);
                // M4: derived length must exactly match the cipher key size.
                if (keyLen !== encEntry[1]) throw corrupted();
                const encParams = derReadTlv(buf, encOidTlv.end);
                if (!encParams) throw corrupted();
                // M4: the encrypted OCTET STRING follows the whole AlgId.
                const encryptedTlv = derReadTlv(buf, algId.end);
                if (!encryptedTlv || encryptedTlv.tag !== 0x04) throw corrupted();
                const encrypted = uint8ViewSlice(buf, encryptedTlv.start, encryptedTlv.end);
                if (encrypted.length === 0) throw corrupted();
                const derived = cryptoMod.pbkdf2Sync(passphrase, salt, iterations, keyLen, prfDigest);
                if (encEntry[2]) {
                    // M4: a GCM tag slice needs at least the 16-byte tag.
                    if (encrypted.length < 16) throw corrupted();
                    const ivTlv = derReadTlv(buf, encParams.start);
                    if (!ivTlv || ivTlv.tag !== 0x04) throw corrupted();
                    const iv = uint8ViewSlice(buf, ivTlv.start, ivTlv.end);
                    if (iv.length === 0) throw corrupted();
                    const tag = uint8ViewSlice(encrypted, encrypted.length - 16, encrypted.length);
                    const cipherText = uint8ViewSlice(encrypted, 0, encrypted.length - 16);
                    const decipher = cryptoMod.createDecipheriv(encEntry[0], uint8ViewSlice(derived, 0, encEntry[1]), iv);
                    decipher.setAuthTag(tag);
                    const plain = Buffer.concat([decipher.update(cipherText), decipher.final()]);
                    return derToPem("PRIVATE KEY", plain);
                }
                const iv = uint8ViewSlice(buf, encParams.start, encParams.end);
                const decipher = cryptoMod.createDecipheriv(encEntry[0], uint8ViewSlice(derived, 0, encEntry[1]), iv);
                const plain = Buffer.concat([decipher.update(encrypted), decipher.final()]);
                return derToPem("PRIVATE KEY", plain);
            } catch (err) {
                if (err && err.code === "ERR_OSSL_EVP_BAD_DECRYPT") throw err;
                throw corrupted();
            }
        }

        function derToPem(label, der) {
            const b64 = Buffer.from(der).toString("base64");
            let out = `-----BEGIN ${label}-----\n`;
            for (let i = 0; i < b64.length; i += 64) out += `${stringSlice(b64, i, i + 64)}\n`;
            return `${out}-----END ${label}-----\n`;
        }

        function normalizeKeyOption(key, passphrase) {
            let currentKey = key;
            let currentPassphrase = passphrase;
            if (arrayIsArray(currentKey)) {
                if (currentKey.length === 0) currentKey = undefined;
                else if (currentKey.length === 1) currentKey = currentKey[0];
                else {
                    throw makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "TLS key arrays with multiple keys are not supported",
                    );
                }
            }
            if (currentKey && typeof currentKey === "object" && !readViewSlice(currentKey)) {
                const pem = ownOpt(currentKey, "pem");
                if (pem !== undefined) {
                    if (ownOpt(currentKey, "passphrase") !== undefined) {
                        currentPassphrase = ownOpt(currentKey, "passphrase");
                    }
                    currentKey = pem;
                }
            }
            const normalizedKey = objectCreate(null);
            defineDataProp(normalizedKey, "key", currentKey);
            defineDataProp(normalizedKey, "passphrase", currentPassphrase);
            return normalizedKey;
        }

        function isEncryptedPemText(text) {
            return stringIndexOf(text, "BEGIN ENCRYPTED PRIVATE KEY") >= 0
                || stringIndexOf(text, "Proc-Type: 4,ENCRYPTED") >= 0;
        }

        // Builds the effective secure-context parameters for one operation:
        // explicit options win over a branded `secureContext`, key objects /
        // single-element key arrays unwrap, and encrypted keys are decrypted
        // with the supplied passphrase (NTLS-20/21). `pfx` fails loudly.
        function secureParamsFromOptions(options) {
            const opts = options && typeof options === "object" ? options : objectCreate(null);
            if (ownOpt(opts, "pfx") !== undefined) {
                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "TLS pfx option is not supported");
            }
            const branded = secureContextParamsOf(ownOpt(opts, "secureContext"));
            // R5-M1: branded fields are copied by own key into a
            // null-prototype bag with `defineDataProp` (never spread into
            // an Object.prototype-backed object, whose setters could
            // intercept `key`/`passphrase`/`rejectUnauthorized`/… writes),
            // and every later field write goes through `defineDataProp`.
            const merged = objectCreate(null);
            if (branded) tlsCopyOwnIntoNull(merged, branded);
            const fields = [
                "ca", "cert", "key", "passphrase", "ciphers", "ecdhCurve",
                "minVersion", "maxVersion", "ALPNProtocols", "rejectUnauthorized",
                "session", "ticketKeys",
            ];
            for (let i = 0; i < fields.length; i++) {
                const field = fields[i];
                const value = ownOpt(opts, field);
                if (value !== undefined) defineDataProp(merged, field, value);
            }
            const normalized = normalizeKeyOption(ownOpt(merged, "key"), ownOpt(merged, "passphrase"));
            defineDataProp(merged, "key", ownOpt(normalized, "key"));
            defineDataProp(merged, "passphrase", ownOpt(normalized, "passphrase"));
            if (merged.key !== undefined && merged.key !== null) {
                const pemText = pemMaterialToString(merged.key);
                if (pemText !== null && isEncryptedPemText(pemText)) {
                    defineDataProp(merged, "key", decryptEncryptedPrivateKeyPem(pemText, merged.passphrase));
                    defineDataProp(merged, "passphrase", undefined);
                } else if (pemText !== null) {
                    // A passphrase with an unencrypted key is ignored (Node).
                    defineDataProp(merged, "passphrase", undefined);
                }
            }
            return merged;
        }

        function secureContextParamsOf(context) {
            if (!context || typeof context !== "object") return null;
            // L3: strictly branded contexts only — an unbranded object
            // with a forged `.context` property carries no parameters.
            if (!tlsWeakSetHas(secureContextBrand, context)) return null;
            return weakMapGet(secureContextParamsMap, context) ?? null;
        }

        function tlsArrayMap(arr, fn) {
            // Plain loop + `defineDataProp`: a live `.map()` (even the
            // boot-captured intrinsic) consults `Array[Symbol.species]`
            // and performs `[[Set]]` per index, so an
            // `Array.prototype[i]` setter could intercept the result.
            const out = [];
            for (let i = 0; i < arr.length; i++) {
                defineDataProp(out, i, fn(arr[i], i, arr));
            }
            return out;
        }

        function pemStringsForValidation(value) {
            if (value === undefined || value === null) return undefined;
            if (arrayIsArray(value)) return tlsArrayMap(value, (item) => pemMaterialToString(item) ?? item);
            const text = pemMaterialToString(value);
            return text === null ? value : text;
        }

        function buildSecureContextParams(options) {
            const opts = options && typeof options === "object" ? options : {};
            const params = secureParamsFromOptions(opts);
            if ((params.cert !== undefined && params.cert !== null)
                !== (params.key !== undefined && params.key !== null)) {
                throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "TLS cert and key must be provided together");
            }
            if (typeof host.tlsValidateSecureContext === "function") {
                host.tlsValidateSecureContext({
                    ca: pemStringsForValidation(params.ca),
                    cert: pemStringsForValidation(params.cert),
                    key: typeof params.key === "string" ? params.key : pemMaterialToString(params.key) ?? undefined,
                    ciphers: params.ciphers,
                    minVersion: params.minVersion,
                    maxVersion: params.maxVersion,
                    ALPNProtocols: normalizeAlpnProtocols(params.ALPNProtocols),
                    rejectUnauthorized: params.rejectUnauthorized,
                });
            }
            return params;
        }

        function hostByteArray(value) {
            if (!value) return undefined;
            if (host.tlsAcceptsByteViews === true) return tlsMaterial(value);
            const bytes = readViewSlice(value);
            if (!bytes) return value;
            // Plain indexed copy loop: `Array.from(bytes)` would consult
            // the live `Array.from` and the
            // `Uint8Array.prototype[Symbol.iterator]` gadget, either of
            // which could exfiltrate or substitute `ticketKeys`/`session`
            // bytes. Length comes from the boot-captured byteLength
            // getter, falling back to the view's own length.
            let len;
            try {
                len = taByteLengthOf(bytes);
            } catch {
                len = bytes.length;
            }
            const out = [];
            for (let i = 0; i < len; i++) defineDataProp(out, i, bytes[i]);
            return out;
        }

        function normalizeAlpnProtocols(value) {
            if (value === undefined || value === null) return value;
            if (arrayIsArray(value)) {
                return tlsArrayMap(value, (item) => {
                    if (typeof item === "string") return item;
                    const bytes = readViewSlice(item);
                    return bytes ? bytesToLatin1String(bytes) : item;
                });
            }
            const bytes = readViewSlice(value);
            if (bytes) {
                const out = [];
                let i = 0;
                while (i < bytes.length) {
                    const len = bytes[i++];
                    if (len === 0 || i + len > bytes.length) break;
                    tlsPush(out, bytesToLatin1String(uint8ViewSlice(bytes, i, i + len)));
                    i += len;
                }
                return out;
            }
            return value;
        }

        function splitSubjectAltName(text) {
            const parts = [];
            let current = "";
            for (let i = 0; i < text.length; i++) {
                const ch = text[i];
                if (ch === "\\" && i + 1 < text.length) {
                    current += text[++i];
                } else if (ch === ",") {
                    tlsPush(parts, current);
                    current = "";
                } else {
                    current += ch;
                }
            }
            tlsPush(parts, current);
            return parts;
        }

        // M3/R4: hand-rolled split over the boot-captured
        // `String.prototype.indexOf`/`slice` intrinsics. Even the
        // boot-captured `String.prototype.split` intrinsic consults
        // `String.prototype[Symbol.split]` on the receiver per
        // ECMA-262, so a poisoned `Symbol.split` could fabricate
        // identity labels and bypass `checkServerIdentity`. Results are
        // installed with `defineDataProp` (setter-free).
        function tlsStringSplit(str, sep) {
            const out = [];
            if (sep === "") {
                for (let i = 0; i < str.length; i++) {
                    defineDataProp(out, out.length, stringSlice(str, i, i + 1));
                }
                return out;
            }
            let start = 0;
            for (;;) {
                const idx = stringIndexOf(str, sep, start);
                if (idx < 0) {
                    defineDataProp(out, out.length, stringSlice(str, start));
                    break;
                }
                defineDataProp(out, out.length, stringSlice(str, start, idx));
                start = idx + sep.length;
            }
            return out;
        }

        function canonicalIpKey(text) {
            if (typeof text !== "string") return null;
            if (netMod.isIPv4(text)) return stringToLowerCase(text);
            if (!netMod.isIPv6(text)) return null;
            let addr = stringToLowerCase(text);
            const tail = [];
            if (stringIndexOf(addr, ".") >= 0) {
                const idx = stringLastIndexOf(addr, ":");
                if (idx < 0) return null;
                const v4 = stringSlice(addr, idx + 1);
                if (!netMod.isIPv4(v4)) return null;
                const octetParts = tlsStringSplit(v4, ".");
                const octets = [];
                for (let i = 0; i < octetParts.length; i++) {
                    tlsPush(octets, bootNumberParseInt(octetParts[i], 10));
                }
                tlsPush(tail, (octets[0] << 8) | octets[1]);
                tlsPush(tail, (octets[2] << 8) | octets[3]);
                addr = stringSlice(addr, 0, idx);
            }
            const halves = tlsStringSplit(addr, "::");
            if (halves.length > 2) return null;
            const parseSide = (side) => {
                if (side === "") return [];
                const groups = tlsStringSplit(side, ":");
                for (let i = 0; i < groups.length; i++) {
                    const g = groups[i];
                    let ok = g.length >= 1 && g.length <= 4;
                    for (let j = 0; ok && j < g.length; j++) {
                        const c = bootStringCharCodeAt(g, j);
                        const isHex = (c >= 48 && c <= 57) || (c >= 97 && c <= 102);
                        if (!isHex) ok = false;
                    }
                    if (!ok) return null;
                }
                const values = [];
                for (let i = 0; i < groups.length; i++) {
                    tlsPush(values, bootNumberParseInt(groups[i], 16));
                }
                return values;
            };
            const left = parseSide(halves[0]);
            if (left === null) return null;
            let groups;
            if (halves.length === 1) {
                groups = [];
                for (let i = 0; i < left.length; i++) tlsPush(groups, left[i]);
                for (let i = 0; i < tail.length; i++) tlsPush(groups, tail[i]);
            } else {
                const right = parseSide(halves[1]);
                if (right === null) return null;
                const missing = 8 - left.length - right.length - tail.length;
                if (missing < 0) return null;
                groups = [];
                for (let i = 0; i < left.length; i++) tlsPush(groups, left[i]);
                for (let i = 0; i < missing; i++) tlsPush(groups, 0);
                for (let i = 0; i < right.length; i++) tlsPush(groups, right[i]);
                for (let i = 0; i < tail.length; i++) tlsPush(groups, tail[i]);
            }
            if (groups.length !== 8) return null;
            // M3: pure nibble hex via fixed lookup — never
            // `Number.prototype.toString(16)` or `Array.prototype.join`.
            const HEX = "0123456789abcdef";
            let joined = "";
            for (let i = 0; i < groups.length; i++) {
                let value = groups[i];
                let hex = "";
                if (value === 0) {
                    hex = "0";
                } else {
                    while (value > 0) {
                        hex = HEX[value & 15] + hex;
                        value = value >> 4;
                    }
                }
                joined += (i === 0 ? "" : ":") + hex;
            }
            return joined;
        }

        function createSecureContextFn(options = {}) {
            if (options !== null && typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const params = buildSecureContextParams(options || {});
            const context = objectCreate(null);
            defineDataProp(context, "context", objectFreeze(objectCreate(null)));
            weakMapSet(secureContextParamsMap, context, params);
            tlsWeakSetAdd(secureContextBrand, context);
            return context;
        }

        function matchRfc6125Hostname(hostPattern, hostTarget) {
            if (typeof hostPattern !== "string" || typeof hostTarget !== "string") return false;
            // M3: strip one trailing dot without regex —
            // `String.prototype.replace` with a RegExp consults mutable
            // `RegExp.prototype[Symbol.replace]`.
            let pattern = stringToLowerCase(hostPattern);
            if (stringEndsWith(pattern, ".")) pattern = stringSlice(pattern, 0, pattern.length - 1);
            let target = stringToLowerCase(hostTarget);
            if (stringEndsWith(target, ".")) target = stringSlice(target, 0, target.length - 1);
            if (!pattern || !target) return false;
            if (stringIndexOf(pattern, "*") < 0) {
                return pattern === target;
            }
            const pLabels = tlsStringSplit(pattern, ".");
            const tLabels = tlsStringSplit(target, ".");
            // L1: empty labels never match (`*..com` must not match `a..com`).
            for (let i = 0; i < pLabels.length; i++) {
                if (pLabels[i].length === 0) return false;
            }
            for (let i = 0; i < tLabels.length; i++) {
                if (tLabels[i].length === 0) return false;
            }
            if (pLabels.length !== tLabels.length || pLabels.length < 3) {
                return false;
            }
            // RFC 6125 section 6.4.3: wildcard allowed only as entire leftmost label.
            if (pLabels[0] !== "*") {
                return false;
            }
            for (let i = 1; i < pLabels.length; i++) {
                if (stringIndexOf(pLabels[i], "*") >= 0 || pLabels[i] !== tLabels[i]) {
                    return false;
                }
            }
            return tLabels[0].length > 0;
        }

        function checkServerIdentityFn(hostname, cert) {
            if (typeof hostname !== "string" || stringIndexOf(hostname, "\0") >= 0 || !cert || typeof cert !== "object") {
                return makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", "Invalid certificate or hostname");
            }
            const isIpAddr = netMod.isIP(hostname) !== 0;
            const dnsNames = [];
            const ipAddrs = [];
            // M2: read each cert property exactly once, own-properties only
            // (a polluted Object.prototype.subjectaltname must not count).
            const sanText = ownOpt(cert, "subjectaltname");
            const hasSan = typeof sanText === "string" && sanText.length > 0;
            const subject = ownOpt(cert, "subject");

            if (hasSan) {
                const parts = splitSubjectAltName(sanText);
                for (let i = 0; i < parts.length; i++) {
                    const entry = stringTrim(parts[i]);
                    if (stringIndexOf(entry, "\0") >= 0) continue;
                    if (stringStartsWith(entry, "DNS:")) {
                        tlsPush(dnsNames, stringTrim(stringSlice(entry, 4)));
                    } else if (stringStartsWith(entry, "IP Address:")) {
                        const rawIp = stringTrim(stringSlice(entry, 11));
                        tlsPush(ipAddrs, canonicalIpKey(rawIp) ?? stringToLowerCase(rawIp));
                    }
                }
            }

            if (isIpAddr) {
                const targetIp = canonicalIpKey(hostname) ?? stringToLowerCase(hostname);
                for (let i = 0; i < ipAddrs.length; i++) {
                    if (ipAddrs[i] === targetIp) return undefined;
                }
                const err = makeNodeError(
                    makeError,
                    "ERR_TLS_CERT_ALTNAME_INVALID",
                    `Hostname/IP does not match certificate's altnames: IP: ${hostname} is not in the cert's list`,
                );
                defineDataProp(err, "host", hostname);
                defineDataProp(err, "cert", cert);
                return err;
            }

            for (let i = 0; i < dnsNames.length; i++) {
                if (matchRfc6125Hostname(dnsNames[i], hostname)) return undefined;
            }
            // REV-6 (Node v26.14.0): CN is consulted whenever the cert has
            // no DNS SANs — including email-only or IP-only SAN lists.
            if (dnsNames.length === 0 && subject && typeof subject === "object") {
                const cn = ownOpt(subject, "CN");
                if (typeof cn === "string" && cn.length > 0 && stringIndexOf(cn, "\0") < 0) {
                    if (matchRfc6125Hostname(cn, hostname)) return undefined;
                }
            }

            const err = makeNodeError(
                makeError,
                "ERR_TLS_CERT_ALTNAME_INVALID",
                `Hostname/IP does not match certificate's altnames: Host: ${hostname} is not in the cert's altnames`,
            );
            defineDataProp(err, "host", hostname);
            defineDataProp(err, "cert", cert);
            return err;
        }

        // `JSStreamSocket` wraps a plain JS Duplex (e.g. `stream.PassThrough`
        // or an HTTP/2 stream) as a `net.Socket`, forwarding reads, writes,
        // end, and destruction to the wrapped stream. `http2-wrapper`
        // recovers this constructor from
        // `(new tls.TLSSocket(new stream.PassThrough()))._handle._parentWrap.constructor`.
        // The wrap is branded in a WeakSet (never a forgeable property) and
        // the underlying stream is held in a WeakMap like the native socket
        // ids above.
        const jsStreamSocketInstances = new WeakSet();
        const jsStreamStateMap = new makeWeakMap();

        function isJsStreamSocket(value) {
            return value !== null
                && (typeof value === "object" || typeof value === "function")
                && tlsWeakSetHas(jsStreamSocketInstances, value);
        }

        function jsStreamStateOf(socket) {
            const state = weakMapGet(jsStreamStateMap, socket);
            if (state === undefined) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Illegal invocation: object is not a JSStreamSocket");
            }
            return state;
        }

        // `TLSSocket` -> `JSStreamSocket` link lives ONLY in this
        // module-private WeakMap, never as a public `this._jsStreamSocket`
        // property guest code could read or overwrite.
        const tlsJsStreamSocketMap = new makeWeakMap();

        function tlsJsStreamSocketOf(socket) {
            if (socket === null || (typeof socket !== "object" && typeof socket !== "function")) {
                return null;
            }
            return weakMapGet(tlsJsStreamSocketMap, socket) ?? null;
        }

        function setTlsJsStreamSocket(socket, wrap) {
            weakMapSet(tlsJsStreamSocketMap, socket, wrap);
        }

        // A `TLSSocket` backed only by a plain JS Duplex has no native TLS
        // engine. Construction stays silent (the `http2-wrapper` probe
        // only needs `_handle._parentWrap`), but real I/O must fail
        // explicitly instead of hanging in the connect-waiter queue.
        function tlsIsJsStreamUnsupported(socket) {
            return tlsJsStreamSocketOf(socket) !== null;
        }

        function tlsJsStreamUnsupportedError() {
            return makeNodeError(
                makeError,
                "ERR_TLS_UNSUPPORTED",
                "TLS over a plain JS stream is not supported",
            );
        }

        class JSStreamSocket extends netMod.Socket {
            constructor(stream, options) {
                if (stream === null || stream === undefined || !(stream instanceof Duplex)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "stream must be a Duplex stream");
                }
                super(
                    options !== null
                        && typeof options === "object"
                        && !(options instanceof Duplex)
                        ? options
                        : {},
                );
                tlsWeakSetAdd(jsStreamSocketInstances, this);
                const state = objectCreate(null);
                state.stream = stream;
                state.eofForwarded = false;
                state.onData = null;
                state.onEnd = null;
                state.onError = null;
                state.onClose = null;
                weakMapSet(jsStreamStateMap, this, state);
                this.pending = false;
                this.connecting = false;
                this.encrypted = false;
                const handle = objectCreate(null);
                defineDataProp(handle, "_parentWrap", this);
                defineDataProp(handle, "getpeername", (out) => {
                    if (out !== null && typeof out === "object") {
                        out.family = undefined;
                        out.address = undefined;
                        out.port = undefined;
                    }
                    return 0;
                });
                defineDataProp(handle, "getsockname", (out) => {
                    if (out !== null && typeof out === "object") {
                        out.family = undefined;
                        out.address = undefined;
                        out.port = undefined;
                    }
                    return 0;
                });
                // Non-enumerable, like Node's internal wrap slots, so
                // enumerating/serialising the socket does not chase the
                // circular `_parentWrap` back-reference.
                const socketHandleDesc = objectCreate(null);
                socketHandleDesc.value = handle;
                socketHandleDesc.writable = true;
                socketHandleDesc.enumerable = false;
                socketHandleDesc.configurable = true;
                objectDefineProperty(this, "_handle", socketHandleDesc);
                const forwardEnd = () => {
                    if (state.stream === null || state.eofForwarded || this.destroyed) return;
                    state.eofForwarded = true;
                    try {
                        this.push(null);
                    } catch (_err) {
                        // Destroyed concurrently; the close path owns teardown.
                    }
                };
                // The four forwarding listeners are stored on the private
                // state so `_destroy` can detach exactly these functions
                // (identity-based `removeListener`) instead of leaking
                // closures that keep the wrapped stream (and this socket)
                // alive after teardown.
                state.onEnd = forwardEnd;
                state.onData = (chunk) => {
                    const source = state.stream;
                    if (source === null || this.destroyed || state.eofForwarded) return;
                    let canContinue = true;
                    try {
                        canContinue = this.push(chunk);
                    } catch (err) {
                        this.destroy(err);
                        return;
                    }
                    if (!canContinue && typeof source.pause === "function") {
                        try {
                            source.pause();
                        } catch (_err) {
                            // Pausing a closing stream is best-effort.
                        }
                    }
                };
                state.onError = (err) => {
                    if (!this.destroyed) this.destroy(err);
                };
                state.onClose = () => {
                    if (!this.destroyed) this.destroy();
                };
                stream.on("data", state.onData);
                stream.on("end", state.onEnd);
                stream.on("error", state.onError);
                stream.on("close", state.onClose);
                if (stream.readableEnded) forwardEnd();
            }

            _read() {
                const state = jsStreamStateOf(this);
                const stream = state.stream;
                if (stream === null) return;
                if (state.eofForwarded) return;
                if (stream.readableEnded) {
                    state.eofForwarded = true;
                    try {
                        this.push(null);
                    } catch (_err) {
                        // Destroyed concurrently; teardown owns the rest.
                    }
                    return;
                }
                if (typeof stream.resume === "function") {
                    try {
                        stream.resume();
                    } catch (_err) {
                        // Resuming a closing stream is best-effort.
                    }
                }
            }

            _write(chunk, encoding, callback) {
                const state = jsStreamStateOf(this);
                const stream = state.stream;
                if (stream === null || this.destroyed || stream.destroyed || stream.writableEnded) {
                    callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot write after stream destroyed"));
                    return;
                }
                try {
                    stream.write(chunk, encoding, (err) => callback(err));
                } catch (err) {
                    callback(err);
                }
            }

            _final(callback) {
                const state = jsStreamStateOf(this);
                const stream = state.stream;
                if (stream === null) {
                    callback();
                    return;
                }
                if (stream.destroyed || stream.writableEnded) {
                    callback();
                    return;
                }
                try {
                    stream.end(() => callback());
                } catch (_err) {
                    callback();
                }
            }

            _destroy(err, callback) {
                const state = weakMapGet(jsStreamStateMap, this);
                let stream = null;
                if (state !== undefined && state.stream !== null) {
                    stream = state.stream;
                    try {
                        if (typeof stream.removeListener === "function") {
                            if (state.onData) stream.removeListener("data", state.onData);
                            if (state.onEnd) stream.removeListener("end", state.onEnd);
                            if (state.onError) stream.removeListener("error", state.onError);
                            if (state.onClose) stream.removeListener("close", state.onClose);
                        }
                    } catch (_ignored) {
                        // Detaching listeners is best-effort; teardown proceeds.
                    }
                    state.onData = null;
                    state.onEnd = null;
                    state.onError = null;
                    state.onClose = null;
                    state.stream = null;
                }
                super._destroy(err, (destroyErr) => {
                    if (stream !== null && !stream.destroyed) {
                        try {
                            if (destroyErr) stream.destroy(destroyErr);
                            else stream.destroy();
                        } catch (_ignored) {
                            // Tearing down the wrapped stream is best-effort.
                        }
                    }
                    callback(destroyErr);
                });
            }

            address() {
                return { port: undefined, family: undefined, address: undefined };
            }
        }

        class TLSSocket extends netMod.Socket {
            constructor(socketOrOpts, options) {
                let opts = {};
                let baseSocket = null;
                let rawStream = null;
                if (isJsStreamSocket(socketOrOpts)) {
                    baseSocket = socketOrOpts;
                    opts = options && typeof options === "object" ? options : {};
                } else if (socketOrOpts instanceof netMod.Socket) {
                    baseSocket = socketOrOpts;
                    opts = options && typeof options === "object" ? options : {};
                } else if (socketOrOpts instanceof Duplex) {
                    rawStream = socketOrOpts;
                    opts = options && typeof options === "object" ? options : {};
                } else if (socketOrOpts && typeof socketOrOpts === "object") {
                    opts = socketOrOpts;
                }
                baseSocket ??= ownOpt(opts, "socket") ?? null;
                if (baseSocket !== null && !(baseSocket instanceof Duplex)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "socket must be a Duplex stream");
                }
                if (rawStream === null && baseSocket !== null && !(baseSocket instanceof netMod.Socket)) {
                    rawStream = baseSocket;
                }
                const jsStreamBase = rawStream !== null || isJsStreamSocket(baseSocket);
                if (rawStream !== null) {
                    baseSocket = new JSStreamSocket(rawStream);
                }
                super(opts);
                tlsWeakSetAdd(tlsSocketInstances, this);
                this._baseSocket = baseSocket;
                const jsStreamSocket = jsStreamBase ? baseSocket : null;
                setTlsJsStreamSocket(this, jsStreamSocket);
                setTlsSocketId(this, null);
                // Only non-secret fields are retained on the socket (NTLS-13);
                // key material lives in the JS heap only for the connect call.
                this._options = objectCreate(null);
                defineDataProp(this._options, "servername", ownOpt(opts, "servername"));
                this.encrypted = true;
                this.authorized = false;
                this.authorizationError = null;
                this.alpnProtocol = false;
                this.servername = ownOpt(opts, "servername") ?? undefined;
                this._maxSendFragment = undefined;
                this._renegotiationDisabled = false;
                this.bytesRead = 0;
                this.bytesWritten = 0;
                this._unrefed = Boolean(baseSocket?._unrefed);
                // Safe `_handle` mirror of Node's SSL wrap surface that
                // `http2-wrapper` probes: `_parentWrap` is the underlying
                // socket wrapper (the `JSStreamSocket` for JS-stream bases).
                const tlsHandle = objectCreate(null);
                defineDataProp(tlsHandle, "_parentWrap", jsStreamSocket ?? baseSocket ?? this);
                defineDataProp(tlsHandle, "getpeername", (out) => {
                    if (out !== null && typeof out === "object") {
                        out.family = this.remoteFamily;
                        out.address = this.remoteAddress;
                        out.port = this.remotePort;
                    }
                    return 0;
                });
                defineDataProp(tlsHandle, "getsockname", (out) => {
                    if (out !== null && typeof out === "object") {
                        out.family = this.localFamily;
                        out.address = this.localAddress;
                        out.port = this.localPort;
                    }
                    return 0;
                });
                const tlsHandleDesc = objectCreate(null);
                tlsHandleDesc.value = tlsHandle;
                tlsHandleDesc.writable = true;
                tlsHandleDesc.enumerable = false;
                tlsHandleDesc.configurable = true;
                objectDefineProperty(this, "_handle", tlsHandleDesc);
                this._refreshMetadata();
                if (baseSocket !== null && !jsStreamBase) {
                    this._connectTls(opts);
                } else if (jsStreamBase) {
                    // No native TLS engine backs a JS-stream upgrade: stay
                    // pending (like a handshake awaiting its peer) instead
                    // of failing asynchronously, so merely constructing
                    // (and, in `http2-wrapper`, discarding) such a socket
                    // neither throws nor retains open handles. `destroy()`
                    // tears the wrapped stream down via the private
                    // WeakMap link, and any actual I/O attempt fails
                    // explicitly (see `_write`/`_read`/`renegotiate`).
                    this.connecting = true;
                    this.pending = true;
                }
            }

            _refreshMetadata() {
                const tlsId = getTlsSocketId(this);
                if (tlsId === null) return;
                if (typeof host.tlsGetAlpnProtocol === "function") {
                    this.alpnProtocol = host.tlsGetAlpnProtocol(tlsId) || false;
                }
                if (typeof host.tlsGetServername === "function") {
                    const presented = host.tlsGetServername(tlsId);
                    if (typeof presented === "string" && presented.length > 0) {
                        this.servername = presented;
                    }
                }
                if (typeof host.tlsSocketAddress === "function") {
                    const addr = host.tlsSocketAddress(tlsId);
                    if (addr && typeof addr === "object") {
                        this.localAddress = addr.localAddress;
                        this.localPort = addr.localPort;
                        this.localFamily = addr.localFamily;
                        this.remoteAddress = addr.remoteAddress;
                        this.remotePort = addr.remotePort;
                        this.remoteFamily = addr.remoteFamily;
                    }
                }
            }

            _convertCertRaw(cert) {
                if (cert && arrayIsArray(ownOpt(cert, "raw"))) {
                    // R5-M2: indexed copy via boot-captured Uint8Array —
                    // `new Uint8Array(array)` would walk the poisonable
                    // `Array.prototype[Symbol.iterator]`.
                    defineDataProp(cert, "raw", tlsBytesFromArray(cert.raw));
                }
                return cert;
            }

            getPeerCertificate(detailed = false) {
                const tlsId = getTlsSocketId(this);
                if (tlsId === null || typeof host.tlsGetPeerCertificate !== "function") {
                    return {};
                }
                if (!detailed) {
                    const cached = weakMapGet(peerCertCacheMap, this);
                    if (cached) return cached;
                    const cert = this._convertCertRaw(host.tlsGetPeerCertificate(tlsId) || {});
                    weakMapSet(peerCertCacheMap, this, cert);
                    return cert;
                }
                let cert = this._convertCertRaw(host.tlsGetPeerCertificate(tlsId) || {});
                if (typeof host.tlsGetPeerCertificateChain === "function") {
                    const chain = host.tlsGetPeerCertificateChain(tlsId);
                    if (arrayIsArray(chain) && chain.length > 0) {
                        const converted = tlsArrayMap(chain, (entry) => this._convertCertRaw(entry));
                        cert = converted[0];
                        for (let i = converted.length - 1; i >= 0; i--) {
                            converted[i].issuerCertificate =
                                i + 1 < converted.length ? converted[i + 1] : converted[i];
                        }
                        return cert;
                    }
                }
                cert.issuerCertificate = cert;
                return cert;
            }

            getCertificate() {
                const tlsId = getTlsSocketId(this);
                if (tlsId !== null && typeof host.tlsGetOwnCertificate === "function") {
                    const own = host.tlsGetOwnCertificate(tlsId);
                    if (own) return this._convertCertRaw(own);
                }
                return {};
            }

            getProtocol() {
                const tlsId = getTlsSocketId(this);
                if (tlsId === null || typeof host.tlsGetProtocol !== "function") {
                    return null;
                }
                return host.tlsGetProtocol(tlsId) || null;
            }

            getCipher() {
                const tlsId = getTlsSocketId(this);
                if (tlsId === null || typeof host.tlsGetCipher !== "function") {
                    return { name: null, standardName: null, version: null };
                }
                const info = host.tlsGetCipher(tlsId);
                if (!info || typeof info !== "object") {
                    return { name: null, standardName: null, version: null };
                }
                return {
                    name: info.name ?? null,
                    standardName: info.standardName ?? null,
                    version: info.version ?? null,
                };
            }

            getSession() {
                const tlsId = getTlsSocketId(this);
                if (tlsId === null || typeof host.tlsGetSession !== "function") {
                    return undefined;
                }
                const chunk = host.tlsGetSession(tlsId);
                return chunk === null || chunk === undefined ? undefined : toBuffer(chunk);
            }

            isSessionReused() {
                const tlsId = getTlsSocketId(this);
                return tlsId !== null && typeof host.tlsIsSessionReused === "function"
                    ? host.tlsIsSessionReused(tlsId) === true
                    : false;
            }

            getEphemeralKeyInfo() {
                const tlsId = getTlsSocketId(this);
                const name = tlsId !== null && typeof host.tlsGetEphemeralKeyInfo === "function"
                    ? host.tlsGetEphemeralKeyInfo(tlsId)
                    : null;
                return name ? { type: "TLSGroup", name } : null;
            }

            getSharedSigalgs() {
                return [];
            }

            renegotiate(options, callback) {
                if (!options || typeof options !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                }
                if (callback !== undefined && typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                if (tlsIsJsStreamUnsupported(this)) {
                    const unsupported = tlsJsStreamUnsupportedError();
                    if (typeof callback === "function") {
                        scheduleMicrotask(() => callback(unsupported));
                        return undefined;
                    }
                    throw unsupported;
                }
                const isTls13 = this.getProtocol() === "TLSv1.3";
                const err = isTls13
                    ? makeNodeError(makeError, "ERR_SSL_WRONG_SSL_VERSION", "TLS renegotiation is not supported in TLSv1.3")
                    : makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "TLS renegotiation is not supported by this engine");
                if (typeof callback === "function") {
                    scheduleMicrotask(() => callback(err));
                    return undefined;
                }
                if (isTls13) throw err;
                return false;
            }

            setMaxSendFragment(size) {
                if (typeof size !== "number" || !numberIsInteger(size)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "size must be an integer");
                }
                if (size < 512 || size > 16384) return false;
                this._maxSendFragment = size;
                return true;
            }

            setServername(name) {
                if (typeof name !== "string") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "name must be a string");
                }
                if (this.connecting || getTlsSocketId(this) !== null) {
                    throw makeNodeError(makeError, "ERR_INVALID_STATE", "setServername cannot be called after the handshake has started");
                }
                this.servername = name;
                if (this._options) defineDataProp(this._options, "servername", name);
            }

            disableRenegotiation() {
                this._renegotiationDisabled = true;
            }

            exportKeyingMaterial(...args) {
                const callback = args.find((arg) => typeof arg === "function");
                if (!callback) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                scheduleMicrotask(() => callback(
                    makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "TLS keying material export is not supported by this engine"),
                ));
                return undefined;
            }

            address() {
                return {
                    port: this.localPort,
                    family: this.localFamily,
                    address: this.localAddress,
                };
            }

            _connectTls(options) {
                this.connecting = true;
                const base = this._baseSocket;
                const failed = (err) => {
                    if (!this.destroyed) this.destroy(err);
                };
                const pathOpt = ownOpt(options, "path");
                if (typeof pathOpt === "string" && pathOpt.length > 0) {
                    scheduleMicrotask(() => failed(makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "TLS over Unix-domain sockets is not supported",
                    )));
                    return;
                }
                if (base && !(base instanceof netMod.Socket)) {
                    scheduleMicrotask(() => failed(makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "TLS upgrade requires a net.Socket on this engine",
                    )));
                    return;
                }
                let params;
                try {
                    params = secureParamsFromOptions(options);
                } catch (err) {
                    failed(err);
                    return;
                }
                const explicitHost = ownOpt(options, "host");
                const hostName = explicitHost == null ? (base ? undefined : "localhost") : String(explicitHost);
                const servernameOpt = ownOpt(options, "servername");
                const identity = servernameOpt || hostName;
                const checkFn = ownOpt(options, "checkServerIdentity");
                const effectiveServername = servernameOpt
                    ?? (hostName && netMod.isIP(hostName) === 0 ? hostName : undefined);
                this.servername = effectiveServername;
                const timeoutOpt = ownOpt(options, "timeout");
                if (typeof timeoutOpt === "number" && timeoutOpt > 0) {
                    this.timeout = timeoutOpt;
                }
                this._resetSocketTimeout();
                // REV-3: `session` must be a Buffer/Uint8Array (a string is
                // converted to its bytes, matching Node); anything else is
                // a synchronous TypeError, like Node's ERR_INVALID_ARG_TYPE.
                // Valid tokens are resolved host-side against the exact
                // store that issued them; bogus tokens simply never resume.
                if (params.session !== undefined && params.session !== null) {
                    if (typeof params.session === "string") {
                        defineDataProp(params, "session", Buffer.from(params.session, "utf8"));
                    } else if (!readViewSlice(params.session)) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "session must be a Buffer or Uint8Array");
                    }
                }
                // H2: allocate a private cancel token for direct connects
                // (upgrade connects ride the already-connected base socket).
                let connectToken = null;
                if (!base) {
                    connectToken = allocNetConnectToken();
                    setTlsConnectToken(this, connectToken);
                }
                // R5-M1: null-prototype host bag, every field installed
                // via `defineDataProp` so polluted Object.prototype
                // setters (`ca`/`key`/…) can never intercept a write.
                const tlsOpts = objectCreate(null);
                defineDataProp(tlsOpts, "servername", effectiveServername);
                defineDataProp(tlsOpts, "peerIdentity", identity);
                defineDataProp(tlsOpts, "rejectUnauthorized", ownOpt(params, "rejectUnauthorized") !== false);
                defineDataProp(tlsOpts, "ca", tlsMaterial(ownOpt(params, "ca"), 128));
                defineDataProp(tlsOpts, "cert", tlsMaterial(ownOpt(params, "cert"), 128));
                defineDataProp(tlsOpts, "key", tlsMaterial(ownOpt(params, "key")));
                defineDataProp(tlsOpts, "ALPNProtocols", normalizeAlpnProtocols(
                    tlsMaterial(ownOpt(params, "ALPNProtocols"), 32767),
                ));
                defineDataProp(tlsOpts, "minVersion", ownOpt(params, "minVersion"));
                defineDataProp(tlsOpts, "maxVersion", ownOpt(params, "maxVersion"));
                defineDataProp(tlsOpts, "ciphers", ownOpt(params, "ciphers"));
                defineDataProp(tlsOpts, "localAddress", ownOpt(options, "localAddress"));
                defineDataProp(tlsOpts, "localPort", ownOpt(options, "localPort"));
                defineDataProp(tlsOpts, "family", ownOpt(options, "family"));
                defineDataProp(tlsOpts, "checkServerIdentity", typeof checkFn === "function");
                defineDataProp(tlsOpts, "session", hostByteArray(ownOpt(params, "session")));
                defineDataProp(tlsOpts, "cancelToken", connectToken);

                const closed = () => makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Base socket is closed");
                const detach = () => {
                    setNetSocketId(base, null);
                    base.destroy();
                };
                const start = () => {
                    let id = null;
                    let promise;
                    try {
                        if (base) {
                            id = getNetSocketId(base);
                            if (base.destroyed || id === null) throw closed();
                            if ((base.readableLength ?? 0) > 0) {
                                throw makeNodeError(makeError, "EBUSY", "Base socket has buffered plaintext data");
                            }
                            if (typeof host.tlsUpgrade !== "function") {
                                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "TLS upgrade is unavailable");
                            }
                            promise = host.tlsUpgrade(id, tlsOpts);
                        } else {
                            promise = host.tlsConnect(hostName, Number(ownOpt(options, "port") ?? 443), tlsOpts);
                        }
                    } catch (err) {
                        promise = bootPromiseReject(err);
                    }
                    tlsAttachPromise(promise,
                        (tlsId) => {
                            if (base) detach();
                            if (this.destroyed) {
                                host.tlsClose(tlsId);
                                return;
                            }
                            setTlsConnectToken(this, null);
                            setTlsSocketId(this, tlsId);
                            this.pending = false;
                            this._applyRef();
                            const auth = readTlsAuthorization(tlsId);
                            this.authorized = auth.authorized;
                            this.authorizationError = auth.authorizationError;
                            this._refreshMetadata();
                            if (this._keepAlive) {
                                host.netSocketSetKeepAlive?.(tlsId, true, this._keepAliveInitialDelay);
                            }
                            try {
                                if (options[tlsHttp1Only] && this.alpnProtocol && this.alpnProtocol !== "http/1.1") {
                                    throw makeNodeError(makeError, "ERR_TLS_ALPN_PROTOCOL", "HTTPS requires HTTP/1.1");
                                }
                                if (typeof checkFn === "function") {
                                    let checkFailure = null;
                                    try {
                                        const result = checkFn(identity ?? this.remoteAddress, this.getPeerCertificate(true));
                                        if (result) {
                                            checkFailure = typeof result === "object"
                                                ? result
                                                : makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", String(result));
                                        }
                                    } catch (err) {
                                        checkFailure = err && typeof err === "object"
                                            ? err
                                            : makeNodeError(makeError, "ERR_TLS_CERT_ALTNAME_INVALID", String(err));
                                    }
                                    if (checkFailure !== null) {
                                        this.authorized = false;
                                        this.authorizationError = checkFailure.code
                                            || checkFailure.message
                                            || "ERR_TLS_CERT_ALTNAME_INVALID";
                                        if (tlsOpts.rejectUnauthorized) throw checkFailure;
                                    }
                                }
                            } catch (err) {
                                failed(err);
                                return;
                            }
                            this.connecting = false;
                            this._resetSocketTimeout();
                            // Swap-drain instead of live `.splice(0)`:
                            // splice species-creates its result array
                            // (`Array[Symbol.species]`), consulting a
                            // tamperable getter on the connect path.
                            const waiters = this._connectWaiters;
                            this._connectWaiters = [];
                            for (let i = 0; i < waiters.length; i++) waiters[i](null);
                            this.emit("connect");
                            this.emit("secureConnect");
                            this._startReadLoop();
                        },
                        (err) => {
                            // L1-R2: clear the pending-dial token BEFORE
                            // `failed(err)`/`destroy()` so `_destroy` never
                            // calls `host.tlsClose(connectToken)` on an
                            // already-rejected connect (token leak).
                            setTlsConnectToken(this, null);
                            if (base) {
                                // Native admission withdraws the TCP capability
                                // before it starts the handshake. Only a refusal
                                // that leaves that capability can resume reads.
                                if (id !== null && !host.netSocketAddress(id)) detach();
                                else {
                                    base._tlsTransferring = false;
                                    base._startReadLoop();
                                }
                            }
                            failed(err);
                        },
                    );
                };

                if (base) {
                    if (base._tlsTransferring) {
                        scheduleMicrotask(() => failed(makeNodeError(makeError, "EBUSY", "Base socket is already transferring")));
                        return;
                    }
                    base._tlsTransferring = true;
                    if (!base.destroyed && getNetSocketId(base) === null) {
                        const connected = () => { cleanup(); start(); };
                        const refused = (err) => { cancel(); failed(err); };
                        const onClose = () => refused(closed());
                        const cleanup = () => {
                            base.removeListener("connect", connected);
                            base.removeListener("error", refused);
                            base.removeListener("close", onClose);
                            this._cancelBaseWait = null;
                        };
                        const cancel = () => { cleanup(); base._tlsTransferring = false; };
                        this._cancelBaseWait = cancel;
                        base.prependOnceListener("connect", connected);
                        base.once("error", refused);
                        base.once("close", onClose);
                        return;
                    }
                }
                start();
            }

            _startReadLoop() {
                if (this._readingLoopActive || getTlsSocketId(this) === null || this.destroyed) return;
                this._readingLoopActive = true;
                this._readingPaused = false;
                const pump = () => {
                    if (this.destroyed || getTlsSocketId(this) === null || this._readingPaused) {
                        this._readingLoopActive = false;
                        return;
                    }
                    tlsAttachPromise(host.tlsRead(getTlsSocketId(this)),
                        (chunk) => {
                            this._resetSocketTimeout();
                            if (this.destroyed) {
                                this._readingLoopActive = false;
                                return;
                            }
                            if (chunk === null) {
                                this._readingLoopActive = false;
                                socketReadableEof(this);
                                return;
                            }
                            if (chunk.length > 0) {
                                this.bytesRead += chunk.length;
                                if (!this.push(toBuffer(chunk))) {
                                    this._readingPaused = true;
                                    this._readingLoopActive = false;
                                    return;
                                }
                            }
                            pump();
                        },
                        (err) => {
                            this._readingLoopActive = false;
                            if (!this.destroyed) this.destroy(err);
                        },
                    );
                };
                pump();
            }

            _read() {
                if (tlsIsJsStreamUnsupported(this)) {
                    // Explicit consumer demand on a socket that can never
                    // run native TLS: destroy with the unsupported error
                    // instead of leaving the reader hanging forever.
                    if (!this.destroyed) this.destroy(tlsJsStreamUnsupportedError());
                    return;
                }
                if (getTlsSocketId(this) !== null && !this._readingLoopActive && !this.destroyed) {
                    this._startReadLoop();
                }
            }

            _write(chunk, encoding, callback) {
                if (tlsIsJsStreamUnsupported(this)) {
                    callback(tlsJsStreamUnsupportedError());
                    return;
                }
                const bytes = toBytes(chunk, encoding || "utf8");
                const doWrite = () => {
                    const tlsId = getTlsSocketId(this);
                    if (this.destroyed || tlsId === null) {
                        callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "Cannot write after stream destroyed"));
                        return;
                    }
                    if (bytes.length === 0) {
                        callback();
                        return;
                    }
                    // Split into <=8 MiB host writes (and honor a smaller
                    // maxSendFragment) so large single writes succeed.
                    const limit = Math.min(8 * 1024 * 1024, this._maxSendFragment ?? 8 * 1024 * 1024);
                    let offset = 0;
                    const step = () => {
                        if (this.destroyed || getTlsSocketId(this) !== tlsId) {
                            callback(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "TLS socket was destroyed during write"));
                            return;
                        }
                        const part = uint8ViewSlice(bytes, offset, Math.min(offset + limit, bytes.length));
                        tlsAttachPromise(host.tlsWrite(tlsId, part),
                            () => {
                                this.bytesWritten += part.length;
                                this._resetSocketTimeout();
                                offset += part.length;
                                if (offset >= bytes.length) callback();
                                else step();
                            },
                            (err) => callback(err),
                        );
                    };
                    step();
                };
                if (getTlsSocketId(this) === null && this.connecting) {
                    tlsPush(this._connectWaiters, (err) => (err ? callback(err) : doWrite()));
                } else {
                    doWrite();
                }
            }

            _final(callback) {
                if (tlsIsJsStreamUnsupported(this)) {
                    callback(tlsJsStreamUnsupportedError());
                    return;
                }
                const doEnd = () => {
                    const tlsId = getTlsSocketId(this);
                    if (tlsId === null || this.destroyed || typeof host.tlsEnd !== "function") {
                        callback();
                        return;
                    }
                    tlsAttachPromise(host.tlsEnd(tlsId),
                        () => callback(),
                        (err) => callback(err),
                    );
                };
                if (getTlsSocketId(this) === null && this.connecting) {
                    tlsPush(this._connectWaiters, (err) => (err ? callback(err) : doEnd()));
                } else {
                    doEnd();
                }
            }

            _destroy(err, callback) {
                this._cancelBaseWait?.();
                this._clearSocketTimeout();
                // H2: cancel a still-pending direct dial via its private
                // token (tlsClose on a high-bit token cancels host-side).
                const connectToken = getTlsConnectToken(this);
                if (connectToken !== null) {
                    setTlsConnectToken(this, null);
                    try {
                        host.tlsClose(connectToken);
                    } catch {
                        // Ignore cancellation errors on destroy.
                    }
                }
                const id = getTlsSocketId(this);
                setTlsSocketId(this, null);
                this.connecting = false;
                const jsStreamSocket = tlsJsStreamSocketOf(this);
                if (jsStreamSocket !== null && !jsStreamSocket.destroyed) {
                    try {
                        jsStreamSocket.destroy();
                    } catch (_ignored) {
                        // Tearing down the wrapped JS stream is best-effort.
                    }
                }
                if (id !== null) {
                    try {
                        host.tlsClose(id);
                    } catch {
                        // Ignore close errors.
                    }
                }
                const waiters = this._connectWaiters;
                this._connectWaiters = [];
                for (let i = 0; i < waiters.length; i++) {
                    waiters[i](err ?? makeNodeError(makeError, "ERR_STREAM_DESTROYED", "TLS socket is closed"));
                }
                callback(err);
            }

            _clearSocketTimeout() {
                if (this._timeoutTimer !== null && timersMod !== null) {
                    timersMod.clearTimeout(this._timeoutTimer);
                    this._timeoutTimer = null;
                }
            }

            _resetSocketTimeout() {
                this._clearSocketTimeout();
                if (this.timeout > 0 && !this.destroyed && timersMod !== null) {
                    this._timeoutTimer = timersMod.setTimeout(() => {
                        this._timeoutTimer = null;
                        this.emit("timeout");
                    }, this.timeout);
                    if (typeof this._timeoutTimer.unref === "function") {
                        this._timeoutTimer.unref();
                    }
                }
            }

            setTimeout(timeout, callback) {
                if (typeof callback === "function") this.once("timeout", callback);
                this.timeout = typeof timeout === "number" && timeout > 0 ? timeout : 0;
                this._resetSocketTimeout();
                return this;
            }

            setNoDelay(on = true) {
                this._noDelay = Boolean(on);
                const tlsId = getTlsSocketId(this);
                if (tlsId !== null && typeof host.netSocketSetNoDelay === "function") {
                    host.netSocketSetNoDelay(tlsId, Boolean(on));
                }
                return this;
            }

            setKeepAlive(enable = false, initialDelay = 0) {
                this._keepAlive = Boolean(enable);
                this._keepAliveInitialDelay = Number(initialDelay) || 0;
                const tlsId = getTlsSocketId(this);
                if (tlsId !== null && typeof host.netSocketSetKeepAlive === "function") {
                    host.netSocketSetKeepAlive(tlsId, this._keepAlive, this._keepAliveInitialDelay);
                }
                return this;
            }

            resetAndDestroy() {
                const tlsId = getTlsSocketId(this);
                try {
                    if (tlsId !== null && typeof host.netSocketReset === "function") {
                        host.netSocketReset(tlsId);
                    } else if (tlsId !== null) {
                        host.tlsClose?.(tlsId);
                    }
                } catch {
                    // Ignore reset errors; destroy() below still closes.
                }
                return this.destroy();
            }

            _applyRef() {
                const tlsId = getTlsSocketId(this);
                if (tlsId !== null) host.tlsSocketSetRef?.(tlsId, !this._unrefed);
            }
            ref() {
                this._unrefed = false;
                this._applyRef();
                return this;
            }
            unref() {
                this._unrefed = true;
                this._applyRef();
                return this;
            }
        }

        makeTlsSocketFromId = (tlsId) => {
            const sock = new TLSSocket({});
            setTlsSocketId(sock, tlsId);
            sock.pending = false;
            const auth = readTlsAuthorization(tlsId);
            sock.authorized = auth.authorized;
            sock.authorizationError = auth.authorizationError;
            sock._refreshMetadata();
            sock._applyRef();
            return sock;
        };

        class TlsServer extends EventEmitter {
            constructor(options, secureConnectionListener) {
                super();
                let opts = {};
                let listener = secureConnectionListener;
                if (typeof options === "function") {
                    listener = options;
                } else if (options && typeof options === "object") {
                    opts = options;
                }
                if (typeof ownOpt(opts, "SNICallback") === "function") {
                    throw makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "SNICallback is not supported by this engine; use addContext() for per-hostname certificates",
                    );
                }
                if (typeof listener === "function") {
                    this.on("secureConnection", listener);
                }
                // Secret material is kept only in the private WeakMap store
                // (NTLS-13); `_options` retains non-secret fields only.
                const params = secureParamsFromOptions(opts);
                weakMapSet(tlsServerParamsMap, this, params);
                this._options = objectCreate(null);
                defineDataProp(this._options, "ciphers", ownOpt(opts, "ciphers"));
                defineDataProp(this._options, "ecdhCurve", ownOpt(opts, "ecdhCurve"));
                defineDataProp(this._options, "minVersion", ownOpt(opts, "minVersion"));
                defineDataProp(this._options, "maxVersion", ownOpt(opts, "maxVersion"));
                defineDataProp(this._options, "ALPNProtocols", ownOpt(opts, "ALPNProtocols"));
                defineDataProp(this._options, "requestCert", Boolean(ownOpt(opts, "requestCert")));
                defineDataProp(this._options, "rejectUnauthorized", ownOpt(opts, "rejectUnauthorized") !== false);
                defineDataProp(this._options, "noDelay", ownOpt(opts, "noDelay"));
                defineDataProp(this._options, "keepAlive", ownOpt(opts, "keepAlive"));
                defineDataProp(this._options, "keepAliveInitialDelay", ownOpt(opts, "keepAliveInitialDelay"));
                defineDataProp(this._options, "allowHalfOpen", ownOpt(opts, "allowHalfOpen"));
                defineDataProp(this._options, "pauseOnConnect", ownOpt(opts, "pauseOnConnect"));
                defineDataProp(this._options, "handshakeTimeout", ownOpt(opts, "handshakeTimeout"));
                this._noDelay = ownOpt(opts, "noDelay");
                this._keepAlive = Boolean(ownOpt(opts, "keepAlive"));
                this._keepAliveInitialDelay = Number(ownOpt(opts, "keepAliveInitialDelay") || 0);
                // REV-5: default ticket keys are generated eagerly at
                // construction (or adopted from options.ticketKeys) and
                // stored only in the private WeakMap, so the keys active
                // at listen() are exactly what getTicketKeys() returns.
                {
                    const optTicketKeys = ownOpt(params, "ticketKeys");
                    const optBytes = optTicketKeys !== undefined && optTicketKeys !== null
                        ? (readViewSlice(optTicketKeys) ?? optTicketKeys)
                        : null;
                    const initial = optBytes && typeof optBytes.byteLength === "number"
                        && optBytes.byteLength === 48
                        ? copyTicketBytes(optBytes)
                        : generateTicketKeys();
                    weakMapSet(tlsServerTicketKeysMap, this, initial);
                }
                setTlsServerId(this, null);
                this._listening = false;
                this._closing = false;
                this._listenToken = {};
                this._connections = new Set();
                const maxConnections = ownOpt(opts, "maxConnections");
                this.maxConnections = maxConnections === undefined || maxConnections === null
                    ? 512
                    : Number(maxConnections);
                this.timeout = 0;
            }

            get listening() {
                return this._listening;
            }

            addContext(hostname, context) {
                if (typeof hostname !== "string" || hostname.length === 0) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "hostname must be a non-empty string");
                }
                if (this._listening || getTlsServerId(this) !== null || (this._listenToken && this._listenToken.pending && !this._listenToken.closed)) {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "addContext after listen() is not supported");
                }
                const params = buildSecureContextParams(context || {});
                if (params.cert === undefined || params.key === undefined) {
                    throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "SNI context requires cert and key");
                }
                tlsMapSet(tlsServerSniOf(this), stringToLowerCase(stringTrim(hostname)), params);
            }

            setSecureContext(options) {
                if (this._listening || getTlsServerId(this) !== null) {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "setSecureContext after listen() is not supported");
                }
                const params = buildSecureContextParams(options || {});
                const next = tlsNullCopy(tlsServerParamsOf(this));
                const fields = [
                    "ca", "cert", "key", "passphrase", "ciphers", "ecdhCurve",
                    "minVersion", "maxVersion", "ALPNProtocols",
                ];
                for (let i = 0; i < fields.length; i++) {
                    const fieldValue = ownOpt(params, fields[i]);
                    if (fieldValue !== undefined) defineDataProp(next, fields[i], fieldValue);
                }
                weakMapSet(tlsServerParamsMap, this, next);
                if (ownOpt(params, "ciphers") !== undefined) defineDataProp(this._options, "ciphers", params.ciphers);
                if (ownOpt(params, "minVersion") !== undefined) defineDataProp(this._options, "minVersion", params.minVersion);
                if (ownOpt(params, "maxVersion") !== undefined) defineDataProp(this._options, "maxVersion", params.maxVersion);
                if (ownOpt(params, "ALPNProtocols") !== undefined) defineDataProp(this._options, "ALPNProtocols", params.ALPNProtocols);
            }

            getTicketKeys() {
                let stored = tlsServerTicketKeysOf(this);
                if (!stored) {
                    stored = generateTicketKeys();
                    weakMapSet(tlsServerTicketKeysMap, this, stored);
                }
                return copyTicketBytes(stored);
            }

            setTicketKeys(keys) {
                const bytes = readViewSlice(keys) ?? keys;
                if (!bytes || typeof bytes.byteLength !== "number" || bytes.byteLength !== 48) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "ticketKeys must be exactly 48 bytes");
                }
                if (this._listening || getTlsServerId(this) !== null) {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "setTicketKeys after listen() is not supported");
                }
                weakMapSet(tlsServerTicketKeysMap, this, copyTicketBytes(bytes));
            }

            listen(portOrOpts, hostOrCb, backlogOrCb, maybeCb) {
                if (this._listening || getTlsServerId(this) !== null
                    || (this._listenToken && this._listenToken.pending && !this._listenToken.closed)
                    || (this._closing && this._listenToken && !this._listenToken.closed)) {
                    throw makeNodeError(makeError, "ERR_SERVER_ALREADY_LISTEN", "Server is already listening");
                }
                let port = 0;
                let bindHost = "::";
                let path = undefined;
                let signal;
                let backlog = 511;
                let cb = null;
                let ipv6Only;
                if (portOrOpts && typeof portOrOpts === "object") {
                    port = Number(ownOpt(portOrOpts, "port") ?? 0);
                    bindHost = String(ownOpt(portOrOpts, "host") ?? "::");
                    path = ownOpt(portOrOpts, "path");
                    signal = ownOpt(portOrOpts, "signal");
                    backlog = Number(ownOpt(portOrOpts, "backlog") ?? 511);
                    ipv6Only = ownOpt(portOrOpts, "ipv6Only");
                    if (typeof hostOrCb === "function") cb = hostOrCb;
                } else if (typeof portOrOpts === "string") {
                    path = portOrOpts;
                    if (typeof hostOrCb === "number") {
                        backlog = hostOrCb;
                        if (typeof backlogOrCb === "function") cb = backlogOrCb;
                    } else if (typeof hostOrCb === "function") {
                        cb = hostOrCb;
                    }
                } else {
                    if (portOrOpts !== undefined) port = Number(portOrOpts);
                    if (typeof hostOrCb === "string") {
                        bindHost = hostOrCb;
                        if (typeof backlogOrCb === "number") {
                            backlog = backlogOrCb;
                            if (typeof maybeCb === "function") cb = maybeCb;
                        } else if (typeof backlogOrCb === "function") {
                            cb = backlogOrCb;
                        }
                    } else if (typeof hostOrCb === "function") {
                        cb = hostOrCb;
                    }
                }
                if (cb) this.once("listening", cb);
                this._closing = false;
                const listenToken = this._listenToken = { callback: cb, pending: true, everListened: false };
                if (signal && typeof signal.addEventListener === "function") {
                    const onAbort = () => this.close();
                    listenToken.abortListener = onAbort;
                    listenToken.signal = signal;
                    if (signal.aborted) scheduleMicrotask(onAbort);
                    else signal.addEventListener("abort", onAbort, { once: true });
                }
                const onError = (err) => {
                    listenToken.pending = false;
                    if (this._listenToken !== listenToken || this._closing) return;
                    this._listening = false;
                    if (listenToken.callback) this.removeListener("listening", listenToken.callback);
                    listenToken.callback = null;
                    this.emit("error", err);
                };
                if (path !== undefined) {
                    const err = makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "TLS over Unix-domain sockets is not supported",
                    );
                    scheduleMicrotask(() => onError(err));
                    return this;
                }
                const params = tlsServerParamsOf(this);
                const sniContexts = [];
                // Boot-captured `Map.prototype.forEach`: neither
                // `Map.prototype[Symbol.iterator]` nor
                // `Array.prototype[Symbol.iterator]` is consulted.
                tlsMapForEach(tlsServerSniOf(this), (contextParams, hostname) => {
                    tlsPush(sniContexts, {
                        hostname,
                        cert: tlsMaterial(contextParams.cert, 128),
                        key: tlsMaterial(contextParams.key),
                    });
                });
                const listenOpts = objectCreate(null);
                defineDataProp(listenOpts, "key", tlsMaterial(ownOpt(params, "key")));
                defineDataProp(listenOpts, "cert", tlsMaterial(ownOpt(params, "cert"), 128));
                defineDataProp(listenOpts, "ca", tlsMaterial(ownOpt(params, "ca"), 128));
                defineDataProp(listenOpts, "passphrase", ownOpt(params, "passphrase"));
                defineDataProp(listenOpts, "ciphers", ownOpt(params, "ciphers") ?? ownOpt(this._options, "ciphers"));
                defineDataProp(listenOpts, "ipv6Only", ipv6Only);
                // REV-5: always pass the eagerly-generated/stored keys.
                defineDataProp(listenOpts, "ticketKeys", hostByteArray(tlsServerTicketKeysOf(this) ?? ownOpt(params, "ticketKeys")));
                defineDataProp(listenOpts, "sniContexts", sniContexts.length ? sniContexts : undefined);
                defineDataProp(listenOpts, "ALPNProtocols", normalizeAlpnProtocols(
                    tlsMaterial(ownOpt(params, "ALPNProtocols") ?? ownOpt(this._options, "ALPNProtocols"), 32767),
                ));
                defineDataProp(listenOpts, "minVersion", ownOpt(params, "minVersion") ?? ownOpt(this._options, "minVersion"));
                defineDataProp(listenOpts, "maxVersion", ownOpt(params, "maxVersion") ?? ownOpt(this._options, "maxVersion"));
                defineDataProp(listenOpts, "requestCert", Boolean(ownOpt(this._options, "requestCert")));
                defineDataProp(listenOpts, "rejectUnauthorized", (ownOpt(params, "rejectUnauthorized") ?? ownOpt(this._options, "rejectUnauthorized")) !== false);
                tlsAttachPromise(host.tlsListen(bindHost, port, backlog, listenOpts),
                    (serverId) => {
                        listenToken.pending = false;
                        listenToken.everListened = true;
                        if (this._listenToken !== listenToken || this._closing) {
                            host.tlsServerClose(serverId);
                            return;
                        }
                        setTlsServerId(this, serverId);
                        host.tlsServerSetRef?.(serverId, !this._unrefed);
                        this._listening = true;
                        listenToken.callback = null;
                        this.emit("listening");
                        this._acceptLoop(listenToken);
                    },
                    (err) => onError(err),
                );
                return this;
            }

            _acceptLoop(listenToken) {
                if (this._listenToken !== listenToken || getTlsServerId(this) === null || this._closing) return;
                const serverId = getTlsServerId(this);
                tlsAttachPromise(host.tlsAccept(serverId),
                    (tlsId) => {
                        if (tlsId === null || this._closing || this._listenToken !== listenToken) {
                            if (tlsId !== null) host.tlsClose(tlsId);
                            this._maybeEmitClose(listenToken);
                            return;
                        }
                        if (this.maxConnections !== undefined && this.maxConnections !== null
                            && tlsSetSize(this._connections) >= this.maxConnections) {
                            host.tlsClose(tlsId);
                            this._acceptLoop(listenToken);
                            return;
                        }
                        const sock = makeTlsSocketFromId(tlsId);
                        if (this._noDelay !== undefined) sock.setNoDelay(Boolean(this._noDelay));
                        if (this._keepAlive) sock.setKeepAlive(true, this._keepAliveInitialDelay);
                        if (this.timeout > 0) sock.setTimeout(this.timeout);
                        tlsSetAdd(this._connections, sock);
                        sock.once("close", () => {
                            tlsSetDelete(this._connections, sock);
                            this._maybeEmitClose();
                        });
                        try {
                            this.emit("secureConnection", sock);
                        } catch (listenerErr) {
                            try {
                                this.emit("error", listenerErr);
                            } catch {
                                // No "error" listener: swallow after re-arming
                                // in finally so one bad handler cannot wedge
                                // the accept loop (NTLS-24).
                            }
                        } finally {
                            sock._startReadLoop();
                            this._acceptLoop(listenToken);
                        }
                    },
                    (err) => {
                        if (!this._closing && this._listenToken === listenToken) {
                            if (err && (err.code === "EMFILE" || err.code === "ENFILE" || err.code === "ERR_NET_CAPACITY")) {
                                this._acceptLoop(listenToken);
                                return;
                            }
                            let failedSocket = null;
                            if (err && typeof err.remoteAddress === "string") {
                                failedSocket = new TLSSocket({});
                                failedSocket.remoteAddress = err.remoteAddress;
                                failedSocket.remotePort = err.remotePort;
                                failedSocket.destroy();
                            }
                            this.emit("tlsClientError", err, failedSocket);
                            this._acceptLoop(listenToken);
                            return;
                        }
                        this._maybeEmitClose(listenToken);
                    },
                );
            }

            _maybeEmitClose(token = this._listenToken) {
                if (token === this._listenToken && !token.closed && this._closing
                    && tlsSetSize(this._connections) === 0 && getTlsServerId(this) === null) {
                    token.closed = true;
                    this.emit("close");
                }
            }

            address() {
                const serverId = getTlsServerId(this);
                if (serverId === null || typeof host.tlsServerAddress !== "function") return null;
                return host.tlsServerAddress(serverId);
            }

            getConnections(cb) {
                if (typeof cb === "function") {
                    scheduleMicrotask(() => cb(null, tlsSetSize(this._connections)));
                }
                return this;
            }

            closeAllConnections() {
                const conns = tlsSetSnapshot(this._connections);
                for (let i = 0; i < conns.length; i++) {
                    tlsSetDelete(this._connections, conns[i]);
                    conns[i].destroy();
                }
                this._maybeEmitClose();
            }

            ref() {
                this._unrefed = false;
                const serverId = getTlsServerId(this);
                if (serverId !== null) host.tlsServerSetRef?.(serverId, true);
                return this;
            }

            unref() {
                this._unrefed = true;
                const serverId = getTlsServerId(this);
                if (serverId !== null) host.tlsServerSetRef?.(serverId, false);
                return this;
            }

            close(cb) {
                const token = this._listenToken;
                if (token.closed) {
                    if (typeof cb === "function") scheduleMicrotask(() => {
                        cb(makeNodeError(makeError, "ERR_SERVER_NOT_RUNNING", "Server is not running"));
                    });
                    return this;
                }
                const notRunning = () => makeNodeError(makeError, "ERR_SERVER_NOT_RUNNING", "Server is not running");
                if (!token.pending && !token.everListened && !this._listening
                    && getTlsServerId(this) === null) {
                    token.closed = true;
                    this._closing = true;
                    const err = notRunning();
                    scheduleMicrotask(() => {
                        this.emit("close");
                        if (typeof cb === "function") cb(err);
                    });
                    return this;
                }
                if (token.pending) {
                    token.closed = true;
                    this._closing = true;
                    this._listening = false;
                    if (token.callback) this.removeListener("listening", token.callback);
                    token.callback = null;
                    const err = notRunning();
                    scheduleMicrotask(() => {
                        this.emit("close");
                        if (typeof cb === "function") cb(err);
                    });
                    return this;
                }
                if (typeof cb === "function") this.once("close", cb);
                if (this._closing) return this;
                this._closing = true;
                this._listening = false;
                if (token.signal && token.abortListener
                    && typeof token.signal.removeEventListener === "function") {
                    token.signal.removeEventListener("abort", token.abortListener);
                }
                if (token.callback) this.removeListener("listening", token.callback);
                token.callback = null;
                const id = getTlsServerId(this);
                setTlsServerId(this, null);
                if (id !== null) {
                    try {
                        host.tlsServerClose(id);
                    } catch {
                        // Ignore close errors.
                    }
                }
                this._maybeEmitClose();
                return this;
            }

            async [Symbol.asyncDispose]() {
                await new Promise((resolve) => {
                    this.close(() => resolve());
                });
            }
        }

        function tlsConnectFn(portOrOpts, hostOrOpts, maybeOptsOrCb, maybeCb) {
            // R5-M1: null-prototype options bag — own keys copied with
            // `defineDataProp`, positional fields likewise, so polluted
            // Object.prototype values/setters (`rejectUnauthorized`,
            // `ca`, `host`, `port`, …) can never bleed in or intercept.
            let options = objectCreate(null);
            let cb = null;
            if (portOrOpts && typeof portOrOpts === "object") {
                tlsCopyOwnIntoNull(options, portOrOpts);
                if (typeof hostOrOpts === "function") cb = hostOrOpts;
            } else {
                defineDataProp(options, "port", Number(portOrOpts));
                if (typeof hostOrOpts === "string") {
                    defineDataProp(options, "host", hostOrOpts);
                    if (typeof maybeOptsOrCb === "function") cb = maybeOptsOrCb;
                    else if (maybeOptsOrCb && typeof maybeOptsOrCb === "object") {
                        const positionalPort = ownOpt(options, "port");
                        const positionalHost = ownOpt(options, "host");
                        tlsCopyOwnIntoNull(options, maybeOptsOrCb);
                        defineDataProp(options, "port", positionalPort);
                        defineDataProp(options, "host", positionalHost);
                        if (typeof maybeCb === "function") cb = maybeCb;
                    }
                } else if (hostOrOpts && typeof hostOrOpts === "object") {
                    const positionalPort = ownOpt(options, "port");
                    tlsCopyOwnIntoNull(options, hostOrOpts);
                    defineDataProp(options, "port", positionalPort);
                    if (typeof maybeOptsOrCb === "function") cb = maybeOptsOrCb;
                } else if (typeof hostOrOpts === "function") {
                    cb = hostOrOpts;
                }
            }
            const sock = new TLSSocket(options);
            if (cb) sock.once("secureConnect", cb);
            if (sock._baseSocket === null) sock._connectTls(options);
            return sock;
        }

        function tlsCreateServerFn(options, secureConnectionListener) {
            return new TlsServer(options, secureConnectionListener);
        }

        tlsMod = objectFreeze({
            DEFAULT_CIPHERS,
            DEFAULT_ECDH_CURVE,
            DEFAULT_MAX_VERSION,
            DEFAULT_MIN_VERSION,
            Server: TlsServer,
            TLSSocket,
            checkServerIdentity: checkServerIdentityFn,
            connect: tlsConnectFn,
            createSecureContext: createSecureContextFn,
            createServer: tlsCreateServerFn,
            getCiphers: getCiphersFn,
            rootCertificates,
        });
    }
