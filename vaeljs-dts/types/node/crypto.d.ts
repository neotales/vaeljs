/**
 * Node-compatible cryptographic hashes, HMACs, CSPRNG, PBKDF2, and constant-time comparison.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * Supported digest algorithms are `"sha256"`, `"sha384"`, and `"sha512"`
 * (case-insensitive). Legacy algorithms such as MD5 are intentionally
 * rejected with `ERR_CRYPTO_HASH_UNKNOWN` / `ERR_CRYPTO_INVALID_DIGEST`;
 * SHA-1 is accepted only for HMAC (`getHashes()` lists it as HMAC-only).
 *
 * @example
 * ```ts
 * import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
 *
 * const digest = createHash("sha256").update("hello").digest("hex");
 * const mac = createHmac("sha256", "secret").update("hello").digest();
 * const token = randomBytes(16);
 * console.log(digest, mac.byteLength, token.byteLength);
 * console.log(timingSafeEqual(mac, mac));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:crypto" {
  /**
   * Supported digest output encodings.
   *
   * @since 0.0.0-alpha.0
   */
  export type DigestEncoding = "hex" | "base64" | "base64url" | "latin1" | "binary";

  /** HMAC algorithms. SHA-1 is available only for legacy MAC interoperability. */
  export type HmacAlgorithm = "sha1" | "sha256" | "sha384" | "sha512" | (string & {});

  /** WebCrypto HMAC hashes. SHA-1 HMAC keys have no supported JWK representation. */
  export type WebCryptoHmacHash = "SHA-1" | "SHA-256" | "SHA-384" | "SHA-512";
  /**
   * Binary or string input accepted by `Hash`, `Hmac`, and `pbkdf2Sync`.
   *
   * @since 0.0.0-alpha.0
   */
  export type BinaryLike = string | Uint8Array | ArrayBufferView;

  /**
   * Incremental cryptographic hash object returned by `createHash`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Hash {
    /**
     * Update hash content with `data`.
     *
     * May be called repeatedly before `digest()`. Digest state is O(1)
     * memory (1 TiB cumulative sanity bound). Fails after `digest()`.
     *
     * @param data Input bytes or string to feed into the hash state.
     * @param inputEncoding Encoding used when `data` is a string (default `"utf8"`).
     * @returns `this` for method chaining.
     * @throws {Error} if `digest()` was already called.
     * @throws {TypeError} when `data` has an invalid type or `inputEncoding` is unknown (`ERR_UNKNOWN_ENCODING`).
     * @example
     * ```ts
     * import { createHash } from "node:crypto";
     *
     * const h = createHash("sha256");
     * h.update("part-1").update("part-2");
     * console.log(h.digest("hex"));
     * ```
     * @since 0.0.0-alpha.0
     */
    update(data: BinaryLike, inputEncoding?: string): this;
    /**
     * Compute raw digest bytes.
     *
     * Finalizes the hash state; subsequent `update()` or `digest()` calls throw.
     *
     * @returns Raw digest bytes as a `Buffer` (`Uint8Array` subclass).
     * @throws {Error} if `digest()` was already called.
     * @example
     * ```ts
     * import { createHash } from "node:crypto";
     *
     * const raw = createHash("sha256").update("hello").digest();
     * console.log(raw.byteLength); // 32
     * ```
     * @example
     * ```ts
     * import { createHash } from "node:crypto";
     *
     * const hex = createHash("sha256").update("hello").digest("hex");
     * console.log(hex.length); // 64
     * ```
     * @since 0.0.0-alpha.0
     */
    digest(): Uint8Array;
    /**
     * Compute encoded digest string.
     *
     * Finalizes the hash state; subsequent `update()` or `digest()` calls throw.
     *
     * @param encoding Output string encoding (`"hex"`, `"base64"`, `"base64url"`, `"latin1"`, or `"binary"`).
     * @returns Encoded digest string.
     * @throws {Error} if `digest()` was already called.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
     * @since 0.0.0-alpha.0
     */
    digest(encoding: DigestEncoding): string;
  }

  /**
   * Incremental cryptographic HMAC object returned by `createHmac`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Hmac {
    /**
     * Update HMAC content with `data`.
     *
     * May be called repeatedly before `digest()`. HMAC state is O(1)
     * memory (1 TiB cumulative sanity bound). Fails after `digest()`.
     *
     * @param data Input bytes or string to authenticate.
     * @param inputEncoding Encoding used when `data` is a string (default `"utf8"`).
     * @returns `this` for method chaining.
     * @throws {Error} if `digest()` was already called.
     * @throws {TypeError} when `data` has an invalid type or `inputEncoding` is unknown (`ERR_UNKNOWN_ENCODING`).
     * @example
     * ```ts
     * import { createHmac } from "node:crypto";
     *
     * const mac = createHmac("sha256", "secret").update("header.").update("body");
     * console.log(mac.digest("hex"));
     * ```
     * @since 0.0.0-alpha.0
     */
    update(data: BinaryLike, inputEncoding?: string): this;
    /**
     * Compute raw digest bytes.
     *
     * Finalizes the HMAC state; subsequent `update()` or `digest()` calls throw.
     *
     * @returns Raw HMAC tag bytes as a `Buffer` (`Uint8Array` subclass).
     * @throws {Error} if `digest()` was already called.
     * @example
     * ```ts
     * import { createHmac } from "node:crypto";
     *
     * const tag = createHmac("sha256", "key").update("msg").digest();
     * console.log(tag.byteLength); // 32
     * ```
     * @example
     * ```ts
     * import { createHmac } from "node:crypto";
     *
     * const b64 = createHmac("sha256", "key").update("msg").digest("base64url");
     * console.log(b64);
     * ```
     * @since 0.0.0-alpha.0
     */
    digest(): Uint8Array;
    /**
     * Compute encoded digest string.
     *
     * Finalizes the HMAC state; subsequent `update()` or `digest()` calls throw.
     *
     * @param encoding Output string encoding (`"hex"`, `"base64"`, `"base64url"`, `"latin1"`, or `"binary"`).
     * @returns Encoded HMAC tag string.
     * @throws {Error} if `digest()` was already called.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
     * @since 0.0.0-alpha.0
     */
    digest(encoding: DigestEncoding): string;
  }

  /**
   * Options accepted by `createCipheriv` and `createDecipheriv`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CipherOptions {
    /**
     * Authentication tag byte length for AEAD ciphers. AES-GCM accepts
     * `{4, 8, 12, 13, 14, 15, 16}`, AES-CCM accepts even lengths
     * `{4, 6, 8, 10, 12, 14, 16}`, and ChaCha20-Poly1305 accepts only `16`.
     * Defaults to `16` (CCM requires an explicit value).
     *
     * @since 0.0.0-alpha.2
     */
    authTagLength?: number;
    /**
     * Encoding used when `key` or `iv` is a string (default `"utf8"`).
     *
     * @since 0.0.0-alpha.28
     */
    encoding?: string;
    /**
     * Total plaintext (or ciphertext, for decipher) length in bytes.
     * Required in `setAAD` options for CCM mode with associated data;
     * validated against the RFC 3610 length limit for the nonce.
     *
     * @since 0.0.0-alpha.2
     */
    plaintextLength?: number;
  }

  /**
   * Symmetric encryption cipher instance returned by `createCipheriv`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Cipher {
    /**
     * Encrypt `data` as raw bytes.
     *
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
     * const chunk = cipher.update("secret payload", "utf8");
     * console.log(chunk.byteLength);
     * ```
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-cbc", randomBytes(32), randomBytes(16));
     * const hex = cipher.update("hello", "utf8", "hex") + cipher.final("hex");
     * console.log(hex);
     * ```
     * @since 0.0.0-alpha.2
     */
    update(data: BinaryLike, inputEncoding?: string): Uint8Array;
    /** Encrypt `data` and encode ciphertext as a string. @since 0.0.0-alpha.2 */
    update(
      data: BinaryLike,
      inputEncoding: string | undefined,
      outputEncoding: DigestEncoding,
    ): string;
    /**
     * Finalize encryption and return remaining ciphertext bytes.
     *
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
     * const tail = cipher.final();
     * console.log(tail.byteLength);
     * ```
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-cbc", randomBytes(32), randomBytes(16));
     * cipher.update("data", "utf8", "base64");
     * const tail = cipher.final("base64");
     * console.log(tail);
     * ```
     * @since 0.0.0-alpha.2
     */
    final(): Uint8Array;
    /** Finalize encryption and encode remaining ciphertext as a string. @since 0.0.0-alpha.2 */
    final(outputEncoding: DigestEncoding): string;
    /**
     * Enable or disable PKCS#7 automatic padding for block ciphers.
     *
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-cbc", randomBytes(32), randomBytes(16));
     * cipher.setAutoPadding(false);
     * console.log(cipher.update(new Uint8Array(16)).byteLength); // 16
     * ```
     * @since 0.0.0-alpha.2
     */
    setAutoPadding(autoPadding?: boolean): this;
    /**
     * Supply additional authenticated data (AAD) for AEAD ciphers (GCM).
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
     * cipher.setAAD?.(Buffer.from("header-v1"));
     * cipher.update("body");
     * cipher.final();
     * ```
     * @since 0.0.0-alpha.2
     */
    setAAD?(
      buffer: ArrayBufferView,
      options?: { encoding?: string; plaintextLength?: number },
    ): this;
    /**
     * Return the AEAD authentication tag after `final()`.
     *
     * @example
     * ```ts
     * import { createCipheriv, randomBytes } from "node:crypto";
     *
     * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
     * cipher.update("secret");
     * cipher.final();
     * console.log(cipher.getAuthTag?.().byteLength); // 16
     * ```
     * @since 0.0.0-alpha.2
     */
    getAuthTag?(): Uint8Array;
  }

  /**
   * Symmetric decryption decipher instance returned by `createDecipheriv`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Decipher {
    /**
     * Decrypt `data` as raw bytes.
     *
     * @example
     * ```ts
     * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(16);
     * const enc = createCipheriv("aes-256-cbc", key, iv);
     * const ct = enc.update("secret", "utf8");
     * const dec = createDecipheriv("aes-256-cbc", key, iv);
     * console.log(dec.update(ct).byteLength + dec.final().byteLength);
     * ```
     * @example
     * ```ts
     * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(16);
     * const enc = createCipheriv("aes-256-cbc", key, iv);
     * const hex = enc.update("hi", "utf8", "hex") + enc.final("hex");
     * const dec = createDecipheriv("aes-256-cbc", key, iv);
     * console.log(dec.update(hex, "hex", "utf8") + dec.final("utf8")); // "hi"
     * ```
     * @since 0.0.0-alpha.2
     */
    update(data: BinaryLike, inputEncoding?: string): Uint8Array;
    /** Decrypt `data` and decode plaintext as a string. @since 0.0.0-alpha.2 */
    update(
      data: BinaryLike,
      inputEncoding: string | undefined,
      outputEncoding: string,
    ): string;
    /**
     * Finalize decryption and return remaining plaintext bytes.
     *
     * @example
     * ```ts
     * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(16);
     * const enc = createCipheriv("aes-256-cbc", key, iv);
     * const ct = Uint8Array.from([...enc.update("hello"), ...enc.final()]);
     * const dec = createDecipheriv("aes-256-cbc", key, iv);
     * console.log(dec.update(ct).byteLength + dec.final().byteLength);
     * ```
     * @example
     * ```ts
     * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(16);
     * const enc = createCipheriv("aes-256-cbc", key, iv);
     * const b64 = enc.update("hello", "utf8", "base64") + enc.final("base64");
     * const dec = createDecipheriv("aes-256-cbc", key, iv);
     * console.log(dec.update(b64, "base64", "utf8") + dec.final("utf8")); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    final(): Uint8Array;
    /** Finalize decryption and decode remaining plaintext as a string. @since 0.0.0-alpha.2 */
    final(outputEncoding: string): string;
    /**
     * Enable or disable PKCS#7 automatic padding for block ciphers.
     *
     * @example
     * ```ts
     * import { createDecipheriv, randomBytes } from "node:crypto";
     *
     * const dec = createDecipheriv("aes-256-cbc", randomBytes(32), randomBytes(16));
     * dec.setAutoPadding(false);
     * ```
     * @since 0.0.0-alpha.2
     */
    setAutoPadding(autoPadding?: boolean): this;
    /**
     * Supply additional authenticated data (AAD) for AEAD ciphers (GCM).
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     * import { createDecipheriv, randomBytes } from "node:crypto";
     *
     * const dec = createDecipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
     * dec.setAAD?.(Buffer.from("header-v1"));
     * ```
     * @since 0.0.0-alpha.2
     */
    setAAD?(buffer: ArrayBufferView, options?: { plaintextLength?: number }): this;
    /**
     * Set the expected AEAD authentication tag before calling `final()`.
     *
     * @example
     * ```ts
     * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(12);
     * const enc = createCipheriv("aes-256-gcm", key, iv);
     * const ct = enc.update("msg");
     * enc.final();
     * const dec = createDecipheriv("aes-256-gcm", key, iv);
     * dec.setAuthTag?.(enc.getAuthTag!());
     * dec.update(ct);
     * dec.final();
     * ```
     * @since 0.0.0-alpha.2
     */
    setAuthTag?(buffer: ArrayBufferView): this;
  }

  /**
   * Cost parameters accepted by `scrypt()` and `scryptSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ScryptOptions {
    /** CPU/memory cost parameter (power of two, default `16384`). @since 0.0.0-alpha.2 */
    N?: number;
    /** Alias for `N`. @since 0.0.0-alpha.2 */
    cost?: number;
    /** Block size parameter (default `8`). @since 0.0.0-alpha.2 */
    r?: number;
    /** Alias for `r`. @since 0.0.0-alpha.2 */
    blockSize?: number;
    /** Parallelization parameter (default `1`). @since 0.0.0-alpha.2 */
    p?: number;
    /** Alias for `p`. @since 0.0.0-alpha.2 */
    parallelization?: number;
    /** Upper memory limit in bytes (default `32 * 1024 * 1024`). @since 0.0.0-alpha.2 */
    /**
     * Maximum memory (bytes) for the derivation. Default 32 MiB; values
     * above the 1 GiB hard cap are rejected with `ERR_OUT_OF_RANGE`.
     * Asynchronous derivations are additionally bounded by the shared
     * pending-work budget (`ERR_CRYPTO_BUSY`).
     */
    maxmem?: number;
  }

  /**
   * Cryptographic key descriptor used by `webcrypto.subtle`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WebCryptoKey {
    /** Key type (`"secret"`, `"private"`, or `"public"`). @since 0.0.0-alpha.2 */
    readonly type: "secret" | "private" | "public";
    /** Whether raw key material can be exported. @since 0.0.0-alpha.2 */
    readonly extractable: boolean;
    /** Algorithm metadata associated with this key. @since 0.0.0-alpha.2 */
    readonly algorithm: Record<string, unknown>;
    /** Permitted key usages (`"encrypt"`, `"decrypt"`, `"sign"`, `"verify"`, etc.). @since 0.0.0-alpha.2 */
    readonly usages: readonly string[];
  }

  /**
   * Key pair returned by `webcrypto.subtle.generateKey` for asymmetric algorithms.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WebCryptoKeyPair {
    /** Public key handle. @since 0.0.0-alpha.2 */
    readonly publicKey: WebCryptoKey;
    /** Private key handle. @since 0.0.0-alpha.2 */
    readonly privateKey: WebCryptoKey;
  }

  /**
   * WebCrypto `SubtleCrypto` interface exposed on `webcrypto.subtle`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WebSubtleCrypto {
    /**
     * Compute an unkeyed SHA-256, SHA-384, or SHA-512 digest.
     *
     * @example
     * ```ts
     * import { webcrypto } from "node:crypto";
     *
     * const bytes = new TextEncoder().encode("hello");
     * const sum = await webcrypto.subtle.digest("SHA-256", bytes);
     * console.log(sum.byteLength); // 32
     * ```
     * @since 0.0.0-alpha.2
     */
    digest(algorithm: string | { name: string }, data: ArrayBufferView | ArrayBuffer): Promise<ArrayBuffer>;
    /**
     * Encrypt data using `key` and `algorithm`.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt"])) as WebCryptoKey;
     * const iv = webcrypto.getRandomValues(new Uint8Array(12));
     * const ct = await webcrypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode("hi"));
     * console.log(ct.byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    encrypt(
      algorithm: string | Record<string, unknown>,
      key: WebCryptoKey,
      data: ArrayBufferView | ArrayBuffer,
    ): Promise<ArrayBuffer>;
    /**
     * Decrypt data using `key` and `algorithm`.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"])) as WebCryptoKey;
     * const iv = webcrypto.getRandomValues(new Uint8Array(12));
     * const ct = await webcrypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode("hi"));
     * const pt = await webcrypto.subtle.decrypt({ name: "AES-GCM", iv }, key, ct);
     * console.log(new TextDecoder().decode(pt)); // "hi"
     * ```
     * @since 0.0.0-alpha.2
     */
    decrypt(
      algorithm: string | Record<string, unknown>,
      key: WebCryptoKey,
      data: ArrayBufferView | ArrayBuffer,
    ): Promise<ArrayBuffer>;
    /**
     * Generate a digital signature.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"])) as WebCryptoKey;
     * const sig = await webcrypto.subtle.sign("HMAC", key, new TextEncoder().encode("payload"));
     * console.log(sig.byteLength); // 32
     * ```
     * @since 0.0.0-alpha.2
     */
    sign(
      algorithm: string | Record<string, unknown>,
      key: WebCryptoKey,
      data: ArrayBufferView | ArrayBuffer,
    ): Promise<ArrayBuffer>;
    /**
     * Verify a digital signature.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"])) as WebCryptoKey;
     * const msg = new TextEncoder().encode("payload");
     * const sig = await webcrypto.subtle.sign("HMAC", key, msg);
     * console.log(await webcrypto.subtle.verify("HMAC", key, sig, msg)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    verify(
      algorithm: string | Record<string, unknown>,
      key: WebCryptoKey,
      signature: ArrayBufferView | ArrayBuffer,
      data: ArrayBufferView | ArrayBuffer,
    ): Promise<boolean>;
    /**
     * Derive raw bits from a base key.
     *
     * @example
     * ```ts
     * import { webcrypto } from "node:crypto";
     *
     * const base = await webcrypto.subtle.importKey("raw", new TextEncoder().encode("pw"), "PBKDF2", false, ["deriveBits"]);
     * const bits = await webcrypto.subtle.deriveBits({ name: "PBKDF2", salt: new Uint8Array(16), iterations: 1000, hash: "SHA-256" }, base, 256);
     * console.log(bits.byteLength); // 32
     * ```
     * @since 0.0.0-alpha.2
     */
    deriveBits(
      algorithm: string | Record<string, unknown>,
      baseKey: WebCryptoKey,
      length?: number | null,
    ): Promise<ArrayBuffer>;
    /**
     * Derive a `WebCryptoKey` from a base key.
     *
     * @example
     * ```ts
     * import { webcrypto } from "node:crypto";
     *
     * const base = await webcrypto.subtle.importKey("raw", new TextEncoder().encode("pw"), "PBKDF2", false, ["deriveKey"]);
     * const aesKey = await webcrypto.subtle.deriveKey({ name: "PBKDF2", salt: new Uint8Array(16), iterations: 1000, hash: "SHA-256" }, base, { name: "AES-GCM", length: 256 }, false, ["encrypt"]);
     * console.log(aesKey.type); // "secret"
     * ```
     * @since 0.0.0-alpha.2
     */
    deriveKey(
      algorithm: string | Record<string, unknown>,
      baseKey: WebCryptoKey,
      derivedKeyType: string | Record<string, unknown>,
      extractable: boolean,
      keyUsages: readonly string[],
    ): Promise<WebCryptoKey>;
    /**
     * Generate a symmetric key or asymmetric key pair.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"])) as WebCryptoKey;
     * console.log(key.extractable); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    generateKey(
      algorithm: string | Record<string, unknown>,
      extractable: boolean,
      keyUsages: readonly string[],
    ): Promise<WebCryptoKey | WebCryptoKeyPair>;
    /**
     * Import raw, PKCS#8, SPKI, or JWK key material.
     * Raw HMAC imports accept SHA-1 for interoperability; SHA-1 HMAC JWK is not supported.
     *
     * @example
     * ```ts
     * import { randomBytes, webcrypto } from "node:crypto";
     *
     * const key = await webcrypto.subtle.importKey("raw", randomBytes(32), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
     * console.log(key.type); // "secret"
     * ```
     * @since 0.0.0-alpha.2
     */
    importKey(
      format: "raw" | "pkcs8" | "spki" | "jwk",
      keyData: ArrayBufferView | ArrayBuffer | Record<string, unknown>,
      algorithm: string | Record<string, unknown>,
      extractable: boolean,
      keyUsages: readonly string[],
    ): Promise<WebCryptoKey>;
    /**
     * Export key material in raw, PKCS#8, SPKI, or JWK format.
     *
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt"])) as WebCryptoKey;
     * const raw = await webcrypto.subtle.exportKey("raw", key);
     * console.log(raw.byteLength); // 32
     * ```
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     *
     * const key = (await webcrypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt"])) as WebCryptoKey;
     * const jwk = await webcrypto.subtle.exportKey("jwk", key);
     * console.log(jwk.kty);
     * ```
     * @since 0.0.0-alpha.2
     */
    exportKey(format: "raw" | "pkcs8" | "spki", key: WebCryptoKey): Promise<ArrayBuffer>;
    /** Export key material in JWK format. @since 0.0.0-alpha.2 */
    exportKey(format: "jwk", key: WebCryptoKey): Promise<Record<string, unknown>>;
    /**
     * Export and encrypt a key using a key with `wrapKey` usage.
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     * const s = webcrypto.subtle;
     * const kek = await s.generateKey({ name: "AES-KW", length: 128 }, false, ["wrapKey"]) as WebCryptoKey;
     * const key = await s.generateKey({ name: "AES-GCM", length: 128 }, true, ["encrypt"]) as WebCryptoKey;
     * const wrapped = await s.wrapKey("raw", key, kek, "AES-KW");
     * ```
     */
    wrapKey(format: WebKeyFormat, key: WebCryptoKey, wrappingKey: WebCryptoKey, algorithm: string | Record<string, unknown>): Promise<ArrayBuffer>;
    /**
     * Decrypt and import a key using a key with `unwrapKey` usage.
     * @example
     * ```ts
     * import { webcrypto, type WebCryptoKey } from "node:crypto";
     * const s = webcrypto.subtle;
     * const kek = await s.generateKey({ name: "AES-KW", length: 128 }, false, ["wrapKey", "unwrapKey"]) as WebCryptoKey;
     * const key = await s.generateKey({ name: "AES-GCM", length: 128 }, true, ["encrypt"]) as WebCryptoKey;
     * const wrapped = await s.wrapKey("raw", key, kek, "AES-KW");
     * const restored = await s.unwrapKey("raw", wrapped, kek, "AES-KW", "AES-GCM", false, ["encrypt"]);
     * ```
     */
    unwrapKey(format: WebKeyFormat, wrappedKey: ArrayBufferView | ArrayBuffer, unwrappingKey: WebCryptoKey,
      algorithm: string | Record<string, unknown>, unwrappedKeyAlgorithm: string | Record<string, unknown>,
      extractable: boolean, keyUsages: readonly string[]): Promise<WebCryptoKey>;
  }

  /** Key encodings understood by SubtleCrypto. */
  export type WebKeyFormat = "raw" | "pkcs8" | "spki" | "jwk";

  /**
   * Web Cryptography API object exposed as `crypto.webcrypto`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WebCrypto {
    /** Subtle cryptographic primitives interface. @since 0.0.0-alpha.2 */
    readonly subtle: WebSubtleCrypto;
    /**
     * Fill `typedArray` with cryptographically strong random values.
     *
     * @example
     * ```ts
     * import { webcrypto } from "node:crypto";
     *
     * const buf = webcrypto.getRandomValues(new Uint8Array(16));
     * console.log(buf.byteLength); // 16
     * ```
     * @since 0.0.0-alpha.2
     */
    getRandomValues<T extends ArrayBufferView>(typedArray: T): T;
    /**
     * Generate a random RFC 4122/9562 v4 UUID string.
     *
     * @example
     * ```ts
     * import { webcrypto } from "node:crypto";
     *
     * console.log(webcrypto.randomUUID());
     * ```
     * @since 0.0.0-alpha.2
     */
    randomUUID(): string;
  }

  /**
   * Cryptographic constants exposed on `crypto.constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export type CryptoConstants = Readonly<Record<string, number | string>>;

  /**
   * Generate `size` cryptographically strong pseudo-random bytes.
   *
   * Backed by the operating system CSPRNG and bounded to 8 MiB per call.
   *
   * @param size Number of random bytes to generate (`0` to `8_388_608`).
   * @returns Newly allocated `Buffer` (`Uint8Array` subclass) filled with random bytes.
   * @throws {RangeError} when `size` is negative, not an integer, or exceeds 64 MiB (`ERR_OUT_OF_RANGE`).
   * @throws {Error} if the operating system CSPRNG fails.
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { randomBytes } from "node:crypto";
   *
   * const nonce = randomBytes(12);
   * console.log(Buffer.from(nonce).toString("hex"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function randomBytes(size: number): Uint8Array;
  /**
   * Asynchronously generate cryptographically strong random bytes.
   *
   * Sizes above 64 MiB are rejected with `ERR_OUT_OF_RANGE`.
   *
   * @example
   * ```ts
   * import { randomBytes } from "node:crypto";
   *
   * randomBytes(16, (err, buf) => {
   *   console.log(err, buf.length);
   * });
   * ```
   *
   * @since 0.0.0-alpha.28
   */
  export function randomBytes(
    size: number,
    callback: (err: Error | null, buf: Uint8Array) => void,
  ): void;
  /**
   * Generate a random RFC 4122/9562 version 4 UUID string.
   *
   * @returns Lowercase hyphenated UUID v4 string (36 characters).
   * @throws {Error} with `code = "ERR_UNAVAILABLE"` if the operating system CSPRNG fails.
   * @example
   * ```ts
   * import { randomUUID } from "node:crypto";
   *
   * const id = randomUUID();
   * console.log(id);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function randomUUID(): string;
  /**
   * Create an incremental `Hash` instance for `algorithm`.
   *
   * Supports `"sha256"`, `"sha384"`, and `"sha512"` (case-insensitive). Up to
   * 1024 digest handles may be open simultaneously.
   *
   * @param algorithm Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @returns Incremental `Hash` instance.
   * @throws {TypeError} when `algorithm` is not a string.
   * @throws {Error} with `code = "ERR_CRYPTO_HASH_UNKNOWN"` when `algorithm` is unsupported.
   * @throws {RangeError} with `code = "ERR_CRYPTO_TOO_MANY_OBJECTS"` if more than 1024 digest handles are open.
   * @example
   * ```ts
   * import { createHash } from "node:crypto";
   *
   * const hex = createHash("sha256").update("vaeljs", "utf8").digest("hex");
   * console.log(hex);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createHash(algorithm: string): Hash;
  /**
   * Create an incremental `Hmac` instance for `algorithm` and `key`.
   *
   * Supports `"sha1"`, `"sha256"`, `"sha384"`, and `"sha512"` (case-insensitive), with
   * keys up to 1 MiB. Up to 1024 digest handles may be open simultaneously.
   *
   * @param algorithm HMAC algorithm name; use `"sha1"` only for legacy interoperability.
   * @param key Secret HMAC key (UTF-8 string or byte view, max 1 MiB).
   * @returns Incremental `Hmac` instance.
   * @throws {TypeError} when `algorithm` is not a string or `key` has an invalid type.
   * @throws {Error} with `code = "ERR_CRYPTO_HASH_UNKNOWN"` when `algorithm` is unsupported.
   * @throws {RangeError} with `code = "VAEL_CRYPTO_LIMIT"` if `key` exceeds 1 MiB, or `"ERR_CRYPTO_TOO_MANY_OBJECTS"` if too many handles are open.
   * @example
   * ```ts
   * import { createHmac } from "node:crypto";
   *
   * const tag = createHmac("sha256", "signing-key").update("payload").digest("base64url");
   * console.log(tag);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createHmac(
    algorithm: HmacAlgorithm,
    key: BinaryLike | KeyObject | CryptoKey,
    options?: object,
  ): Hmac;
  /**
   * Synchronously derive a key using PBKDF2-HMAC.
   *
   * Supports `"sha256"`, `"sha384"`, and `"sha512"` digests. Bounded to
   * `1..=1_000_000` iterations, `keylen <= 1024`, and 1 MiB max password/salt.
   *
   * @param password Input password bytes or UTF-8 string (max 1 MiB).
   * @param salt Cryptographic salt bytes or UTF-8 string (max 1 MiB).
   * @param iterations Iteration count (`1` to `1_000_000`).
   * @param keylen Derived key length in bytes (`0` to `1024`).
   * @param digest Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @returns Derived key bytes as a `Buffer` (`Uint8Array` subclass).
   * @throws {TypeError} with `code = "ERR_CRYPTO_INVALID_DIGEST"` when `digest` is unsupported, or on invalid argument types.
   * @throws {RangeError} when `iterations` (max 10,000,000), `keylen` (max 1 MiB), `password`, or `salt` is out of bounds.
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { pbkdf2Sync } from "node:crypto";
   *
   * const key = pbkdf2Sync("passphrase", "salt-value", 10000, 32, "sha256");
   * console.log(Buffer.from(key).toString("hex"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function pbkdf2Sync(
    password: BinaryLike,
    salt: BinaryLike,
    iterations: number,
    keylen: number,
    digest: string,
  ): Uint8Array;
  /**
   * Constant-time equality comparison for equal-length byte buffers.
   *
   * @param a First `TypedArray` or `DataView` to compare.
   * @param b Second `TypedArray` or `DataView` to compare (must have the same `byteLength` as `a`).
   * @returns `true` if `a` and `b` contain identical bytes, otherwise `false`.
   * @throws {TypeError} when `a` or `b` is not an `ArrayBufferView`.
   * @throws {RangeError} with `code = "ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH"` when `a.byteLength !== b.byteLength`.
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { timingSafeEqual } from "node:crypto";
   *
   * const left = Buffer.from("secret", "utf8");
   * const right = Buffer.from("secret", "utf8");
   * console.log(timingSafeEqual(left, right)); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function timingSafeEqual(a: ArrayBufferView, b: ArrayBufferView): boolean;
  /**
   * Create a symmetric `Cipher` object using `algorithm`, `key`, and `iv`.
   *
   * @param algorithm Cipher algorithm name (`aes-{128,192,256}-{gcm,cbc,ccm,ctr,cfb,ofb,ecb}` or `"chacha20-poly1305"`).
   * @param key Raw key bytes, decoded string (see `options.encoding`), secret `KeyObject`, or extractable WebCrypto `CryptoKey`.
   * @param iv Initialization vector or nonce (GCM accepts variable lengths; `null` for ECB modes).
   * @param options Optional cipher configuration (`authTagLength` per-mode tag policy: GCM {4, 8, 12..16}, CCM even 4..16, ChaCha20-Poly1305 16; `encoding` for string key/IV).
   * @returns Symmetric `Cipher` instance.
   * @example
   * ```ts
   * import { createCipheriv, randomBytes } from "node:crypto";
   *
   * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
   * const ct = cipher.update("hello", "utf8", "hex") + cipher.final("hex");
   * console.log(ct, cipher.getAuthTag?.().byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createCipheriv(
    algorithm: string,
    key: BinaryLike,
    iv: BinaryLike | null,
    options?: CipherOptions,
  ): Cipher;
  /**
   * Create a symmetric `Decipher` object using `algorithm`, `key`, and `iv`.
   *
   * @param algorithm Cipher algorithm name (`aes-{128,192,256}-{gcm,cbc,ccm,ctr,cfb,ofb,ecb}` or `"chacha20-poly1305"`).
   * @param key Raw key bytes, decoded string (see `options.encoding`), secret `KeyObject`, or extractable WebCrypto `CryptoKey`.
   * @param iv Initialization vector or nonce (GCM accepts variable lengths; `null` for ECB modes).
   * @param options Optional cipher configuration (`authTagLength` per-mode tag policy: GCM {4, 8, 12..16}, CCM even 4..16, ChaCha20-Poly1305 16; `encoding` for string key/IV).
   * @returns Symmetric `Decipher` instance.
   * @example
   * ```ts
   * import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
   *
   * const key = randomBytes(32);
   * const iv = randomBytes(16);
   * const enc = createCipheriv("aes-256-cbc", key, iv);
   * const hex = enc.update("secret", "utf8", "hex") + enc.final("hex");
   * const dec = createDecipheriv("aes-256-cbc", key, iv);
   * console.log(dec.update(hex, "hex", "utf8") + dec.final("utf8")); // "secret"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createDecipheriv(
    algorithm: string,
    key: BinaryLike,
    iv: BinaryLike | null,
    options?: CipherOptions,
  ): Decipher;
  /**
   * Synchronously derive a key using `scrypt`.
   *
   * @param password Input password bytes or UTF-8 string.
   * @param salt Salt bytes or UTF-8 string.
   * @param keylen Derived key length in bytes.
   * @param options Optional cost parameters (`N`, `r`, `p`, `maxmem`).
   * @returns Derived key bytes as a `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { scryptSync } from "node:crypto";
   *
   * const key = scryptSync("password", "salt", 32, { N: 16384, r: 8, p: 1 });
   * console.log(Buffer.from(key).toString("hex"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function scryptSync(
    password: BinaryLike,
    salt: BinaryLike,
    keylen: number,
    options?: ScryptOptions,
  ): Uint8Array;
  /**
   * Asynchronously derive a key using `scrypt` and invoke `callback`.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param password Input password bytes or UTF-8 string.
   * @param salt Salt bytes or UTF-8 string.
   * @param keylen Derived key length in bytes.
   * @param callback Callback receiving `(err, derivedKey)`.
   * @example
   * ```ts
   * import { scrypt } from "node:crypto";
   *
   * scrypt("password", "salt", 32, (err, derivedKey) => {
   *   if (!err) console.log(derivedKey.byteLength); // 32
   * });
   * ```
   * @example
   * ```ts
   * import { scrypt } from "node:crypto";
   *
   * scrypt("password", "salt", 32, { N: 16384, r: 8, p: 1 }, (err, key) => {
   *   if (!err) console.log(key.byteLength); // 32
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function scrypt(
    password: BinaryLike,
    salt: BinaryLike,
    keylen: number,
    callback: (err: Error | null, derivedKey: Uint8Array) => void,
  ): void;
  /**
   * Asynchronously derive a key using `scrypt` with `options` and invoke `callback`.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param password Input password bytes or UTF-8 string.
   * @param salt Salt bytes or UTF-8 string.
   * @param keylen Derived key length in bytes.
   * @param options Cost parameters (`N`, `r`, `p`, `maxmem`).
   * @param callback Callback receiving `(err, derivedKey)`.
   * @since 0.0.0-alpha.2
   */
  export function scrypt(
    password: BinaryLike,
    salt: BinaryLike,
    keylen: number,
    options: ScryptOptions,
    callback: (err: Error | null, derivedKey: Uint8Array) => void,
  ): void;
  /**
   * Synchronously derive a key using HKDF (RFC 5869).
   *
   * @param digest Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param ikm Input keying material.
   * @param salt Salt bytes or UTF-8 string.
   * @param info Context/application-specific info bytes or UTF-8 string.
   * @param keylen Derived key length in bytes.
   * @returns `ArrayBuffer` containing the derived key.
   * @example
   * ```ts
   * import { hkdfSync } from "node:crypto";
   *
   * const key = hkdfSync("sha256", "ikm-secret", "salt", "app-info", 32);
   * console.log(key.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hkdfSync(
    digest: string,
    ikm: BinaryLike,
    salt: BinaryLike,
    info: BinaryLike,
    keylen: number,
  ): ArrayBuffer;
  /**
   * Asynchronously derive a key using HKDF (RFC 5869) and invoke `callback`.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param digest Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param ikm Input keying material.
   * @param salt Salt bytes or UTF-8 string.
   * @param info Context/application-specific info bytes or UTF-8 string.
   * @param keylen Derived key length in bytes.
   * @param callback Callback receiving `(err, derivedKey)`.
   * @example
   * ```ts
   * import { hkdf } from "node:crypto";
   *
   * hkdf("sha256", "ikm-secret", "salt", "app-info", 32, (err, derivedKey) => {
   *   if (!err) console.log(derivedKey.byteLength); // 32
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hkdf(
    digest: string,
    ikm: BinaryLike,
    salt: BinaryLike,
    info: BinaryLike,
    keylen: number,
    callback: (err: Error | null, derivedKey: ArrayBuffer) => void,
  ): void;
  /**
   * Asynchronously derive a key using PBKDF2-HMAC and invoke `callback`.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param password Input password bytes or UTF-8 string.
   * @param salt Cryptographic salt bytes or UTF-8 string.
   * @param iterations Iteration count.
   * @param keylen Derived key length in bytes.
   * @param digest Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param callback Callback receiving `(err, derivedKey)`.
   * @example
   * ```ts
   * import { pbkdf2 } from "node:crypto";
   *
   * pbkdf2("passphrase", "salt", 10000, 32, "sha256", (err, derivedKey) => {
   *   if (!err) console.log(derivedKey.byteLength); // 32
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function pbkdf2(
    password: BinaryLike,
    salt: BinaryLike,
    iterations: number,
    keylen: number,
    digest: string,
    callback: (err: Error | null, derivedKey: Uint8Array) => void,
  ): void;
  /**
   * One-shot cryptographic hash returning an encoded string (default `"hex"`).
   *
   * @param algorithm Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param data Input bytes or UTF-8 string.
   * @param outputEncoding Output encoding (default `"hex"`).
   * @returns Encoded digest string.
   * @example
   * ```ts
   * import { hash } from "node:crypto";
   *
   * console.log(hash("sha256", "hello", "hex"));
   * ```
   * @example
   * ```ts
   * import { hash } from "node:crypto";
   *
   * const raw = hash("sha256", "hello", "buffer");
   * console.log(raw.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hash(
    algorithm: string,
    data: BinaryLike,
    outputEncoding?: DigestEncoding,
  ): string;
  /**
   * One-shot cryptographic hash returning raw digest bytes (`outputEncoding: "buffer"`).
   *
   * @param algorithm Hash algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param data Input bytes or UTF-8 string.
   * @param outputEncoding `"buffer"`.
   * @returns Raw digest bytes as a `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function hash(
    algorithm: string,
    data: BinaryLike,
    outputEncoding: "buffer",
  ): Uint8Array;
  /**
   * Return a cryptographically random integer `n` in `0 <= n < max`.
   *
   * @param max Exclusive upper bound.
   * @returns Uniformly distributed random integer.
   * @example
   * ```ts
   * import { randomInt } from "node:crypto";
   *
   * console.log(randomInt(100));
   * ```
   * @example
   * ```ts
   * import { randomInt } from "node:crypto";
   *
   * console.log(randomInt(10, 20));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function randomInt(max: number): number;
  /**
   * Return a cryptographically random integer `n` in `min <= n < max`.
   *
   * @param min Inclusive lower bound.
   * @param max Exclusive upper bound.
   * @returns Uniformly distributed random integer.
   * @since 0.0.0-alpha.2
   */
  export function randomInt(min: number, max: number): number;
  /**
   * Asynchronously generate a uniformly distributed random integer in
   * `[min, max)` (or `[0, max)` for the single-argument form).
   *
   * @since 0.0.0-alpha.28
   */
  export function randomInt(max: number, callback: (err: Error | null, value: number) => void): void;
  /** Asynchronously generate a uniformly distributed random integer in `[min, max)`. @since 0.0.0-alpha.28 */
  export function randomInt(
    min: number,
    max: number,
    callback: (err: Error | null, value: number) => void,
  ): void;
  /**
   * Synchronously fill `buffer` (or sub-range `[offset, offset + size)`) with random bytes.
   *
   * @param buffer Destination `ArrayBufferView`.
   * @param offset Element/byte offset to start filling (default `0`).
   * @param size Number of elements/bytes to fill.
   * @returns The mutated `buffer`.
   * @example
   * ```ts
   * import { randomFillSync } from "node:crypto";
   *
   * const buf = new Uint8Array(16);
   * randomFillSync(buf, 4, 8);
   * console.log(buf.byteLength); // 16
   * ```
   * @since 0.0.0-alpha.2
   */
  export function randomFillSync<T extends ArrayBufferView>(
    buffer: T,
    offset?: number,
    size?: number,
  ): T;
  /**
   * Asynchronously fill `buffer` with cryptographically strong random bytes.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param buffer Destination `ArrayBufferView`.
   * @param callback Callback receiving `(err, buf)`.
   * @example
   * ```ts
   * import { randomFill } from "node:crypto";
   *
   * randomFill(new Uint8Array(16), (err, buf) => {
   *   if (!err) console.log(buf.byteLength); // 16
   * });
   * ```
   * @example
   * ```ts
   * import { randomFill } from "node:crypto";
   *
   * randomFill(new Uint8Array(16), 4, 8, (err, buf) => {
   *   if (!err) console.log(buf.byteLength); // 16
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function randomFill<T extends ArrayBufferView>(
    buffer: T,
    callback: (err: Error | null, buf: T) => void,
  ): void;
  /**
   * Asynchronously fill `buffer` starting at `offset` with random bytes.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param buffer Destination `ArrayBufferView`.
   * @param offset Byte/element offset.
   * @param callback Callback receiving `(err, buf)`.
   * @since 0.0.0-alpha.2
   */
  export function randomFill<T extends ArrayBufferView>(
    buffer: T,
    offset: number,
    callback: (err: Error | null, buf: T) => void,
  ): void;
  /**
   * Asynchronously fill `size` units of `buffer` starting at `offset` with random bytes.
   *
   * Available in both `vjs` and native `vjs-lite` runtimes.
   *
   * @param buffer Destination `ArrayBufferView`.
   * @param offset Byte/element offset.
   * @param size Number of elements/bytes to fill.
   * @param callback Callback receiving `(err, buf)`.
   * @since 0.0.0-alpha.2
   */
  export function randomFill<T extends ArrayBufferView>(
    buffer: T,
    offset: number,
    size: number,
    callback: (err: Error | null, buf: T) => void,
  ): void;
  /**
   * Return an array of supported hash algorithm names.
   *
   * @returns Array of hash algorithm identifiers (such as `["sha256", "sha384", "sha512"]`).
   * @example
   * ```ts
   * import { getHashes } from "node:crypto";
   *
   * console.log(getHashes());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getHashes(): string[];
  /**
   * Web Cryptography API interface (`subtle`, `getRandomValues`, `randomUUID`).
   *
   * @since 0.0.0-alpha.2
   */
  export const webcrypto: WebCrypto;
  /**
   * Cryptographic constants map.
   *
   * @since 0.0.0-alpha.2
   */
  export const constants: CryptoConstants;

  /**
   * Node `KeyObject` (`secret`, `private`, or `public`).
   *
   */
  export class KeyObject {
    private constructor();
    /**
     * Convert an extractable, engine-owned Web Crypto key to a Node KeyObject.
     * Throws `ERR_CRYPTO_INVALID_KEY_OBJECT` if the key is non-extractable.
     * @example
     * ```ts
     * import { KeyObject, webcrypto, type WebCryptoKeyPair } from "node:crypto";
     * const pair = await webcrypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]) as WebCryptoKeyPair;
     * const key = KeyObject.from(pair.publicKey);
     * ```
     */
    static from(key: WebCryptoKey): KeyObject;
    /**
     * Bind this key material to a Web Crypto algorithm and usage policy.
     * Symmetric keys from `KeyObject.from()` keep their original algorithm
     * binding and can only narrow their Web Crypto usages.
     * @example
     * ```ts
     * import { generateKeyPairSync } from "node:crypto";
     * const { publicKey } = generateKeyPairSync("ed25519");
     * const key = publicKey.toCryptoKey("Ed25519", true, ["verify"]);
     * ```
     */
    toCryptoKey(algorithm: string | Record<string, unknown>, extractable: boolean, keyUsages: readonly string[]): WebCryptoKey;
    /** `"secret"`, `"private"`, or `"public"`. */
    readonly type: "secret" | "private" | "public";
    /** Asymmetric algorithm name, or `undefined` for secret keys. */
    readonly asymmetricKeyType?: string;
    /** Asymmetric details when known. */
    readonly asymmetricKeyDetails?: {
      modulusLength?: number;
      publicExponent?: bigint;
      namedCurve?: string;
      hashAlgorithm?: string;
      mgf1HashAlgorithm?: string;
      saltLength?: number;
    };
    /** Secret key size in bytes, or `undefined` for asymmetric keys. */
    readonly symmetricKeySize?: number;
    /**
     * Export key material.
     *
     * @param options Optional encoding or format.
     * @returns Secret bytes, or PEM text for asymmetric keys.
     * @example
     * ```ts
     * import { createSecretKey } from "node:crypto";
     *
     * const key = createSecretKey(new Uint8Array([1, 2, 3, 4]));
     * console.log(key.export().byteLength);
     * ```
     */
    export(): Uint8Array | string;
    export(options: { format: "jwk" }): JsonWebKey;
    export(options: { format: "der"; type: AsymmetricKeyEncoding }): Uint8Array;
    export(options: { format: "pem"; type?: AsymmetricKeyEncoding }): string;
    export(options: KeyExportOptions): Uint8Array | string | JsonWebKey;
    /**
     * Compare this key with `other`.
     *
     * @param other Another `KeyObject`.
     * @returns `true` when type and material match.
     * @example
     * ```ts
     * import { createSecretKey } from "node:crypto";
     *
     * const key = createSecretKey(new Uint8Array([1, 2, 3, 4]));
     * console.log(key.equals(key));
     * ```
     */
    equals(other: KeyObject): boolean;
  }
  /**
   * Create a secret `KeyObject`.
   *
   * @param key Raw key bytes, or a string (zero-length keys are allowed).
   * @param encoding Encoding used when `key` is a string (default `"utf8"`).
   * @returns Secret key.
   * @example
   * ```ts
   * import { createHmac, createSecretKey } from "node:crypto";
   *
   * const key = createSecretKey(new Uint8Array([1, 2, 3, 4]));
   * console.log(createHmac("sha256", key).update("payload").digest("hex"));
   * ```
   */
  export function createSecretKey(key: Uint8Array | string, encoding?: string): KeyObject;
  /** JWK object with RFC 7517 member names. */
  export type JsonWebKey = Record<string, unknown>;
  /** ASN.1 schema used for PEM or DER. */
  export type AsymmetricKeyEncoding = "pkcs1" | "pkcs8" | "spki" | "sec1";
  /** Unencrypted key export options. */
  export interface KeyExportOptions {
    format?: "pem" | "der" | "jwk" | "buffer";
    type?: AsymmetricKeyEncoding;
    encoding?: string;
  }
  /** Key handles and unencrypted PEM, DER or JWK options. DER requires `type`. */
  export type AsymmetricKeyInput = string | ArrayBufferView | ArrayBuffer | KeyObject | WebCryptoKey | {
    key: string | ArrayBufferView | ArrayBuffer | KeyObject | WebCryptoKey | JsonWebKey;
    format?: "pem" | "der" | "jwk";
    type?: AsymmetricKeyEncoding;
  };
  /** Signature padding, PSS salt length, and ECDSA signature encoding. */
  export type SignatureKey = AsymmetricKeyInput | (Extract<AsymmetricKeyInput, { key: unknown }> & {
    padding?: number;
    saltLength?: number;
    dsaEncoding?: "der" | "ieee-p1363";
  });
  /** RSA encryption padding and OAEP digest/label. */
  export type RsaEncryptionKey = AsymmetricKeyInput | (Extract<AsymmetricKeyInput, { key: unknown }> & {
    padding?: number;
    oaepHash?: string;
    oaepLabel?: ArrayBufferView | ArrayBuffer;
  });
  /**
   * Create a private key from unencrypted PEM, DER or JWK.
   * @example
   * ```ts
   * import { createPrivateKey, generateKeyPairSync } from "node:crypto";
   * const { privateKey } = generateKeyPairSync("ed25519");
   * const pem = privateKey.export({ format: "pem", type: "pkcs8" });
   * const restored = createPrivateKey(pem);
   * ```
   */
  export function createPrivateKey(key: AsymmetricKeyInput): KeyObject;
  /**
   * Import a public key or derive one from private key material.
   * @example
   * ```ts
   * import { createPublicKey, generateKeyPairSync } from "node:crypto";
   * const { privateKey } = generateKeyPairSync("ed25519");
   * console.log(createPublicKey(privateKey).type); // public
   * ```
   */
  export function createPublicKey(key: AsymmetricKeyInput): KeyObject;
  /** Incremental signer; `sign()` finalizes the instance. */
  export interface Sign {
    /**
     * Append message data.
     * @example
     * ```ts
     * import { createSign } from "node:crypto";
     * const signer = createSign("sha256").update("first").update("second");
     * ```
     */
    update(data: BinaryLike, encoding?: string): this;
    /**
     * Return a signature as bytes.
     * @example
     * ```ts
     * import { createSign, generateKeyPairSync } from "node:crypto";
     * const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
     * const signature = createSign("sha256").update("hello").sign(privateKey);
     * ```
     */
    sign(key: SignatureKey, encoding?: "buffer"): Uint8Array;
    /**
     * Return the signature as an encoded string.
     * @example
     * ```ts
     * import { createSign, generateKeyPairSync } from "node:crypto";
     * const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
     * const signature = createSign("sha256").update("hello").sign(privateKey, "base64");
     * ```
     */
    sign(key: SignatureKey, encoding: string): string;
  }
  /** Incremental verifier; `verify()` finalizes the instance. */
  export interface Verify {
    /**
     * Append message data.
     * @example
     * ```ts
     * import { createVerify } from "node:crypto";
     * const verifier = createVerify("sha256").update("first").update("second");
     * ```
     */
    update(data: BinaryLike, encoding?: string): this;
    /**
     * Check the signature against message data appended so far.
     * @example
     * ```ts
     * import { createVerify, generateKeyPairSync, sign } from "node:crypto";
     * const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
     * console.log(createVerify("sha256").update("hello").verify(publicKey, sign("sha256", "hello", privateKey)));
     * ```
     */
    verify(key: SignatureKey, signature: BinaryLike, encoding?: string): boolean;
  }
  /**
   * Create an incremental RSA or ECDSA signer.
   * @example
   * ```ts
   * import { createSign, generateKeyPairSync } from "node:crypto";
   * const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
   * const signature = createSign("sha256").update("hello").sign(privateKey);
   * ```
   */
  export function createSign(algorithm: string): Sign;
  /**
   * Create an incremental RSA or ECDSA verifier.
   * @example
   * ```ts
   * import { createVerify, generateKeyPairSync, sign } from "node:crypto";
   * const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
   * const verified = createVerify("sha256").update("hello").verify(publicKey, sign("sha256", "hello", privateKey));
   * ```
   */
  export function createVerify(algorithm: string): Verify;
  /**
   * Sign a message. Pass `null` for Ed25519, or a digest name for RSA/ECDSA.
   * @example
   * ```ts
   * import { generateKeyPairSync, sign } from "node:crypto";
   * const { privateKey } = generateKeyPairSync("ed25519");
   * const signature = sign(null, "hello", privateKey);
   * ```
   */
  export function sign(algorithm: string | null, data: BinaryLike, key: SignatureKey): Uint8Array;
  /**
   * Sign and deliver the result to a callback.
   * @example
   * ```ts
   * import { generateKeyPairSync, sign } from "node:crypto";
   * const { privateKey } = generateKeyPairSync("ed25519");
   * sign(null, "hello", privateKey, (err, signature) => {
   *   if (err) throw err;
   *   console.log(signature.byteLength);
   * });
   * ```
   */
  export function sign(algorithm: string | null, data: BinaryLike, key: SignatureKey, callback: (err: Error | null, signature: Uint8Array) => void): void;
  /**
   * Verify a message signature. Pass `null` for Ed25519.
   * @example
   * ```ts
   * import { generateKeyPairSync, sign, verify } from "node:crypto";
   * const { privateKey, publicKey } = generateKeyPairSync("ed25519");
   * console.log(verify(null, "hello", publicKey, sign(null, "hello", privateKey)));
   * ```
   */
  export function verify(algorithm: string | null, data: BinaryLike, key: SignatureKey, signature: BinaryLike): boolean;
  /**
   * Verify and deliver the result to a callback.
   * @example
   * ```ts
   * import { generateKeyPairSync, sign, verify } from "node:crypto";
   * const { privateKey, publicKey } = generateKeyPairSync("ed25519");
   * verify(null, "hello", publicKey, sign(null, "hello", privateKey), (err, valid) => {
   *   if (err) throw err;
   *   console.log(valid);
   * });
   * ```
   */
  export function verify(algorithm: string | null, data: BinaryLike, key: SignatureKey, signature: BinaryLike, callback: (err: Error | null, valid: boolean) => void): void;
  /**
   * Encrypt with RSA-OAEP (default) or RSA PKCS#1 v1.5.
   * @example
   * ```ts
   * import { generateKeyPairSync, publicEncrypt } from "node:crypto";
   * const { publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
   * const ciphertext = publicEncrypt({ key: publicKey, oaepHash: "sha256" }, "hello");
   * ```
   */
  export function publicEncrypt(key: RsaEncryptionKey, buffer: BinaryLike): Uint8Array;
  /**
   * Decrypt RSA ciphertext. PKCS#1 v1.5 implicit rejection can return synthetic plaintext.
   * @example
   * ```ts
   * import { generateKeyPairSync, publicEncrypt, privateDecrypt } from "node:crypto";
   * const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
   * const ciphertext = publicEncrypt({ key: publicKey, oaepHash: "sha256" }, "hello");
   * const plaintext = privateDecrypt({ key: privateKey, oaepHash: "sha256" }, ciphertext);
   * ```
   */
  export function privateDecrypt(key: RsaEncryptionKey, buffer: BinaryLike): Uint8Array;
  /** Algorithms supported for generating key pairs. */
  export type KeyPairType = "rsa" | "rsa-pss" | "ec" | "ed25519" | "x25519";
  /** RSA generation accepts 2048–4096 bits; EC generation requires a named curve. */
  export interface KeyPairOptions {
    modulusLength?: number;
    publicExponent?: number;
    namedCurve?: string;
    hashAlgorithm?: string;
    mgf1HashAlgorithm?: string;
    saltLength?: number;
    publicKeyEncoding?: KeyExportOptions;
    privateKeyEncoding?: KeyExportOptions;
  }
  /** Generated key or encoded output when an encoding is requested. */
  export type GeneratedKey = KeyObject | Uint8Array | string | JsonWebKey;
  /**
   * Generate a key pair, returning handles unless an encoding is requested.
   * @example
   * ```ts
   * import { generateKeyPairSync } from "node:crypto";
   * const { publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
   * ```
   */
  export function generateKeyPairSync(type: KeyPairType, options?: Omit<KeyPairOptions, "publicKeyEncoding" | "privateKeyEncoding"> & {
    publicKeyEncoding?: never;
    privateKeyEncoding?: never;
  }): { publicKey: KeyObject; privateKey: KeyObject };
  /**
   * Generate a key pair and apply the requested export encodings.
   * @example
   * ```ts
   * import { generateKeyPairSync } from "node:crypto";
   * const { publicKey } = generateKeyPairSync("ed25519", { publicKeyEncoding: { format: "pem", type: "spki" } });
   * ```
   */
  export function generateKeyPairSync(type: KeyPairType, options: KeyPairOptions): { publicKey: GeneratedKey; privateKey: GeneratedKey };
  /**
   * Generate an Ed25519 or X25519 key pair with default options.
   * @example
   * ```ts
   * import { generateKeyPair } from "node:crypto";
   * generateKeyPair("x25519", (err, publicKey) => {
   *   if (err) throw err;
   *   console.log(publicKey.asymmetricKeyType);
   * });
   * ```
   */
  export function generateKeyPair(type: "ed25519" | "x25519", callback: (err: Error | null, publicKey: KeyObject, privateKey: KeyObject) => void): void;
  /**
   * Generate a key pair and deliver the result to a callback.
   * @example
   * ```ts
   * import { generateKeyPair } from "node:crypto";
   * generateKeyPair("ec", { namedCurve: "P-256" }, (err, publicKey) => {
   *   if (err) throw err;
   *   console.log(publicKey);
   * });
   * ```
   */
  export function generateKeyPair(type: KeyPairType, options: KeyPairOptions, callback: (err: Error | null, publicKey: GeneratedKey, privateKey: GeneratedKey) => void): void;
  /**
   * Derive an EC or X25519 shared secret from compatible keys.
   * @example
   * ```ts
   * import { diffieHellman, generateKeyPairSync } from "node:crypto";
   * const alice = generateKeyPairSync("x25519");
   * const bob = generateKeyPairSync("x25519");
   * const shared = diffieHellman({ privateKey: alice.privateKey, publicKey: bob.publicKey });
   * ```
   */
  export function diffieHellman(options: { privateKey: KeyObject; publicKey: KeyObject }): Uint8Array;

  /**
   * Hash constructor (Node parity with `createHash`).
   *
   * @since 0.0.0-alpha.28
   */
  export interface HashConstructor {
    /**
     * @example
     * ```ts
     * const h = new Hash("sha256");
     * ```
     */
    new (algorithm: string): Hash;
  }
  export const Hash: HashConstructor;

  /**
   * HMAC constructor (Node parity with `createHmac`).
   *
   * @since 0.0.0-alpha.28
   */
  export interface HmacConstructor {
    /**
     * @example
     * ```ts
     * const h = new Hmac("sha256", "secret");
     * ```
     */
    new (algorithm: string, key: BinaryLike | KeyObject | CryptoKey, options?: object): Hmac;
  }
  export const Hmac: HmacConstructor;

  /**
   * Streaming signer returned by `createSign`. Digests incrementally, so
   * arbitrarily many chunks are supported.
   *
   * @since 0.0.0-alpha.28
   */
  export class Sign {
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * ```
     */
    constructor(algorithm: string);
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.update("data");
     * ```
     */
    update(data: BinaryLike, inputEncoding?: string): this;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.sign(key);
     * ```
     */
    sign(key: KeyObject | object | CryptoKey, encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.write("chunk");
     * ```
     */
    write(chunk: BinaryLike, encoding?: string, callback?: (err: Error | null) => void): boolean;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.end();
     * ```
     */
    end(chunk?: BinaryLike, encoding?: string, callback?: (err?: Error) => void): this;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.read();
     * ```
     */
    read(): Uint8Array | null;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.pipe(dest);
     * ```
     */
    pipe(dest: { write(chunk: Uint8Array): unknown; end?: () => unknown }): unknown;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.on("data", handler);
     * ```
     */
    on(event: string, callback: (...args: any[]) => void): this;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.destroy();
     * ```
     */
    destroy(err?: Error, callback?: (err?: Error) => void): this;
    /**
     * @example
     * ```ts
     * const signer = new Sign("sha256");
     * signer.close();
     * ```
     */
    close(): this;
  }

  /**
   * Streaming verifier returned by `createVerify`.
   *
   * @since 0.0.0-alpha.28
   */
  export class Verify {
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * ```
     */
    constructor(algorithm: string);
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.update("data");
     * ```
     */
    update(data: BinaryLike, inputEncoding?: string): this;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.verify(publicKey);
     * ```
     */
    verify(key: KeyObject | object | CryptoKey, signature: BinaryLike, encoding?: string): boolean;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.write("chunk");
     * ```
     */
    write(chunk: BinaryLike, encoding?: string, callback?: (err: Error | null) => void): boolean;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.end();
     * ```
     */
    end(chunk?: BinaryLike, encoding?: string, callback?: (err?: Error) => void): this;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.read();
     * ```
     */
    read(): Uint8Array | null;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.pipe(dest);
     * ```
     */
    pipe(dest: { write(chunk: Uint8Array): unknown; end?: () => unknown }): unknown;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.on("data", handler);
     * ```
     */
    on(event: string, callback: (...args: any[]) => void): this;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.destroy();
     * ```
     */
    destroy(err?: Error, callback?: (err?: Error) => void): this;
    /**
     * @example
     * ```ts
     * const verifier = new Verify("sha256");
     * verifier.close();
     * ```
     */
    close(): this;
  }

  /**
   * Cipher constructor (Node parity with `createCipheriv`).
   *
   * @since 0.0.0-alpha.28
   */
  export interface CipherivConstructor {
    /**
     * @example
     * ```ts
     * const c = new Cipheriv("aes-256-cbc", key, iv);
     * ```
     */
    new (
      algorithm: string,
      key: BinaryLike | Uint8Array | KeyObject | CryptoKey,
      iv: BinaryLike | Uint8Array | null,
      options?: CipherOptions,
    ): Cipher;
  }
  export const Cipheriv: CipherivConstructor;

  /**
   * Decipher constructor (Node parity with `createDecipheriv`).
   *
   * @since 0.0.0-alpha.28
   */
  export interface DecipherivConstructor {
    /**
     * @example
     * ```ts
     * const c = new Decipheriv("aes-256-cbc", key, iv);
     * ```
     */
    new (
      algorithm: string,
      key: BinaryLike | Uint8Array | KeyObject | CryptoKey,
      iv: BinaryLike | Uint8Array | null,
      options?: CipherOptions,
    ): Decipher;
  }
  export const Decipheriv: DecipherivConstructor;

  /**
   * Parsed X.509 certificate (PEM or DER input).
   *
   * @since 0.0.0-alpha.28
   */
  export class X509Certificate {
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * ```
     */
    constructor(cert: string | Uint8Array | ArrayBufferView | ArrayBuffer);
    readonly subject: string;
    readonly issuer: string;
    readonly subjectAltName: string;
    readonly serialNumber: string;
    readonly validFrom: string;
    readonly validTo: string;
    readonly validFromDate: Date;
    readonly validToDate: Date;
    readonly notBefore: string;
    readonly notAfter: string;
    readonly fingerprint: string;
    readonly fingerprint256: string;
    readonly fingerprint512: string;
    readonly signatureAlgorithm: string;
    readonly signatureAlgorithmOid: string;
    readonly version: number;
    readonly ca: boolean;
    readonly raw: Uint8Array;
    readonly tbs: Uint8Array;
    readonly signature: Uint8Array;
    readonly extensions: Array<{ oid: string; critical: boolean; value: Uint8Array }>;
    readonly publicKey: KeyObject;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     *     * cert.checkIssuedBy(other);
     * ```
     */
    checkIssuedBy(other: X509Certificate): boolean;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.checkIssued(other);
     * ```
     */
    checkIssued(other: X509Certificate): boolean;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.checkPrivateKey(privateKey);
     * ```
     */
    checkPrivateKey(privateKey: KeyObject | object | CryptoKey): boolean;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.verify(publicKey);
     * ```
     */
    verify(publicKey: KeyObject | object | CryptoKey): boolean;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.toString();
     * ```
     */
    toString(): string;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.toLegacyObject();
     * ```
     */
    toLegacyObject(): Record<string, unknown>;
    /**
     * @example
     * ```ts
     * const cert = new X509Certificate(pem);
     * cert.toJSON();
     * ```
     */
    toJSON(): Record<string, unknown>;
  }

  /**
   * Legacy alias of `X509Certificate`.
   *
   * @since 0.0.0-alpha.28
   */
  export class Certificate extends X509Certificate {}

  /**
   * Elliptic-curve Diffie-Hellman key exchange (P-256, P-384, P-521).
   *
   * @since 0.0.0-alpha.28
   */
  export class ECDH {
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * ```
     */
    constructor(curveName: string);
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.generateKeys();
     * ```
     */
    generateKeys(encoding?: string, compressed?: boolean): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.getPublicKey();
     * ```
     */
    getPublicKey(encoding?: string, compressed?: boolean): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.getPrivateKey();
     * ```
     */
    getPrivateKey(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.setPublicKey(key);
     * ```
     */
    setPublicKey(key: BinaryLike | KeyObject | object, encoding?: string): this;
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.setPrivateKey(key);
     * ```
     */
    setPrivateKey(key: KeyObject | object): this;
    /**
     * @example
     * ```ts
     * const dh = new ECDH("prime256v1");
     * dh.computeSecret(otherPublicKey);
     * ```
     */
    computeSecret(
      otherPublicKey: BinaryLike | KeyObject | object,
      inputEncoding?: string,
      outputEncoding?: string,
    ): Uint8Array | string;
  }

  /**
   * Create an `ECDH` instance for `curveName`
   * (`"prime256v1"`, `"secp256r1"`, `"secp256r1"`, `"secp384r1"`,
   * `"secp521r1"`, `"P-256"`, `"P-384"`, or `"P-521"`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * const dh = createECDH("prime256v1");
   * ```
   */
  export function createECDH(curveName: string): ECDH;

  /**
   * Classic finite-field Diffie-Hellman (MODP) instance.
   *
   * @since 0.0.0-alpha.28
   */
  export class DiffieHellman {
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * ```
     */
    constructor(prime: BinaryLike | bigint | number, generator?: BinaryLike | bigint | number);
    verifyError: number;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     *     * dh.generateKeys();
     * ```
     */
    generateKeys(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.computeSecret(otherPublicKey);
     * ```
     */
    computeSecret(
      otherPublicKey: BinaryLike | bigint | number,
      inputEncoding?: string,
      outputEncoding?: string,
    ): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.getPublicKey();
     * ```
     */
    getPublicKey(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.getPrivateKey();
     * ```
     */
    getPrivateKey(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.setPublicKey(key);
     * ```
     */
    setPublicKey(key: BinaryLike | bigint | number, encoding?: string): this;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     *     * dh.setPrivateKey(key);
     * ```
     */
    setPrivateKey(key: BinaryLike | bigint | number, encoding?: string): this;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.getPrimeKey();
     * ```
     */
    getPrimeKey(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.getPrime();
     * ```
     */
    getPrime(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const dh = new DiffieHellman(prime, 2);
     * dh.getGenerator();
     * ```
     */
    getGenerator(encoding?: string): Uint8Array | string;
  }

  /**
   * Named MODP Diffie-Hellman group (`"modp14"`..`"modp18"`).
   *
   * @since 0.0.0-alpha.28
   */
  export class DiffieHellmanGroup {
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * ```
     */
    constructor(name: string);
    verifyError: number;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * group.generateKeys();
     * ```
     */
    generateKeys(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * group.computeSecret(otherPublicKey);
     * ```
     */
    computeSecret(
      otherPublicKey: BinaryLike | bigint | number,
      inputEncoding?: string,
      outputEncoding?: string,
    ): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * group.getPrime();
     * ```
     */
    getPrime(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * group.getGenerator();
     * ```
     */
    getGenerator(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     *     * group.getPublicKey();
     * ```
     */
    getPublicKey(encoding?: string): Uint8Array | string;
    /**
     * @example
     * ```ts
     * const group = new DiffieHellmanGroup("modp14");
     * group.getPrivateKey();
     * ```
     */
    getPrivateKey(encoding?: string): Uint8Array | string;
  }

  /**
   * Create a classic Diffie-Hellman instance from `prime` and `generator`.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * const dh = createDiffieHellman(prime, 2);
   * ```
   */
  export function createDiffieHellman(
    prime: BinaryLike | bigint | number,
    generator?: BinaryLike | bigint | number,
  ): DiffieHellman;

  /**
   * Create a named MODP Diffie-Hellman group (`"modp14"`..`"modp18"`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * const group = createDiffieHellmanGroup("modp14");
   * ```
   */
  export function createDiffieHellmanGroup(name: string): DiffieHellmanGroup;

  /**
   * Get a named MODP Diffie-Hellman group (`"modp14"`..`"modp18"`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * const group = getDiffieHellman("modp14");
   * ```
   */
  export function getDiffieHellman(name: string): DiffieHellmanGroup;

  /**
   * Asynchronously test whether `value` is prime.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * checkPrime(17n, (err, isPrime) => console.log(isPrime));
   * ```
   */
  export function checkPrime(
    value: bigint | number | BinaryLike,
    callback: (err: Error | null, isPrime: boolean) => void,
  ): void;

  /**
   * Synchronously test whether `value` is prime.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * checkPrimeSync(17n);
   * ```
   */
  export function checkPrimeSync(value: bigint | number | BinaryLike): boolean;

  /**
   * Asynchronously generate a prime of `size` bits.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * generatePrime(64, (err, prime) => console.log(prime));
   * ```
   */
  export function generatePrime(
    size: number,
    options?: { add?: bigint | number; safe?: boolean },
    callback?: (err: Error | null, prime: ArrayBuffer) => void,
  ): void;

  /**
   * Synchronously generate a prime of `size` bits. Sizes above 8192 bits
   * are rejected with `ERR_OUT_OF_RANGE`.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * generatePrimeSync(64);
   * ```
   */
  export function generatePrimeSync(
    size: number,
    options?: { add?: bigint | number; safe?: boolean },
  ): ArrayBuffer;

  /**
   * Asynchronously generate a symmetric key (`"aes"` or `"hmac"`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * generateKey("hmac", (err, key) => console.log(key));
   * ```
   */
  export function generateKey(
    type: string,
    options?: { length?: number } | ((err: Error | null, key: KeyObject) => void),
    callback?: (err: Error | null, key: KeyObject) => void,
  ): void;

  /**
   * Synchronously generate a symmetric key (`"aes"` or `"hmac"`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * generateKeySync("hmac");
   * ```
   */
  export function generateKeySync(type: string, options?: { length?: number }): KeyObject;

  /**
   * Encrypt raw data with an RSA private key (PKCS#1 v1.5 block type 1).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * privateEncrypt(privateKey, data);
   * ```
   */
  export function privateEncrypt(
    key: KeyObject | object,
    buffer: BinaryLike,
  ): Uint8Array;

  /**
   * Decrypt raw data with an RSA public key (inverse of `privateEncrypt`).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * publicDecrypt(publicKey, data);
   * ```
   */
  export function publicDecrypt(
    key: KeyObject | object,
    buffer: BinaryLike,
  ): Uint8Array;

  /**
   * List supported cipher names.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * getCiphers();
   * ```
   */
  export function getCiphers(): string[];

  /**
   * List supported curve names.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * getCurves();
   * ```
   */
  export function getCurves(): string[];

  /**
   * Information about a supported cipher, or `undefined` when unknown.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * getCipherInfo("aes-256-gcm");
   * ```
   */
  export function getCipherInfo(name: string):
    | {
        mode: string;
        name: string;
        nid: number;
        keyLength: number;
        blockSize: number;
        ivLength?: number;
      }
    | undefined;

  /**
   * Whether FIPS mode is enabled (always `0` in this build).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * getFips();
   * ```
   */
  export function getFips(): number;

  /**
   * Request FIPS mode (`0` or `1`); a no-op returning `0` in this build.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * setFips(0);
   * ```
   */
  export function setFips(mode: number): number;

  /**
   * Secure-heap usage information (zeroed in this build).
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * secureHeapUsed();
   * ```
   */
  export function secureHeapUsed(): {
    total: number;
    used: number;
    utilization: number | null;
    min: number;
  };

  /**
   * Fill a TypedArray with cryptographically strong random bytes
   * (at most 65536 bytes) and return it.
   *
   * @example
   * ```ts
   * getRandomValues(new Uint8Array(16));
   * ```
   * @since 0.0.0-alpha.28
   */
  export function getRandomValues<T extends ArrayBufferView>(array: T): T;

  /**
   * Generate a version-7 (Unix epoch millisecond) UUID string.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * randomUUIDv7();
   * ```
   */
  export function randomUUIDv7(): string;

  /**
   * WebCrypto `SubtleCrypto` interface (same object as `webcrypto.subtle`).
   *
   * @since 0.0.0-alpha.28
   */
  export const subtle: SubtleCrypto;

  /**
   * Argon2 key derivation. Not supported in this build; throws
   * `ERR_CRYPTO_UNSUPPORTED_OPERATION`.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * argon2("argon2id", input, salt, 32, {}, (err, key) => {});
   * ```
   */
  export function argon2(
    algorithm: string,
    input: BinaryLike,
    salt: BinaryLike,
    keylen: number,
    options?: object,
    callback?: (err: Error | null, derivedKey: Uint8Array) => void,
  ): void;

  /**
   * Synchronous Argon2 key derivation. Not supported in this build.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * argon2Sync("argon2id", input, salt, 32, {});
   * ```
   */
  export function argon2Sync(
    algorithm: string,
    input: BinaryLike,
    salt: BinaryLike,
    keylen: number,
    options?: object,
  ): Uint8Array;

  /**
   * ML-KEM encapsulation. Not supported in this build.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * encapsulate(publicKey);
   * ```
   */
  export function encapsulate(key: KeyObject | object): { sharedSecret: Uint8Array; encapKey: Uint8Array };

  /**
   * ML-KEM decapsulation. Not supported in this build.
   *
   * @since 0.0.0-alpha.28
   * @example
   * ```ts
   * decapsulate(privateKey, encapKey);
   * ```
   */
  export function decapsulate(key: KeyObject | object, encapKey: Uint8Array): Uint8Array;

  /**
   * Default export mirroring `node:crypto` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Generate cryptographically strong random bytes. @since 0.0.0-alpha.0 */
    randomBytes: typeof randomBytes;
    /** Generate an RFC 4122/9562 v4 UUID string. @since 0.0.0-alpha.0 */
    randomUUID: typeof randomUUID;
    /** Generate a version-7 UUID string. @since 0.0.0-alpha.28 */
    randomUUIDv7: typeof randomUUIDv7;
    /** Create an incremental hash object. @since 0.0.0-alpha.0 */
    createHash: typeof createHash;
    /** Create an incremental HMAC object. @since 0.0.0-alpha.0 */
    createHmac: typeof createHmac;
    /** Derive a key using PBKDF2-HMAC. @since 0.0.0-alpha.0 */
    pbkdf2Sync: typeof pbkdf2Sync;
    /** Compare two equal-length buffers in constant time. @since 0.0.0-alpha.0 */
    timingSafeEqual: typeof timingSafeEqual;
    /** Create a symmetric encryption cipher. @since 0.0.0-alpha.2 */
    createCipheriv: typeof createCipheriv;
    /** Create a symmetric decryption decipher. @since 0.0.0-alpha.2 */
    createDecipheriv: typeof createDecipheriv;
    /** Synchronously derive a key using scrypt. @since 0.0.0-alpha.2 */
    scryptSync: typeof scryptSync;
    /** Asynchronously derive a key using scrypt. @since 0.0.0-alpha.2 */
    scrypt: typeof scrypt;
    /** Synchronously derive a key using HKDF. @since 0.0.0-alpha.2 */
    hkdfSync: typeof hkdfSync;
    /** Asynchronously derive a key using HKDF. @since 0.0.0-alpha.2 */
    hkdf: typeof hkdf;
    /** Asynchronously derive a key using PBKDF2-HMAC. @since 0.0.0-alpha.2 */
    pbkdf2: typeof pbkdf2;
    /** Compute a one-shot cryptographic hash. @since 0.0.0-alpha.2 */
    hash: typeof hash;
    /** Generate a uniformly distributed random integer. @since 0.0.0-alpha.2 */
    randomInt: typeof randomInt;
    /** Synchronously fill a buffer with random bytes. @since 0.0.0-alpha.2 */
    randomFillSync: typeof randomFillSync;
    /** Asynchronously fill a buffer with random bytes. @since 0.0.0-alpha.2 */
    randomFill: typeof randomFill;
    /** List supported hash algorithm names. @since 0.0.0-alpha.2 */
    getHashes: typeof getHashes;
    /** Web Cryptography API interface. @since 0.0.0-alpha.2 */
    readonly webcrypto: WebCrypto;
    /** Cryptographic constants. @since 0.0.0-alpha.2 */
    readonly constants: CryptoConstants;
    KeyObject: typeof KeyObject;
    createSecretKey: typeof createSecretKey;
    createPrivateKey: typeof createPrivateKey;
    createPublicKey: typeof createPublicKey;
    createSign: typeof createSign;
    createVerify: typeof createVerify;
    sign: typeof sign;
    verify: typeof verify;
    generateKeyPairSync: typeof generateKeyPairSync;
    generateKeyPair: typeof generateKeyPair;
    diffieHellman: typeof diffieHellman;
    publicEncrypt: typeof publicEncrypt;
    privateDecrypt: typeof privateDecrypt;
    privateEncrypt: typeof privateEncrypt;
    publicDecrypt: typeof publicDecrypt;
    Hash: typeof Hash;
    Hmac: typeof Hmac;
    Sign: typeof Sign;
    Verify: typeof Verify;
    Cipheriv: typeof Cipheriv;
    Decipheriv: typeof Decipheriv;
    X509Certificate: typeof X509Certificate;
    Certificate: typeof Certificate;
    ECDH: typeof ECDH;
    createECDH: typeof createECDH;
    DiffieHellman: typeof DiffieHellman;
    createDiffieHellman: typeof createDiffieHellman;
    DiffieHellmanGroup: typeof DiffieHellmanGroup;
    createDiffieHellmanGroup: typeof createDiffieHellmanGroup;
    getDiffieHellman: typeof getDiffieHellman;
    checkPrime: typeof checkPrime;
    checkPrimeSync: typeof checkPrimeSync;
    generatePrime: typeof generatePrime;
    generatePrimeSync: typeof generatePrimeSync;
    generateKey: typeof generateKey;
    generateKeySync: typeof generateKeySync;
    getCiphers: typeof getCiphers;
    getCurves: typeof getCurves;
    getCipherInfo: typeof getCipherInfo;
    getFips: typeof getFips;
    setFips: typeof setFips;
    secureHeapUsed: typeof secureHeapUsed;
    getRandomValues: typeof getRandomValues;
    randomUUIDv7: typeof randomUUIDv7;
    subtle: typeof subtle;
    argon2: typeof argon2;
    argon2Sync: typeof argon2Sync;
    encapsulate: typeof encapsulate;
    decapsulate: typeof decapsulate;
  };
  /**
   * Default export object providing all `node:crypto` functions.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
