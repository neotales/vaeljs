    function createCrypto(host, extended) {
        const MAX_TO_BYTES = 64 * 1024 * 1024;
        const MAX_HMAC_KEY_BYTES = host.maxHmacKeyBytes;
        const maxEncodedCryptoKey = 16 * 1024;
        const emptyCryptoBytes = new makeUint8Array(0);
        const cryptoKeySlots = new makeWeakMap();
        const cryptoKeyRawBytes = new makeWeakMap();
        const setHas = fnCallBind(makeSet.prototype.has);
        const setAdd = fnCallBind(makeSet.prototype.add);
        let webDomException = typeof globalThis.DOMException === "function" ? globalThis.DOMException :
            class DOMException extends makeError {
                constructor(message, name) {
                    super(message);
                    defineDataProp(this, "name", name);
                    defineDataProp(this, "code", name === "QuotaExceededError" ? 22 :
                        name === "NotSupportedError" ? 9 : name === "TypeMismatchError" ? 17 :
                        name === "InvalidAccessError" ? 15 : name === "SyntaxError" ? 12 : 0);
                }
            };

        function requireExtended() {
            if (!extended) throw webCryptoError("NotSupportedError", "Extended WebCrypto is not available");
        }

        function bindWebDomException(ctor) {
            // V8 installs the fallback DOMException after this factory runs.
            webDomException = ctor;
        }

        function normalizeWebAlgName(alg) {
            if (typeof alg === "string") return stringToUpperCase(alg);
            const name = alg && typeof alg === "object" ? ownOpt(alg, "name") : undefined;
            if (typeof name === "string") return stringToUpperCase(name);
            throw new makeTypeError("algorithm must be a string or object with name");
        }

        function normalizeWebHashName(hashAlg) {
            return ownOpt(WEB_CRYPTO_HASH_NAMES, normalizeWebHashAlgDict(hashAlg).name);
        }

        const WEB_CRYPTO_HASH_NAMES = objectFreeze({
            "SHA-1": "sha1",
            "SHA-256": "sha256",
            "SHA-384": "sha384",
            "SHA-512": "sha512",
        });

        const WEB_CRYPTO_ALG_POLICY = objectFreeze({
            HMAC: objectFreeze({
                allowedUsages: new makeSet(["sign", "verify"]),
                allowGenerate: true,
                requireExtractableFalse: false,
            }),
            "AES-GCM": objectFreeze({
                allowedUsages: new makeSet(["encrypt", "decrypt", "wrapKey", "unwrapKey"]),
                allowGenerate: true,
                requireExtractableFalse: false,
            }),
            "AES-CBC": objectFreeze({
                allowedUsages: new makeSet(["encrypt", "decrypt", "wrapKey", "unwrapKey"]),
                allowGenerate: true,
                requireExtractableFalse: false,
            }),
            "AES-KW": objectFreeze({
                allowedUsages: new makeSet(["wrapKey", "unwrapKey"]),
                allowGenerate: true,
                requireExtractableFalse: false,
            }),
            HKDF: objectFreeze({
                allowedUsages: new makeSet(["deriveBits", "deriveKey"]),
                allowGenerate: false,
                requireExtractableFalse: true,
            }),
            PBKDF2: objectFreeze({
                allowedUsages: new makeSet(["deriveBits", "deriveKey"]),
                allowGenerate: false,
                requireExtractableFalse: true,
            }),
        });

        function normalizeWebHashAlgDict(hashAlg) {
            const name = normalizeWebAlgName(hashAlg);
            if (!hasOwn(WEB_CRYPTO_HASH_NAMES, name)) {
                throw webCryptoError("NotSupportedError", `Unsupported digest algorithm: ${name}`);
            }
            return objectFreeze({ name });
        }

        function exportOwnedCryptoBytes(bytes) {
            try { return toArrayBufferCopy(bytes); }
            finally { typedArrayFill(bytes, 0); }
        }

        const kWebCryptoConstruct = Symbol("webCryptoConstruct");

        function cloneWebKeyAlgorithm(alg) {
            const copy = objectCreate(objectPrototype);
            const keys = objectKeys(alg);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const v = alg[k];
                if (k === "hash" && v !== null && typeof v === "object") {
                    const hCopy = objectCreate(objectPrototype);
                    defineDataProp(hCopy, "name", v.name);
                    objectFreeze(hCopy);
                    defineDataProp(copy, k, hCopy);
                } else if (k === "publicExponent") {
                    defineDataProp(copy, k, copyBytes(v));
                } else {
                    defineDataProp(copy, k, v);
                }
            }
            return objectFreeze(copy);
        }

        function freezeUsagesCopy(usages) {
            const arr = [];
            const len = usages.length;
            for (let i = 0; i < len; i++) {
                defineDataProp(arr, i, usages[i]);
            }
            return objectFreeze(arr);
        }

        function normalizeKeyUsages(algName, keyUsages, extractable, isGenerate, asymmetricAllowed, allowEmpty = false) {
            const policy = asymmetricAllowed === undefined ? ownOpt(WEB_CRYPTO_ALG_POLICY, algName)
                : { allowGenerate: true, requireExtractableFalse: false };
            if (!policy) {
                throw webCryptoError("NotSupportedError", `Unsupported algorithm: ${algName}`);
            }
            if (isGenerate && !policy.allowGenerate) {
                throw webCryptoError("NotSupportedError", `Unsupported generateKey algorithm: ${algName}`);
            }
            if (policy.requireExtractableFalse && !!extractable) {
                throw webCryptoError("SyntaxError", `${algName} keys must not be extractable`);
            }
            if (keyUsages === null || keyUsages === undefined) {
                throw new makeTypeError("keyUsages must be iterable");
            }
            const seen = new makeSet();
            const out = [];
            const addUsage = (item) => {
                const u = stringCoerce(item);
                if (!(asymmetricAllowed === undefined ? setHas(policy.allowedUsages, u) : listHas(asymmetricAllowed, u))) {
                    throw webCryptoError("SyntaxError", `Unsupported key usage ${u} for ${algName}`);
                }
                if (!setHas(seen, u)) {
                    setAdd(seen, u);
                    defineDataProp(out, out.length, u);
                }
            };
            // Default array iteration must not read inherited index values.
            // Explicit own iterators and non-Array iterables still use for..of.
            if (arrayIsArray(keyUsages) && !hasOwn(keyUsages, symbolIterator)) {
                const len = keyUsages.length;
                for (let i = 0; i < len; i++) {
                    if (!hasOwn(keyUsages, i)) throw webCryptoError("SyntaxError", "Missing key usage");
                    addUsage(keyUsages[i]);
                }
            } else {
                if (typeof keyUsages[symbolIterator] !== "function") {
                    throw new makeTypeError("keyUsages must be iterable");
                }
                for (const item of keyUsages) {
                    addUsage(item);
                }
            }
            if (!allowEmpty && out.length === 0) {
                throw webCryptoError("SyntaxError", `Key usages cannot be empty for ${algName}`);
            }
            return objectFreeze(out);
        }

        class CryptoKey {
            constructor(type, extractable, algorithm, usages, rawKey, token) {
                if (token !== kWebCryptoConstruct) {
                    throw new makeTypeError("Illegal constructor");
                }
                const slot = objectFreeze({
                    type: stringCoerce(type),
                    extractable: !!extractable,
                    algorithm: cloneWebKeyAlgorithm(algorithm),
                    usages: freezeUsagesCopy(usages),
                });
                weakMapSet(cryptoKeySlots, this, slot);
                weakMapSet(cryptoKeyRawBytes, this, rawKey);
                objectFreeze(this);
            }

            get type() {
                const slot = weakMapGet(cryptoKeySlots, this);
                if (!slot) throw new makeTypeError("Illegal invocation");
                return slot.type;
            }

            get extractable() {
                const slot = weakMapGet(cryptoKeySlots, this);
                if (!slot) throw new makeTypeError("Illegal invocation");
                return slot.extractable;
            }

            get algorithm() {
                const slot = weakMapGet(cryptoKeySlots, this);
                if (!slot) throw new makeTypeError("Illegal invocation");
                return cloneWebKeyAlgorithm(slot.algorithm);
            }

            get usages() {
                const slot = weakMapGet(cryptoKeySlots, this);
                if (!slot) throw new makeTypeError("Illegal invocation");
                return freezeUsagesCopy(slot.usages);
            }
        }

        for (const prop of ["type", "extractable", "algorithm", "usages"]) {
            const desc = getOwnPropertyDescriptor(CryptoKey.prototype, prop);
            if (desc) {
                objectDefineProperty(CryptoKey.prototype, prop, {
                    __proto__: null,
                    get: desc.get,
                    enumerable: true,
                    configurable: false,
                });
            }
        }

        function getCryptoKeySlot(key) {
            if (!key || typeof key !== "object") return undefined;
            return weakMapGet(cryptoKeySlots, key);
        }

        function getCryptoKeyRawBytes(key) {
            if (!key || typeof key !== "object") return undefined;
            return weakMapGet(cryptoKeyRawBytes, key);
        }

        function assertKeyBinding(key, usage, expectedAlgName) {
            const slot = getCryptoKeySlot(key);
            const rawKey = getCryptoKeyRawBytes(key);
            if (!slot || !rawKey) {
                throw webCryptoError("InvalidAccessError", "Invalid CryptoKey");
            }
            if (stringToUpperCase(slot.algorithm.name) !== expectedAlgName) {
                throw webCryptoError(
                    "InvalidAccessError",
                    `Key algorithm (${slot.algorithm.name}) does not match operation (${expectedAlgName})`,
                );
            }
            let supported = false;
            for (let i = 0; i < slot.usages.length; i++) {
                if (slot.usages[i] === usage) {
                    supported = true;
                    break;
                }
            }
            if (!supported) {
                throw webCryptoError("InvalidAccessError", `CryptoKey does not support usage: ${usage}`);
            }
            return { slot, rawKey };
        }

        function aesCipherName(mode, rawKey) {
            const bits = taByteLengthOf(rawKey) * 8;
            if (bits !== 128 && bits !== 192 && bits !== 256) {
                throw webCryptoError("DataError", `Invalid AES key length: ${bits} bits`);
            }
            return `aes-${bits}-${mode}`;
        }

        function webCryptoKeyAlgorithm(algName, algorithm, raw) {
            const rawLen = taByteLengthOf(raw);
            if (algName === "HMAC") {
                if (rawLen > MAX_HMAC_KEY_BYTES) throw webCryptoError("DataError", "HMAC key is too large");
                const hash = algorithm.hash;
                const length = ownOpt(algorithm, "length") ?? rawLen * 8;
                if (length <= (rawLen - 1) * 8 || length > rawLen * 8 || length === 0) {
                    throw webCryptoError("DataError", "HMAC length does not match the key material");
                }
                return objectFreeze({
                    name: algName,
                    hash,
                    length,
                });
            }
            if (isWebAes(algName)) {
                return objectFreeze({ name: algName, length: rawLen * 8 });
            }
            return objectFreeze({ name: algName });
        }

        function validateAesLengthBits(algorithm) {
            const len = typeof algorithm === "object" && algorithm !== null ? ownOpt(algorithm, "length") : undefined;
            if (len === undefined) throw new makeTypeError("AES length is required");
            if (len !== 128 && len !== 192 && len !== 256) {
                throw webCryptoError("OperationError", "AES key length must be 128, 192, or 256 bits");
            }
            return len;
        }

        function isWebAes(name) {
            return name === "AES-GCM" || name === "AES-CBC" || name === "AES-KW";
        }

        function normalizeWebKdf(algName, algorithm) {
            const hash = normalizeWebHashName(ownOpt(algorithm, "hash"));
            if (hash === "sha1") throw webCryptoError("NotSupportedError", `SHA-1 ${algName} is not supported`);
            const salt = webBufferSource(ownOpt(algorithm, "salt"));
            if (algName === "HKDF") return { hash, salt, info: webBufferSource(ownOpt(algorithm, "info")) };
            const iterations = ownOpt(algorithm, "iterations");
            if (iterations === undefined) throw new makeTypeError("PBKDF2 iterations is required");
            if (!numberIsInteger(iterations) || iterations <= 0 || iterations > 0xffffffff) {
                throw webCryptoError("OperationError", "iterations must be a positive 32-bit integer");
            }
            return { hash, salt, iterations };
        }

        function deriveRawKdfBytes(algName, params, rawKey, length) {
            if (!numberIsInteger(length) || length < 0 || length % 8 !== 0) {
                throw webCryptoError("OperationError", "Derived bit length must be a non-negative multiple of 8");
            }
            const keylen = length / 8;
            if (algName === "HKDF") {
                return webCryptoOperation(() => extended.hkdf(params.hash, rawKey, params.salt, params.info, keylen));
            }
            return webCryptoOperation(() => extended.pbkdf2(rawKey, params.salt, params.iterations, keylen, params.hash));
        }

        function importKeyInternal(algName, raw, algorithm, extractableBool, normalizedUsages) {
            if (isWebAes(algName)) {
                const bits = taByteLengthOf(raw) * 8;
                if (bits !== 128 && bits !== 192 && bits !== 256) {
                    throw webCryptoError("DataError", `Invalid AES key length: ${bits} bits`);
                }
            }
            const meta = webCryptoKeyAlgorithm(algName, algorithm, raw);
            return new CryptoKey(
                "secret",
                !!extractableBool,
                meta,
                normalizedUsages,
                raw,
                kWebCryptoConstruct,
            );
        }

        function webCryptoError(name, message) {
            return new webDomException(message, name);
        }

        function webCryptoOperation(fn) {
            try { return fn(); }
            catch (error) { throw webCryptoError("OperationError", error.message); }
        }

        function wrapWebAsymmetricError(operation, error) {
            const name = operation === "import" ? "DataError"
                : error.code === "ERR_CRYPTO_UNSUPPORTED_OPERATION" ? "NotSupportedError" : "OperationError";
            return webCryptoError(name, error.message);
        }

        function webAsymmetricOp(operation, options, key, data, extra) {
            try { return extended.asymmetricOp(operation, options, key, data, extra); }
            catch (error) { throw wrapWebAsymmetricError(operation, error); }
        }

        async function webAsymmetricOpAsync(operation, options, key, data, extra) {
            try { return await extended.asymmetricOpAsync(operation, options, key, data, extra); }
            catch (error) { throw wrapWebAsymmetricError(operation, error); }
        }

        function isEcCurve(name) {
            return name === "P-256" || name === "P-384" || name === "P-521";
        }

        function isWebRsa(name) {
            return name === "RSASSA-PKCS1-V1_5" || name === "RSA-PSS" || name === "RSA-OAEP";
        }

        function isWebAsymmetric(name) {
            return isWebRsa(name) || name === "ECDSA" || name === "ECDH" || name === "ED25519" || name === "X25519";
        }

        function webAsymmetricSpec(name, algorithm) {
            if (isWebRsa(name)) {
                return { kind: "rsa", hash: normalizeWebHashAlgDict(ownOpt(algorithm, "hash")) };
            }
            if (name === "ECDSA" || name === "ECDH") {
                const kind = ownOpt(algorithm, "namedCurve");
                if (typeof kind !== "string") throw new makeTypeError("namedCurve is required");
                if (!isEcCurve(kind)) throw webCryptoError("NotSupportedError", "Unsupported named curve");
                return { kind };
            }
            return { kind: name === "ED25519" ? "Ed25519" : "X25519" };
        }

        function webAsymmetricUsages(name, type) {
            if (name === "ECDH" || name === "X25519") return type === "private" ? ["deriveBits", "deriveKey"] : [];
            if (name === "RSA-OAEP") return type === "private" ? ["decrypt", "unwrapKey"] : ["encrypt", "wrapKey"];
            return type === "private" ? ["sign"] : ["verify"];
        }

        function webKeyPairUsages(name) {
            const allowed = [];
            const priv = webAsymmetricUsages(name, "private");
            const pub = webAsymmetricUsages(name, "public");
            for (let i = 0; i < priv.length; i++) defineDataProp(allowed, allowed.length, priv[i]);
            for (let i = 0; i < pub.length; i++) defineDataProp(allowed, allowed.length, pub[i]);
            return allowed;
        }

        function normalizeWebKeyTarget(name, algorithm) {
            if (isWebAsymmetric(name)) return webAsymmetricSpec(name, algorithm);
            if (name === "HMAC") {
                const hash = normalizeWebHashAlgDict(ownOpt(algorithm, "hash"));
                const length = ownOpt(algorithm, "length");
                if (length !== undefined && (!numberIsInteger(length) || length < 0 || length > 0xffffffff)) {
                    throw new makeTypeError("Invalid HMAC length");
                }
                return { __proto__: null, hash, length };
            }
            return { __proto__: null };
        }

        function webKeyLength(name, algorithm, target) {
            if (isWebAes(name)) return validateAesLengthBits(algorithm);
            if (name === "HMAC") {
                const bits = target.length ?? (target.hash.name === "SHA-384" || target.hash.name === "SHA-512" ? 1024 : 512);
                if (bits === 0) throw webCryptoError("OperationError", "HMAC length must be positive");
                if (bits > MAX_HMAC_KEY_BYTES * 8) throw webCryptoError("OperationError", "HMAC key is too large");
                return bits;
            }
            if (name === "HKDF" || name === "PBKDF2") return null;
            throw webCryptoError("NotSupportedError", `Unsupported derived key algorithm: ${name}`);
        }

        function makeAsymmetricCryptoKey(bytes, info, name, extractable, keyUsages, spec) {
            if (!isWebAsymmetric(name)) throw webCryptoError("NotSupportedError", "Expected an asymmetric algorithm");
            if (info.kind !== spec.kind) throw webCryptoError("DataError", "Key does not match the algorithm");
            let meta = { name: name === "RSASSA-PKCS1-V1_5" ? "RSASSA-PKCS1-v1_5" : name === "ED25519" ? "Ed25519" : name };
            if (spec.kind === "rsa") {
                const exponent = info.details.publicExponent;
                const publicExponent = new makeUint8Array(exponent === 3 ? 1 : 3);
                publicExponent[0] = exponent === 3 ? 3 : 1;
                if (exponent !== 3) publicExponent[2] = 1;
                meta = { ...meta, hash: spec.hash, modulusLength: info.details.modulusLength,
                    publicExponent };
            } else if (isEcCurve(spec.kind)) meta.namedCurve = spec.kind;
            const usages = normalizeKeyUsages(name, keyUsages, extractable, false,
                webAsymmetricUsages(name, info.type), info.type === "public");
            return new CryptoKey(info.type, extractable, meta, usages, bytes, kWebCryptoConstruct);
        }

        async function generateAsymmetricCryptoKeyPair(name, algorithm, extractable, keyUsages) {
            const spec = webAsymmetricSpec(name, algorithm);
            const privAllowed = webAsymmetricUsages(name, "private");
            const params = { kind: spec.kind };
            if (spec.kind === "rsa") {
                const e = webBufferSource(ownOpt(algorithm, "publicExponent"));
                const bits = ownOpt(algorithm, "modulusLength");
                if (bits === undefined) throw new makeTypeError("RSA modulusLength is required");
                const extent = taByteLengthOf(e);
                if (extent > maxEncodedCryptoKey) throw webCryptoError("OperationError", "RSA publicExponent is too large");
                let start = 0;
                while (start < extent && e[start] === 0) start++;
                const len = extent - start;
                params.exponent = len === 1 && e[start] === 3 ? 3
                    : len === 3 && e[start] === 1 && e[start + 1] === 0 && e[start + 2] === 1 ? 65537 : 0;
                params.bits = bits;
            }
            const usages = normalizeKeyUsages(name, keyUsages, extractable, true, webKeyPairUsages(name));
            const priv = [];
            const pub = [];
            for (let i = 0; i < usages.length; i++) {
                const target = listHas(privAllowed, usages[i]) ? priv : pub;
                defineDataProp(target, target.length, usages[i]);
            }
            if (priv.length === 0) throw webCryptoError("SyntaxError", "Private key usages cannot be empty");
            const { bytes: privateBytes } = await webAsymmetricOpAsync("generate", params);
            try {
                const publicBytes = webAsymmetricOp("public", null, privateBytes);
                const publicKey = makeAsymmetricCryptoKey(publicBytes, extended.inspectAsymmetric(publicBytes), name, true, pub, spec);
                const privateKey = makeAsymmetricCryptoKey(privateBytes, extended.inspectAsymmetric(privateBytes), name, extractable, priv, spec);
                return { __proto__: null, pair: { privateKey, publicKey } };
            } catch (error) {
                typedArrayFill(privateBytes, 0);
                throw error;
            }
        }

        function webBufferSource(input) {
            const view = readViewSlice(input) ?? (isRealArrayBuffer(input) ? new makeUint8Array(input) : null);
            if (view === null) throw new makeTypeError("Expected a BufferSource");
            if (taByteLengthOf(view) > MAX_TO_BYTES) throw webCryptoError("OperationError", "BufferSource is too large");
            return view;
        }

        function webJwkAlgorithm(slot, importing = false) {
            const name = normalizeWebAlgName(slot.algorithm);
            const hash = slot.algorithm.hash && normalizeWebHashName(slot.algorithm.hash);
            const size = hash && stringReplace(hash, "sha", "");
            if (name === "RSASSA-PKCS1-V1_5") return `RS${size}`;
            if (name === "RSA-PSS") return `PS${size}`;
            if (name === "RSA-OAEP") return size === "1" ? "RSA-OAEP" : `RSA-OAEP-${size}`;
            if (name === "ECDSA" && importing) return slot.algorithm.namedCurve === "P-521" ? "ES512" : slot.algorithm.namedCurve === "P-384" ? "ES384" : "ES256";
            if (name === "ED25519") return "Ed25519";
            if (name === "HMAC") {
                if (hash === "sha1") throw webCryptoError("NotSupportedError", "SHA-1 HMAC has no JWK algorithm");
                return `HS${size}`;
            }
            if (name === "AES-GCM") return `A${slot.algorithm.length}GCM`;
            if (name === "AES-CBC") return `A${slot.algorithm.length}CBC`;
            if (name === "AES-KW") return `A${slot.algorithm.length}KW`;
            return undefined;
        }

        function listHas(list, value) {
            for (let i = 0; i < list.length; i++) if (list[i] === value) return true;
            return false;
        }

        function validateWebJwk(jwk, key) {
            const slot = getCryptoKeySlot(key);
            const alg = ownOpt(jwk, "alg");
            const ext = ownOpt(jwk, "ext");
            const keyOps = ownOpt(jwk, "key_ops");
            const use = ownOpt(jwk, "use");
            const name = normalizeWebAlgName(slot.algorithm);
            const allowed = isWebAsymmetric(name) ? webAsymmetricUsages(name, slot.type)
                : ownOpt(WEB_CRYPTO_ALG_POLICY, name).allowedUsages;
            const expectedUse = name === "HMAC" || name === "ECDSA" || name === "ED25519"
                || name === "RSASSA-PKCS1-V1_5" || name === "RSA-PSS" ? "sig" : "enc";
            if ((ext !== undefined && (typeof ext !== "boolean" || (!ext && slot.extractable)))
                || (alg !== undefined && alg !== webJwkAlgorithm(slot, true) && !(name === "ED25519" && alg === "EdDSA"))
                || (use !== undefined && slot.usages.length && use !== expectedUse)) {
                throw webCryptoError("DataError", "JWK attributes do not match the requested key");
            }
            if (keyOps !== undefined) {
                if (!arrayIsArray(keyOps) || keyOps.length > 8) throw webCryptoError("DataError", "Invalid JWK key_ops");
                const ops = new makeSet();
                for (let i = 0; i < keyOps.length; i++) {
                    if (!hasOwn(keyOps, i)) throw webCryptoError("DataError", "Missing JWK key_ops entry");
                    const op = keyOps[i];
                    const supported = isWebAsymmetric(name) ? listHas(allowed, op) : setHas(allowed, op);
                    if (!supported || setHas(ops, op)) throw webCryptoError("DataError", "Invalid JWK key_ops");
                    setAdd(ops, op);
                }
                for (let i = 0; i < slot.usages.length; i++) {
                    if (!setHas(ops, slot.usages[i])) throw webCryptoError("DataError", "JWK key_ops excludes requested usage");
                }
            }
        }

        function importAsymmetricCryptoKey(format, keyData, name, spec, extractable, usages) {
            if (format !== "jwk" && format !== "raw" && format !== "spki" && format !== "pkcs8") {
                throw webCryptoError("NotSupportedError", "Unsupported asymmetric key format");
            }
            if (format === "raw" && spec.kind === "rsa") throw webCryptoError("NotSupportedError", "RSA raw format is not supported");
            let input;
            if (format === "jwk") {
                try { input = extended.encodedJwk(keyData); } catch (_) { throw webCryptoError("DataError", "Invalid JWK"); }
            } else input = webBufferSource(keyData);
            let bytes;
            try {
                bytes = webAsymmetricOp("import", { format, kind: spec.kind }, input);
                const key = makeAsymmetricCryptoKey(bytes, extended.inspectAsymmetric(bytes), name, extractable, usages, spec);
                if (format === "jwk") validateWebJwk(keyData, key);
                return key;
            } catch (error) {
                if (bytes !== undefined) typedArrayFill(bytes, 0);
                throw error;
            } finally {
                if (format === "jwk") typedArrayFill(input, 0);
            }
        }

        function importSymmetricJwk(jwk, name) {
            if (name === "HKDF" || name === "PBKDF2") throw webCryptoError("NotSupportedError", "KDF keys require raw format");
            if (!jwk || typeof jwk !== "object" || ownOpt(jwk, "kty") !== "oct") throw webCryptoError("DataError", "Expected an oct JWK");
            const k = ownOpt(jwk, "k");
            if (typeof k !== "string" || k.length > maxEncodedCryptoKey) throw webCryptoError("DataError", "Invalid JWK key bytes");
            const raw = extended.decodeBytes(k, "base64url");
            if (extended.encodeBytes(raw, "base64url") !== k) {
                typedArrayFill(raw, 0);
                throw webCryptoError("DataError", "Invalid JWK key encoding");
            }
            return raw;
        }

        function importWebCryptoKey(format, keyData, name, target, extractable, usages) {
            if (isWebAsymmetric(name)) return importAsymmetricCryptoKey(format, keyData, name, target, extractable, usages);
            if (format !== "raw" && format !== "jwk") {
                throw webCryptoError("NotSupportedError", `Key format ${format} is not supported`);
            }
            if (format === "jwk" && name === "HMAC" && target.hash.name === "SHA-1") {
                throw webCryptoError("NotSupportedError", "SHA-1 HMAC has no JWK algorithm");
            }
            const input = format === "jwk" ? importSymmetricJwk(keyData, name) : webBufferSource(keyData);
            if (name === "HMAC" && taByteLengthOf(input) > MAX_HMAC_KEY_BYTES) {
                if (format === "jwk") typedArrayFill(input, 0);
                throw webCryptoError("DataError", "HMAC key is too large");
            }
            const raw = format === "jwk" ? input : copyBytes(input);
            try {
                const key = importKeyInternal(name, raw, target, extractable, usages);
                if (format === "jwk") validateWebJwk(keyData, key);
                return key;
            } catch (error) {
                typedArrayFill(raw, 0);
                throw error;
            }
        }

        function cryptoKeyFromSecretMaterial(bytes, name, target, extractable, usages, source) {
            if (source !== undefined) {
                if (name !== source.algorithm.name ||
                    (name === "HMAC" && (target.hash.name !== source.algorithm.hash.name ||
                        (target.length !== undefined && target.length !== source.algorithm.length)))) {
                    throw webCryptoError("InvalidAccessError", "Cannot change the original CryptoKey algorithm");
                }
                for (let i = 0; i < usages.length; i++) {
                    if (!listHas(source.usages, usages[i])) {
                        throw webCryptoError("InvalidAccessError", "Cannot widen the original CryptoKey usages");
                    }
                }
                if (name === "HMAC") target.length = source.algorithm.length;
            }
            return importWebCryptoKey("raw", bytes, name, target, extractable, usages);
        }

        function webSignatureOptions(name, algorithm) {
            if (name === "ECDSA") return { hash: normalizeWebHashName(ownOpt(algorithm, "hash")) };
            const result = { __proto__: null };
            if (name === "RSA-PSS") {
                const salt = ownOpt(algorithm, "saltLength");
                if (!numberIsInteger(salt) || salt < 0 || salt > 0xffffffff) throw new makeTypeError("Invalid RSA-PSS saltLength");
                result.saltLength = salt;
            }
            return result;
        }

        async function webAsymmetricSignature(name, algorithm, key, data, signature, verify) {
            if (name !== "ECDSA" && name !== "ED25519" && name !== "RSA-PSS" && name !== "RSASSA-PKCS1-V1_5") {
                throw webCryptoError("NotSupportedError", "Unsupported signature algorithm");
            }
            const params = webSignatureOptions(name, algorithm);
            const { slot, rawKey } = assertKeyBinding(key, verify ? "verify" : "sign", name);
            if (isWebRsa(name)) {
                params.hash = normalizeWebHashName(slot.algorithm.hash);
                params.padding = name === "RSA-PSS" ? "pss" : "pkcs1";
            }
            const { bytes: result } = await webAsymmetricOpAsync(verify ? "verify" : "sign", params, rawKey, webBufferSource(data),
                verify ? webBufferSource(signature) : emptyCryptoBytes);
            return verify ? result[0] === 1 : toArrayBufferCopy(result);
        }

        function webRsaOaep(algorithm, key, data, usage, encrypt) {
            const labelOption = ownOpt(algorithm, "label");
            const label = labelOption === undefined ? emptyCryptoBytes : webBufferSource(labelOption);
            const { slot, rawKey } = assertKeyBinding(key, usage, "RSA-OAEP");
            const params = { padding: "oaep", hash: normalizeWebHashName(slot.algorithm.hash) };
            return webAsymmetricOpAsync(encrypt ? "encrypt" : "decrypt", params, rawKey, webBufferSource(data), label);
        }

        async function deriveAsymmetricBytes(name, algorithm, key, usage, length) {
            const peer = ownOpt(algorithm, "public");
            if (peer === undefined) throw new makeTypeError("public key is required");
            const { rawKey, slot } = assertKeyBinding(key, usage, name);
            const info = getCryptoKeySlot(peer);
            if (!info || info.type !== "public" || normalizeWebAlgName(info.algorithm) !== name
                || info.algorithm.namedCurve !== slot.algorithm.namedCurve) {
                throw webCryptoError("InvalidAccessError", "Peer public key does not match the private key");
            }
            if (length != null && (!numberIsInteger(length) || length < 0)) {
                throw webCryptoError("OperationError", "Invalid derived bit length");
            }
            const result = await webAsymmetricOpAsync("derive", null, rawKey, emptyCryptoBytes, getCryptoKeyRawBytes(peer));
            if (length == null) return result;
            const secret = result.bytes;
            const available = taByteLengthOf(secret);
            if (length > available * 8) {
                typedArrayFill(secret, 0);
                throw webCryptoError("OperationError", "Invalid derived bit length");
            }
            const size = (length + 7) >>> 3;
            const remainder = length % 8;
            if (remainder !== 0) secret[size - 1] &= 0xff << (8 - remainder);
            // Wipe the discarded suffix too, not just the view returned to the caller.
            typedArrayFill(secret, 0, size);
            return { __proto__: null, bytes: new makeUint8Array(taBufferOf(secret), taByteOffsetOf(secret), size) };
        }

        function normalizeWebCipher(algorithm, usage) {
            const name = normalizeWebAlgName(algorithm);
            if (name === "RSA-OAEP") return { name, label: ownOpt(algorithm, "label") };
            if (name === "AES-KW" && (usage === "wrapKey" || usage === "unwrapKey")) return { name };
            if (name !== "AES-GCM" && name !== "AES-CBC") {
                throw webCryptoError("NotSupportedError", `Unsupported ${usage} algorithm: ${name}`);
            }
            const result = { __proto__: null, name, iv: webBufferSource(ownOpt(algorithm, "iv")) };
            if (name === "AES-GCM") {
                const aad = ownOpt(algorithm, "additionalData");
                result.aad = aad === undefined ? undefined : webBufferSource(aad);
                const tagLength = ownOpt(algorithm, "tagLength") ?? 128;
                if (!numberIsInteger(tagLength)
                    || (tagLength !== 32 && tagLength !== 64 && tagLength !== 96 && tagLength !== 104
                        && tagLength !== 112 && tagLength !== 120 && tagLength !== 128)) {
                    throw webCryptoError("OperationError", "Invalid AES-GCM tagLength");
                }
                result.tagLength = tagLength;
            }
            return result;
        }

        function webCipherBytes(params, key, input, usage) {
            // Keep plaintext in an internal envelope until it is imported or
            // deliberately copied into the caller-visible decrypt() result.
            const encrypt = usage === "encrypt" || usage === "wrapKey";
            const { name } = params;
            if (name === "RSA-OAEP") return webRsaOaep(params, key, input, usage, encrypt);
            const { rawKey } = assertKeyBinding(key, usage, name);
            const bytes = webBufferSource(input);
            if (name === "AES-KW") {
                return { __proto__: null, bytes: webAsymmetricOp(encrypt ? "aesKwWrap" : "aesKwUnwrap", null, rawKey, bytes) };
            }
            const gcm = name === "AES-GCM";
            let data = bytes;
            let tag;
            if (gcm && !encrypt) {
                const tagBytes = params.tagLength / 8;
                const size = taByteLengthOf(bytes);
                if (size < tagBytes) throw webCryptoError("OperationError", "Ciphertext too short");
                const buffer = taBufferOf(bytes);
                const offset = taByteOffsetOf(bytes);
                data = new makeUint8Array(buffer, offset, size - tagBytes);
                tag = new makeUint8Array(buffer, offset + size - tagBytes, tagBytes);
            }
            const result = webCryptoOperation(() => {
                const tagBytes = gcm ? params.tagLength / 8 : 16;
                let handle;
                let updated;
                try {
                    handle = extended.cipherCreate(encrypt, aesCipherName(gcm ? "gcm" : "cbc", rawKey), rawKey, params.iv, true, tagBytes);
                    if (gcm && params.aad !== undefined) extended.cipherSetAad(handle, params.aad);
                    if (tag !== undefined) extended.cipherSetTag(handle, tag);
                    updated = extended.cipherUpdate(handle, data);
                    const finished = extended.cipherFinal(handle);
                    const finishedData = ownOpt(finished, "data") ?? finished;
                    const updatedBytes = updated && updated.length > 0 ? updated : null;
                    if (updatedBytes !== null && finishedData && finishedData.length > 0) {
                        const combined = new makeUint8Array(updatedBytes.length + finishedData.length);
                        typedArraySet(combined, updatedBytes, 0);
                        typedArraySet(combined, finishedData, updatedBytes.length);
                        return { __proto__: null, data: combined, authTag: ownOpt(finished, "authTag") };
                    }
                    if (updatedBytes !== null && (!finishedData || finishedData.length === 0)) {
                        return { __proto__: null, data: updatedBytes, authTag: ownOpt(finished, "authTag") };
                    }
                    return finished;
                } catch (err) {
                    // Wipe any unauthenticated plaintext emitted by update
                    // before rethrowing so it never escapes on failure.
                    if (updated !== undefined && updated !== null) {
                        try { typedArrayFill(updated, 0); } catch {}
                    }
                    if (handle !== undefined) {
                        try { extended.cipherFinal(handle); } catch {}
                    }
                    throw err;
                }
            });
            const output = ownOpt(result, "data") ?? result;
            const authTag = gcm && encrypt ? ownOpt(result, "authTag") : undefined;
            if (!authTag) return { __proto__: null, bytes: output };
            const outputLen = taByteLengthOf(output);
            const combined = new makeUint8Array(outputLen + taByteLengthOf(authTag));
            typedArraySet(combined, output);
            typedArraySet(combined, authTag, outputLen);
            return { __proto__: null, bytes: combined };
        }

        class SubtleCrypto {
            constructor(token) {
                if (token !== kWebCryptoConstruct) {
                    throw new makeTypeError("Illegal constructor");
                }
            }

            async digest(algorithm, data) {
                const alg = normalizeWebHashName(algorithm);
                if (alg === "sha1") throw webCryptoError("NotSupportedError", "SHA-1 digest is not supported");
                const bytes = webBufferSource(data);
                return webCryptoOperation(() => exportOwnedCryptoBytes(host.digest(alg, bytes)));
            }

            async importKey(format, keyData, algorithm, extractable, keyUsages) {
                const algName = normalizeWebAlgName(algorithm);
                if (algName !== "HMAC" || format !== "raw") requireExtended();
                const extractableBool = !!extractable;
                const target = normalizeWebKeyTarget(algName, algorithm);
                const isAsymmetric = isWebAsymmetric(algName);
                const usages = normalizeKeyUsages(algName, keyUsages, extractableBool, false,
                    isAsymmetric ? webKeyPairUsages(algName) : undefined, isAsymmetric);
                return importWebCryptoKey(format, keyData, algName, target, extractableBool, usages);
            }

            async exportKey(format, key) {
                return this.#exportKey(format, key);
            }

            #exportKey(format, key) {
                const slot = getCryptoKeySlot(key);
                const rawKey = getCryptoKeyRawBytes(key);
                if (!slot || !rawKey || !slot.extractable) {
                    throw webCryptoError("InvalidAccessError", "Key is not extractable");
                }
                if (format === "jwk") {
                    requireExtended();
                    const alg = webJwkAlgorithm(slot);
                    let jwk;
                    if (slot.type === "secret") jwk = { kty: "oct", k: extended.encodeBytes(rawKey, "base64url") };
                    else {
                        const exported = webAsymmetricOp("export", { format }, rawKey);
                        try { jwk = extended.asymmetricJson(exported); }
                        finally { typedArrayFill(exported, 0); }
                    }
                    if (alg !== undefined) defineDataProp(jwk, "alg", alg);
                    defineDataProp(jwk, "ext", true);
                    defineDataProp(jwk, "key_ops", freezeUsagesCopy(slot.usages));
                    return jwk;
                }
                if (format === "raw" && slot.type === "secret") return toArrayBufferCopy(rawKey);
                if ((format === "pkcs8" && slot.type === "private")
                    || ((format === "spki" || format === "raw") && slot.type === "public")) {
                    return exportOwnedCryptoBytes(webAsymmetricOp("export", { format }, rawKey));
                }
                throw webCryptoError("InvalidAccessError", "Export format does not match the key");
            }

            async generateKey(algorithm, extractable, keyUsages) {
                requireExtended();
                const algName = normalizeWebAlgName(algorithm);
                const extractableBool = !!extractable;
                if (isWebAsymmetric(algName)) {
                    return (await generateAsymmetricCryptoKeyPair(algName, algorithm, extractableBool, keyUsages)).pair;
                }
                const target = normalizeWebKeyTarget(algName, algorithm);
                const bits = algName === "HMAC" || isWebAes(algName) ? webKeyLength(algName, algorithm, target) : 0;
                const usages = normalizeKeyUsages(algName, keyUsages, extractableBool, true);
                const raw = webCryptoOperation(() => host.randomBytes(mathTrunc((bits + 7) / 8)));
                if (bits % 8 !== 0) raw[taByteLengthOf(raw) - 1] &= 0xff << (8 - bits % 8);
                return importKeyInternal(algName, raw, target, extractableBool, usages);
            }

            async sign(algorithm, key, data) {
                const algName = normalizeWebAlgName(algorithm);
                if (extended && isWebAsymmetric(algName)) return webAsymmetricSignature(algName, algorithm, key, data, undefined, false);
                if (algName !== "HMAC") {
                    throw webCryptoError("NotSupportedError", `Unsupported sign algorithm: ${algName}`);
                }
                const { slot, rawKey } = assertKeyBinding(key, "sign", "HMAC");
                const hashAlg = normalizeWebHashName(slot.algorithm.hash);
                const bytes = webBufferSource(data);
                return webCryptoOperation(() => exportOwnedCryptoBytes(host.hmac(hashAlg, rawKey, bytes)));
            }

            async verify(algorithm, key, signature, data) {
                const algName = normalizeWebAlgName(algorithm);
                if (extended && isWebAsymmetric(algName)) return webAsymmetricSignature(algName, algorithm, key, data, signature, true);
                if (algName !== "HMAC") {
                    throw webCryptoError("NotSupportedError", `Unsupported verify algorithm: ${algName}`);
                }
                const { slot, rawKey } = assertKeyBinding(key, "verify", "HMAC");
                const hashAlg = normalizeWebHashName(slot.algorithm.hash);
                const bytes = webBufferSource(data);
                const actual = webBufferSource(signature);
                return webCryptoOperation(() => host.verifyHmac(hashAlg, rawKey, bytes, actual));
            }

            async encrypt(algorithm, key, data) {
                requireExtended();
                const params = normalizeWebCipher(algorithm, "encrypt");
                return exportOwnedCryptoBytes((await webCipherBytes(params, key, data, "encrypt")).bytes);
            }

            async decrypt(algorithm, key, data) {
                requireExtended();
                const params = normalizeWebCipher(algorithm, "decrypt");
                return exportOwnedCryptoBytes((await webCipherBytes(params, key, data, "decrypt")).bytes);
            }

            async deriveBits(algorithm, baseKey, length) {
                requireExtended();
                const algName = normalizeWebAlgName(algorithm);
                if (algName === "ECDH" || algName === "X25519") {
                    const { bytes } = await deriveAsymmetricBytes(algName, algorithm, baseKey, "deriveBits", length);
                    return exportOwnedCryptoBytes(bytes);
                }
                if (algName !== "HKDF" && algName !== "PBKDF2") {
                    throw webCryptoError("NotSupportedError", `Unsupported deriveBits algorithm: ${algName}`);
                }
                const params = normalizeWebKdf(algName, algorithm);
                const { rawKey } = assertKeyBinding(baseKey, "deriveBits", algName);
                return exportOwnedCryptoBytes(deriveRawKdfBytes(algName, params, rawKey, length));
            }

            async deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
                requireExtended();
                const algName = normalizeWebAlgName(algorithm);
                const asymmetric = algName === "ECDH" || algName === "X25519";
                if (!asymmetric && algName !== "HKDF" && algName !== "PBKDF2") {
                    throw webCryptoError("NotSupportedError", `Unsupported deriveKey algorithm: ${algName}`);
                }
                const params = asymmetric ? algorithm : normalizeWebKdf(algName, algorithm);
                const derivedAlg = normalizeWebAlgName(derivedKeyType);
                const target = normalizeWebKeyTarget(derivedAlg, derivedKeyType);
                const length = webKeyLength(derivedAlg, derivedKeyType, target);
                const extractableBool = !!extractable;
                const normalizedUsages = normalizeKeyUsages(derivedAlg, keyUsages, extractableBool, false);
                let derived;
                if (asymmetric) {
                    derived = (await deriveAsymmetricBytes(algName, params, baseKey, "deriveKey", length)).bytes;
                } else {
                    const { rawKey } = assertKeyBinding(baseKey, "deriveKey", algName);
                    derived = deriveRawKdfBytes(algName, params, rawKey, length);
                }
                try { return importWebCryptoKey("raw", derived, derivedAlg, target, extractableBool, normalizedUsages); }
                finally { typedArrayFill(derived, 0); }
            }

            async wrapKey(format, key, wrappingKey, wrapAlgorithm) {
                requireExtended();
                const params = normalizeWebCipher(wrapAlgorithm, "wrapKey");
                const exported = this.#exportKey(format, key);
                const data = format === "jwk" ? extended.decodeBytes(serializeWrappedJwk(exported), "utf8") : new makeUint8Array(exported);
                let padded = data;
                try {
                    if (format === "jwk" && params.name === "AES-KW") {
                        const length = taByteLengthOf(data);
                        if (length % 8 !== 0) {
                            padded = new makeUint8Array(length + (8 - length % 8));
                            typedArraySet(padded, data);
                            typedArrayFill(padded, 0x20, length);
                        }
                    }
                    return exportOwnedCryptoBytes((await webCipherBytes(params, wrappingKey, padded, "wrapKey")).bytes);
                } finally {
                    typedArrayFill(data, 0);
                    if (padded !== data) typedArrayFill(padded, 0);
                }
            }

            async unwrapKey(format, wrappedKey, unwrappingKey, unwrapAlgorithm, unwrappedKeyAlgorithm, extractable, keyUsages) {
                requireExtended();
                const params = normalizeWebCipher(unwrapAlgorithm, "unwrapKey");
                const name = normalizeWebAlgName(unwrappedKeyAlgorithm);
                const target = normalizeWebKeyTarget(name, unwrappedKeyAlgorithm);
                const isAsymmetric = isWebAsymmetric(name);
                const extractableBool = !!extractable;
                const usages = normalizeKeyUsages(name, keyUsages, extractableBool, false,
                    isAsymmetric ? webKeyPairUsages(name) : undefined, isAsymmetric);
                const { bytes } = await webCipherBytes(params, unwrappingKey, wrappedKey, "unwrapKey");
                try {
                    let data = bytes;
                    if (format === "jwk") {
                        try { data = extended.asymmetricJson(bytes); }
                        catch (_) { throw webCryptoError("DataError", "Invalid wrapped JWK"); }
                    }
                    return importWebCryptoKey(format, data, name, target, extractableBool, usages);
                } finally {
                    typedArrayFill(bytes, 0);
                }
            }
        }

        function serializeWrappedJwk(jwk) {
            const plain = objectCreate(null);
            const fields = objectKeys(jwk);
            for (let i = 0; i < fields.length; i++) {
                const name = fields[i];
                if (name !== "key_ops") plain[name] = jwk[name];
            }
            const ops = [];
            objectDefineProperty(ops, "toJSON", { __proto__: null, value: undefined });
            for (let i = 0; i < jwk.key_ops.length; i++) defineDataProp(ops, i, jwk.key_ops[i]);
            plain.key_ops = ops;
            return stringifyCryptoJson(plain);
        }

        const subtleCryptoInstance = objectFreeze(new SubtleCrypto(kWebCryptoConstruct));

        class Crypto {
            constructor(token) {
                if (token !== kWebCryptoConstruct) {
                    throw new makeTypeError("Illegal constructor");
                }
                defineDataProp(this, "subtle", subtleCryptoInstance);
            }

            randomUUID() {
                const random = host.randomBytes(16);
                random[6] = (random[6] & 0x0f) | 0x40;
                random[8] = (random[8] & 0x3f) | 0x80;
                const hex = "0123456789abcdef";
                let uuid = "";
                for (let i = 0; i < 16; i++) {
                    if (i === 4 || i === 6 || i === 8 || i === 10) uuid += "-";
                    uuid += hex[random[i] >> 4] + hex[random[i] & 15];
                }
                return uuid;
            }

            getRandomValues(typedArray) {
                const tag = taTagOf(typedArray);
                const view = readViewSlice(typedArray);
                if (view === null) throw new makeTypeError("Expected an ArrayBufferView");
                if (tag === undefined || tag === "Float16Array" || tag === "Float32Array" || tag === "Float64Array") {
                    throw webCryptoError("TypeMismatchError", "Expected an integer TypedArray");
                }
                const byteLen = taByteLengthOf(view);
                if (byteLen > 65536) {
                    throw webCryptoError("QuotaExceededError", "Byte length exceeds 65536");
                }
                if (byteLen > 0) {
                    typedArraySet(view, host.randomBytes(byteLen));
                }
                return typedArray;
            }
        }

        const webcryptoMod = objectFreeze(new Crypto(kWebCryptoConstruct));

        return { Crypto, CryptoKey, SubtleCrypto, webcryptoMod, bindWebDomException,
            getCryptoKeySlot, getCryptoKeyRawBytes, normalizeWebAlgName, normalizeWebKeyTarget,
            normalizeKeyUsages, cryptoKeyFromSecretMaterial, makeAsymmetricCryptoKey };
    }
