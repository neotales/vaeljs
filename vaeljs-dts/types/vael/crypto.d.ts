/**
 * Symmetric AES-256 encryption, SHA-2 hashes/HMACs, PBKDF2, scrypt, bcrypt, and Shamir secret sharing.
 *
 * Automatic backing-store zeroization on GC applies to V8 (`vjs`) Shamir
 * outputs. Lite (`vjs-lite`) copies Shamir outputs into standard QuickJS
 * `Uint8Array`s; callers that need the copy cleared immediately should
 * `.fill(0)` after use. HMAC key material in Rust is wrapped in zeroizing
 * buffers, and dropping an HMAC state wipes its digest cores when `hmac` and
 * `sha2` are built with `zeroize`.
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`)
 * with both synchronous APIs and worker-pool `*Async` APIs (on `wasm32`,
 * synchronous APIs work identically and `*Async` helpers execute inline rather
 * than on a worker pool).
 *
 * @example
 * ```ts
 * import { createHash, decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
 *
 * const key = generateEnvelopeKey();
 * const envelope = encrypt(key, new Uint8Array([1, 2, 3, 4]));
 * const plain = decrypt(key, envelope);
 * const digest = createHash("sha256").update("hello").digest("hex");
 * console.log(plain.length, digest);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:crypto" {
  /**
   * Supported SHA-2 hash algorithms (case-insensitive).
   *
   * @since 0.0.0-alpha.0
   */
  export type HashAlgorithm = "sha256" | "sha384" | "sha512";

  /** HMAC algorithms. SHA-1 is available only for legacy MAC interoperability. */
  export type HmacAlgorithm = "sha1" | HashAlgorithm;

  /**
   * Supported symmetric cipher algorithms (case-insensitive).
   *
   * @since 0.0.0-alpha.0
   */
  export type CipherAlgorithm = "aes-256-cbc" | "aes-256-gcm";

  /**
   * Supported string input encoding (UTF-8 only, case-insensitive).
   *
   * @since 0.0.0-alpha.0
   */
  export type InputEncoding = "utf8" | "utf-8";

  /**
   * Supported digest output encodings (case-insensitive).
   *
   * @since 0.0.0-alpha.0
   */
  export type DigestEncoding = "hex" | "base64" | "base64url" | "latin1" | "binary";

  /**
   * Options accepted by `createEncryptor` and `createDecryptor` (`aes-256-cbc`
   * only; `aes-256-gcm` accepts no options).
   *
   * @since 0.0.0-alpha.0
   */
  export interface CipherOptions {
    /**
     * Enable or disable PKCS#7 padding for `aes-256-cbc` (default: `true`).
     *
     * @since 0.0.0-alpha.0
     */
    padding?: boolean;
  }

  /**
   * Options accepted by `blake3`, `blake3Keyed`, and `blake3DeriveKey`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Blake3Options {
    /**
     * Output XOF digest length in bytes (`1..=65_536`, default: `32`).
     *
     * @since 0.0.0-alpha.2
     */
    outputLength?: number;
  }

  /**
   * Options accepted by `blake2b` and `blake2s`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Blake2Options {
    /**
     * Output digest length in bytes (`1..=64` for `blake2b`, default `64`;
     * `1..=32` for `blake2s`, default `32`).
     *
     * @since 0.0.0-alpha.2
     */
    outputLength?: number;

    /**
     * Optional MAC key bytes (`0..=64` for `blake2b`, `0..=32` for `blake2s`;
     * an empty `Uint8Array` behaves as unkeyed per RFC 7693 Section 2.5).
     *
     * @since 0.0.0-alpha.2
     */
    key?: Uint8Array;
  }

  /**
   * Frozen share record produced by `shamirSplit` / `shamirSplitAsync` and
   * consumed by `shamirCombine` / `shamirCombineAsync`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ShamirShare {
    /**
     * One-based GF(256) share index (`1..=255`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly index: number;

    /**
     * Share bytes (same length as the secret; record property is frozen, array elements remain mutable).
     *
     * @since 0.0.0-alpha.0
     */
    readonly value: Uint8Array;
  }

  /**
   * Error codes reported on `Error.code` by `vael:crypto` operations.
   *
   * @since 0.0.0-alpha.0
   */
  export type CryptoErrorCode =
    | "VAEL_CRYPTO_KEY"
    | "VAEL_CRYPTO_FORMAT"
    | "VAEL_CRYPTO_AUTH"
    | "VAEL_CRYPTO_RANDOM"
    | "VAEL_CRYPTO_LIMIT"
    | "VAEL_CRYPTO_DETACHED"
    | "VAEL_CRYPTO_SHARED"
    | "VAEL_CRYPTO_ALGORITHM"
    | "VAEL_CRYPTO_IV"
    | "VAEL_CRYPTO_TAG"
    | "VAEL_CRYPTO_PADDING"
    | "VAEL_CRYPTO_STATE"
    | "VAEL_CRYPTO_CLOSED"
    | "VAEL_CRYPTO_UNSUPPORTED"
    | "VAEL_CRYPTO_TOO_MANY_OBJECTS"
    | "VAEL_CRYPTO_ENCODING"
    | "VAEL_CRYPTO_DIGESTED"
    | "VAEL_CRYPTO_BUSY"
    | "VAEL_CRYPTO_NO_EXECUTOR"
    | "VAEL_CRYPTO_INTERNAL"
    | "VAEL_CRYPTO_SHAMIR_DUPLICATE"
    | "VAEL_CRYPTO_SHAMIR_LENGTH"
    | "VAEL_CRYPTO_SHAMIR_SHARED";

  /**
   * Bounded, stateful synchronous AES-256-CBC or AES-256-GCM cipher returned
   * by `createEncryptor` or `createDecryptor`.
   *
   * Call `close()` or `dispose()` in a `finally` block (even after `final()`)
   * to stay within the per-runtime open-object (64) and buffered-byte (64 MiB) caps.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Cipher {
    /**
     * Accumulate bytes or a UTF-8 string into the cipher (at most 8 MiB total per cipher object).
     * Buffers the chunk. Output is produced by `final()`. The total buffered
     * input for one cipher object is at most 8 MiB, not 8 MiB per call.
     *
     * @param data Input bytes or UTF-8 string (at most 8 MiB total per cipher object).
     * @param encoding Optional string input encoding (`"utf8"` / `"utf-8"` when `data` is a string).
     * @returns This cipher, so `update` can be chained. Finalized bytes are returned by `final()`.
     * @throws {TypeError} on wrong argument types or supplying an encoding with binary input.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-gcm", randomBytes(32), randomBytes(12));
     * try {
     *   enc.update("chunk-1", "utf8");
     *   console.log(enc.final().byteLength);
     * } finally {
     *   enc.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    update(data: Uint8Array | string, encoding?: InputEncoding): this;

    /**
     * Perform the cipher operation over all buffered input and finalize the
     * cipher. For GCM decryption, verifies the authentication tag before
     * returning any plaintext.
     *
     * @returns Finalized ciphertext or authenticated plaintext bytes.
     * @throws {TypeError} when any argument is supplied.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, `"VAEL_CRYPTO_AUTH"`, `"VAEL_CRYPTO_PADDING"`, `"VAEL_CRYPTO_TAG"`, or `"VAEL_CRYPTO_LIMIT"`.
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-cbc", randomBytes(32), randomBytes(16));
     * try {
     *   enc.update("secret");
     *   const ciphertext = enc.final();
     *   console.log(ciphertext.byteLength);
     * } finally {
     *   enc.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    final(): Uint8Array;

    /**
     * Set GCM associated data (`aes-256-gcm` only, at most once before
     * `update` or `final`; max 8 MiB).
     *
     * @param aad Associated authenticated data bytes (max 8 MiB).
     * @returns `this` for chaining.
     * @throws {TypeError} when `aad` is not a `Uint8Array` or arity is wrong.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, `"VAEL_CRYPTO_UNSUPPORTED"`, or `"VAEL_CRYPTO_LIMIT"`.
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-gcm", randomBytes(32), randomBytes(12));
     * try {
     *   enc.setAAD(new Uint8Array([1, 2])).update("payload");
     *   console.log(enc.final().byteLength);
     * } finally {
     *   enc.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    setAAD(aad: Uint8Array): this;

    /**
     * Set the expected 16-byte GCM authentication tag before `final()`
     * (`aes-256-gcm` decryptors only).
     *
     * @param tag Expected 16-byte GCM authentication tag.
     * @returns `this` for chaining.
     * @throws {TypeError} when `tag` is not a `Uint8Array` or arity is wrong.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, `"VAEL_CRYPTO_UNSUPPORTED"`, or `"VAEL_CRYPTO_TAG"`.
     * @example
     * ```ts
     * import { createDecryptor, createEncryptor, randomBytes } from "vael:crypto";
     *
     * const key = randomBytes(32);
     * const iv = randomBytes(12);
     * const enc = createEncryptor("aes-256-gcm", key, iv);
     * enc.update("msg");
     * const ct = enc.final();
     * const tag = enc.getAuthTag();
     * enc.close();
     * const dec = createDecryptor("aes-256-gcm", key, iv);
     * dec.setAuthTag(tag).update(ct);
     * console.log(dec.final().byteLength);
     * dec.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    setAuthTag(tag: Uint8Array): this;

    /**
     * Return the 16-byte GCM authentication tag produced by `final()`
     * (`aes-256-gcm` encryptors only, after `final()`).
     *
     * @returns The 16-byte GCM authentication tag.
     * @throws {TypeError} when any argument is supplied.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, or `"VAEL_CRYPTO_UNSUPPORTED"`.
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-gcm", randomBytes(32), randomBytes(12));
     * try {
     *   enc.update("data");
     *   enc.final();
     *   console.log(enc.getAuthTag().byteLength); // 16
     * } finally {
     *   enc.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    getAuthTag(): Uint8Array;

    /**
     * Enable or disable CBC PKCS#7 padding before `final()` (`aes-256-cbc` only).
     *
     * @param enabled Whether PKCS#7 padding is enabled (`true` by default).
     * @returns `this` for chaining.
     * @throws {TypeError} when `enabled` is not a boolean or arity is wrong.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_STATE"`, or `"VAEL_CRYPTO_UNSUPPORTED"`.
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-cbc", randomBytes(32), randomBytes(16));
     * try {
     *   enc.setAutoPadding(false).update(new Uint8Array(16));
     *   console.log(enc.final().byteLength); // 16
     * } finally {
     *   enc.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    setAutoPadding(enabled: boolean): this;

    /**
     * Release this cipher's native slot and buffered bytes. Idempotent.
     * Later calls throw `VAEL_CRYPTO_CLOSED`.
     *
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-gcm", randomBytes(32), randomBytes(12));
     * enc.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): void;

    /**
     * Alias for `close()`. Idempotent.
     *
     * @example
     * ```ts
     * import { createEncryptor, randomBytes } from "vael:crypto";
     *
     * const enc = createEncryptor("aes-256-gcm", randomBytes(32), randomBytes(12));
     * enc.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    dispose(): void;
  }

  /**
   * Synchronous incremental SHA-2 hash or HMAC returned by `createHash` or
   * `createHmac`.
   *
   * Open digest objects are capped at 1024 per runtime; call `close()` or
   * `dispose()` if not calling `digest()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Hash {
    /**
     * Add bytes or a UTF-8 string (at most 16 MiB total per hash object).
     *
     * @param data Input bytes or UTF-8 string (max 16 MiB).
     * @param encoding Optional string encoding (`"utf8"` / `"utf-8"` when `data` is a string).
     * @returns `this` for chaining.
     * @throws {TypeError} on wrong argument types or supplying an encoding with binary input.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_DIGESTED"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
     * @example
     * ```ts
     * import { createHash } from "vael:crypto";
     *
     * const hash = createHash("sha256").update("part-1").update("part-2");
     * console.log(hash.digest("hex"));
     * ```
     * @since 0.0.0-alpha.0
     */
    update(data: Uint8Array | string, encoding?: InputEncoding): this;

    /**
     * Consume the hash state and return raw digest bytes.
     *
     * @returns Raw digest bytes.
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_DIGESTED"`, or `"VAEL_CRYPTO_LIMIT"`.
     * @example
     * ```ts
     * import { createHash } from "vael:crypto";
     *
     * const raw = createHash("sha256").update("hello").digest();
     * console.log(raw.byteLength); // 32
     * ```
     * @example
     * ```ts
     * import { createHash } from "vael:crypto";
     *
     * const hex = createHash("sha256").update("hello").digest("hex");
     * console.log(hex.length); // 64
     * ```
     * @since 0.0.0-alpha.0
     */
    digest(): Uint8Array;

    /**
     * Consume the hash state and return the digest encoded as a string.
     *
     * @param encoding Output digest encoding (`"hex"`, `"base64"`, `"base64url"`, `"latin1"`, or `"binary"`).
     * @returns Encoded digest string.
     * @throws {TypeError} on unsupported encoding (checked before consuming state).
     * @throws {Error} with `code` `"VAEL_CRYPTO_CLOSED"`, `"VAEL_CRYPTO_DIGESTED"`, or `"VAEL_CRYPTO_LIMIT"`.
     * @since 0.0.0-alpha.0
     */
    digest(encoding: DigestEncoding): string;

    /**
     * Release native state without producing a digest. Idempotent.
     *
     * @example
     * ```ts
     * import { createHash } from "vael:crypto";
     *
     * const hash = createHash("sha256").update("partial");
     * hash.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): void;

    /**
     * Alias for `close()`. Idempotent.
     *
     * @example
     * ```ts
     * import { createHmac } from "vael:crypto";
     *
     * const hmac = createHmac("sha256", "key").update("partial");
     * hmac.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    dispose(): void;
  }

  /**
   * Generate a 32-byte AES-256 key from the operating system CSPRNG.
   *
   * Retire keys well before `2^32` encryptions under AES-GCM.
   *
   * @returns A fresh 32-byte random `Uint8Array` key.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `code = "VAEL_CRYPTO_RANDOM"` when the CSPRNG fails.
   * @example
   * ```ts
   * import { generateEnvelopeKey } from "vael:crypto";
   *
   * const key = generateEnvelopeKey();
   * console.log(key.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.0
   */
  export function generateEnvelopeKey(): Uint8Array;

  /**
   * Synchronously read `length` bytes (`0..=8_388_608`) from the OS CSPRNG.
   *
   * @param length Non-negative integer up to 8 MiB (`8_388_608`).
   * @returns Random bytes of length `length`.
   * @throws {TypeError} when `length` is not a number or arity is wrong.
   * @throws {RangeError} when `length` is not an integer in `0..=8_388_608`.
   * @throws {Error} with `code = "VAEL_CRYPTO_RANDOM"` when the CSPRNG fails.
   * @example
   * ```ts
   * import { randomBytes } from "vael:crypto";
   *
   * const nonce = randomBytes(12);
   * console.log(nonce.byteLength); // 12
   * ```
   * @since 0.0.0-alpha.0
   */
  export function randomBytes(length: number): Uint8Array;

  /**
   * Uniform random integer in `[min, max)` from the OS CSPRNG.
   *
   * Both bounds must be safe integers (`-(2^53 - 1)` through `2^53 - 1`,
   * `±9_007_199_254_740_991`) and `min < max`. `max - min` must be at most
   * `2^48 - 1`. The result is exact as a JavaScript number and is never
   * rounded onto `max`.
   *
   * @throws {TypeError} when a bound is not a number or the arity is wrong.
   * @throws {RangeError} when a bound is not a safe integer.
   * @throws {Error} with `code = "VAEL_CRYPTO_LIMIT"` when `max <= min` or the
   * span exceeds `2^48 - 1`, or `"VAEL_CRYPTO_RANDOM"` when the CSPRNG fails.
   * @example
   * ```ts
   * import { randomInt } from "vael:crypto";
   * const n = randomInt(0, 10);
   * void n;
   * ```
   */
  export function randomInt(min: number, max: number): number;

  /**
   * Constant-time `Uint8Array` equality.
   *
   * Both arguments must be non-detached, non-shared `Uint8Array`s of at most
   * 8 MiB (`8_388_608` bytes). Unequal lengths return `false` without copying
   * either view. Equal lengths are compared with a full XOR fold.
   *
   * @throws {TypeError} when an argument is not a `Uint8Array`.
   * @throws {Error} with `code = "VAEL_CRYPTO_DETACHED"` for a detached or
   * out-of-bounds view, `"VAEL_CRYPTO_SHARED"` for a `SharedArrayBuffer` view,
   * or `"VAEL_CRYPTO_LIMIT"` when either view exceeds 8 MiB.
   * @example
   * ```ts
   * import { timingSafeEqual } from "vael:crypto";
   * const same = timingSafeEqual(new Uint8Array([1]), new Uint8Array([1]));
   * void same;
   * ```
   */
  export function timingSafeEqual(a: Uint8Array, b: Uint8Array): boolean;

  /**
   * Full-length constant-time HMAC verification. Truncated tags return `false`.
   *
   * `algorithm` is `sha1`, `sha256`, `sha384`, or `sha512`. A string key or
   * data is UTF-8. Shared or detached views fail before the MAC runs.
   *
   * @throws {TypeError} when an argument has the wrong type or the arity is not 4.
   * @throws {Error} with `code = "VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`,
   * `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_SHARED"`.
   * @example
   * ```ts
   * import { hmacVerify } from "vael:crypto";
   * const ok = hmacVerify("sha256", new Uint8Array(32), "data", new Uint8Array(32));
   * void ok;
   * ```
   */
  export function hmacVerify(
    algorithm: "sha1" | "sha256" | "sha384" | "sha512",
    key: Uint8Array | string,
    data: Uint8Array | string,
    tag: Uint8Array,
  ): boolean;

  /**
   * Asynchronous {@link hmacVerify} on the crypto blocking pool.
   *
   * The boolean result is decoded without reading `Uint8Array.prototype`.
   * Rejects with the same codes as {@link hmacVerify}, plus
   * `"VAEL_CRYPTO_BUSY"` and `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { hmacVerifyAsync } from "vael:crypto";
   * const ok = await hmacVerifyAsync("sha256", new Uint8Array(32), "data", new Uint8Array(32));
   * void ok;
   * ```
   */
  export function hmacVerifyAsync(
    algorithm: "sha1" | "sha256" | "sha384" | "sha512",
    key: Uint8Array | string,
    data: Uint8Array | string,
    tag: Uint8Array,
  ): Promise<boolean>;

  /**
   * RFC 7914 scrypt.
   *
   * `N` is `2^logN`. Defaults are `N = 16384` (`logN = 14`), `r = 8`, `p = 1`,
   * and `maxmem = 32 MiB`. `logN` is `1..=30`. `N`, when set, wins over `logN`
   * and must be a power of two from 2 through `2^30`. `maxmem` is `1` through
   * 64 MiB (`67_108_864`). The module cap is below the library's 128 MiB ceiling
   * so one `scryptAsync` call — scratch `128 * N * r * (p + 1)` plus password,
   * salt, and `keyLen`, each at most 1 MiB — fits the shared 80 MiB pending
   * budget. Password, salt, and derived-key copies are zeroized on drop. The
   * pinned `scrypt` 0.12.0 crate does not wipe its internal ROMix scratch.
   *
   * Options must be a plain data object. Proxies, arrays, accessors, symbol
   * keys, and unknown keys are rejected without running getters.
   *
   * @throws {TypeError} for a bad argument or options object.
   * @throws {RangeError} for an invalid `N`, `logN`, `r`, `p`, or `keyLen`.
   * @throws {Error} with `code = "VAEL_CRYPTO_LIMIT"` when an input, `keyLen`,
   * `maxmem`, or the scratch formula exceeds its cap, `"VAEL_CRYPTO_SHARED"`,
   * `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_INTERNAL"`.
   * @example
   * ```ts
   * import { scrypt } from "vael:crypto";
   * const key = scrypt("password", "salt", 32);
   * void key;
   * ```
   */
  export function scrypt(
    password: Uint8Array | string,
    salt: Uint8Array | string,
    keyLen: number,
    options?: { N?: number; logN?: number; r?: number; p?: number; maxmem?: number },
  ): Uint8Array;

  /**
   * Asynchronous {@link scrypt} on the crypto blocking pool.
   *
   * Charges password + salt + `keyLen` + scratch (`128 * N * r * (p + 1)`,
   * capped by `maxmem` ≤ 64 MiB) against the shared 80 MiB pending budget.
   * A single maximum-valid call fits. A second concurrent call that would
   * exceed that budget rejects with `"VAEL_CRYPTO_BUSY"`.
   * @example
   * ```ts
   * import { scryptAsync } from "vael:crypto";
   * const key = await scryptAsync("password", "salt", 32);
   * void key;
   * ```
   */
  export function scryptAsync(
    password: Uint8Array | string,
    salt: Uint8Array | string,
    keyLen: number,
    options?: { N?: number; logN?: number; r?: number; p?: number; maxmem?: number },
  ): Promise<Uint8Array>;

  /**
   * Synchronously encrypt `plaintext` (max 8 MiB) into a versioned NEO1
   * AES-256-GCM envelope with a fresh random 96-bit nonce.
   *
   * @param key Exactly 32 bytes.
   * @param plaintext Up to 8 MiB (`8_388_608` bytes).
   * @param associatedData Optional authenticated non-encrypted bytes (max 8 MiB).
   * @returns Versioned NEO1 authenticated envelope bytes.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {Error} with `code` `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_RANDOM"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
   * @example
   * ```ts
   * import { decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
   *
   * const key = generateEnvelopeKey();
   * const sealed = encrypt(key, new Uint8Array([10, 20, 30]));
   * console.log(decrypt(key, sealed));
   * ```
   * @example
   * ```ts
   * import { decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
   *
   * const key = generateEnvelopeKey();
   * const aad = new Uint8Array([1, 2]);
   * const sealed = encrypt(key, new Uint8Array([10, 20, 30]), aad);
   * console.log(decrypt(key, sealed, aad));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function encrypt(
    key: Uint8Array,
    plaintext: Uint8Array,
    associatedData?: Uint8Array,
  ): Uint8Array;

  /**
   * Synchronously verify and decrypt a NEO1 AES-256-GCM envelope.
   *
   * Returns no plaintext when tag verification fails.
   *
   * @param key Exactly 32 bytes.
   * @param envelope Up to 8 MiB + 34 bytes.
   * @param associatedData Must match the value passed to `encrypt`.
   * @returns Authenticated plaintext bytes.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {Error} with `code` `"VAEL_CRYPTO_AUTH"`, `"VAEL_CRYPTO_FORMAT"`, `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
   * @example
   * ```ts
   * import { decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
   *
   * const key = generateEnvelopeKey();
   * const sealed = encrypt(key, new Uint8Array([1, 2, 3]));
   * console.log(decrypt(key, sealed));
   * ```
   * @example
   * ```ts
   * import { decrypt, encrypt, generateEnvelopeKey } from "vael:crypto";
   *
   * const key = generateEnvelopeKey();
   * const aad = new TextEncoder().encode("tenant:42");
   * const sealed = encrypt(key, new TextEncoder().encode("token"), aad);
   * console.log(new TextDecoder().decode(decrypt(key, sealed, aad)));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function decrypt(
    key: Uint8Array,
    envelope: Uint8Array,
    associatedData?: Uint8Array,
  ): Uint8Array;

  /**
   * Create a bounded stateful encryptor for `"aes-256-cbc"` or `"aes-256-gcm"`.
   *
   * @param algorithm `"aes-256-cbc"` or `"aes-256-gcm"` (case-insensitive).
   * @param key Exactly 32 bytes.
   * @param iv 16 bytes for CBC, 12 bytes for GCM.
   * @param options CBC only (`{ padding?: boolean }`).
   * @returns Stateful `Cipher` encryptor instance; call `close()` in `finally`.
   * @throws {TypeError} on invalid arguments or unsupported options.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_IV"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_TOO_MANY_OBJECTS"`.
   * @example
   * ```ts
   * import { createDecryptor, createEncryptor, randomBytes } from "vael:crypto";
   *
   * const key = randomBytes(32);
   * const iv = randomBytes(12);
   * const enc = createEncryptor("aes-256-gcm", key, iv);
   * try {
   *   enc.update("secret");
   *   const ct = enc.final();
   *   const tag = enc.getAuthTag();
   *   const dec = createDecryptor("aes-256-gcm", key, iv);
   *   try {
   *     dec.setAuthTag(tag);
   *     dec.update(ct);
   *     console.log(dec.final().byteLength);
   *   } finally {
   *     dec.close();
   *   }
   * } finally {
   *   enc.close();
   * }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createEncryptor(
    algorithm: CipherAlgorithm,
    key: Uint8Array,
    iv: Uint8Array,
    options?: CipherOptions,
  ): Cipher;

  /**
   * Create a bounded stateful decryptor for `"aes-256-cbc"` or `"aes-256-gcm"`.
   *
   * GCM decryptors must call `setAuthTag(tag)` before `final()`.
   *
   * @param algorithm `"aes-256-cbc"` or `"aes-256-gcm"` (case-insensitive).
   * @param key Exactly 32 bytes.
   * @param iv 16 bytes for CBC, 12 bytes for GCM.
   * @param options CBC only (`{ padding?: boolean }`).
   * @returns Stateful `Cipher` decryptor instance; call `close()` in `finally`.
   * @throws {TypeError} on invalid arguments or unsupported options.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_IV"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_TOO_MANY_OBJECTS"`.
   * @example
   * ```ts
   * import { createDecryptor, createEncryptor, randomBytes } from "vael:crypto";
   *
   * const key = randomBytes(32);
   * const iv = randomBytes(16);
   * const enc = createEncryptor("aes-256-cbc", key, iv);
   * enc.update("hello");
   * const ct = enc.final();
   * enc.close();
   * const dec = createDecryptor("aes-256-cbc", key, iv);
   * try {
   *   dec.update(ct);
   *   console.log(new TextDecoder().decode(dec.final())); // "hello"
   * } finally {
   *   dec.close();
   * }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createDecryptor(
    algorithm: CipherAlgorithm,
    key: Uint8Array,
    iv: Uint8Array,
    options?: CipherOptions,
  ): Cipher;

  /**
   * Create a synchronous incremental SHA-2 hash (`"sha256"`, `"sha384"`, or `"sha512"`).
   *
   * @param algorithm SHA-2 algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @returns Incremental `Hash` instance.
   * @throws {TypeError} on wrong argument type or arity.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"` or `"VAEL_CRYPTO_TOO_MANY_OBJECTS"`.
   * @example
   * ```ts
   * import { createHash } from "vael:crypto";
   *
   * const hex = createHash("sha256").update("vael").digest("hex");
   * console.log(hex);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createHash(algorithm: HashAlgorithm): Hash;

  /**
   * Create a synchronous incremental HMAC.
   *
   * @param algorithm HMAC algorithm (`"sha1"`, `"sha256"`, `"sha384"`, or `"sha512"`).
   * @param key Key bytes or UTF-8 string (max 1 MiB).
   * @returns Incremental `Hash` HMAC instance.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_TOO_MANY_OBJECTS"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
   * @example
   * ```ts
   * import { createHmac } from "vael:crypto";
   *
   * const mac = createHmac("sha256", "secret-key").update("payload").digest("hex");
   * console.log(mac);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function createHmac(algorithm: HmacAlgorithm, key: Uint8Array | string): Hash;

  /**
   * Compute a one-shot SHA-2 digest on the bounded worker pool (max 64 pending
   * jobs / 64 MiB total across async crypto workers; input max 16 MiB).
   *
   * Rejects with `VAEL_CRYPTO_BUSY` if the worker budget is exhausted.
   *
   * @param algorithm SHA-2 algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param data Input bytes or UTF-8 string (max 16 MiB).
   * @returns Promise resolving to raw digest bytes.
   * @throws {TypeError} on invalid arguments.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { hashAsync } from "vael:crypto";
   *
   * const bytes = await hashAsync("sha256", new Uint8Array([1, 2, 3]));
   * console.log(bytes.byteLength); // 32
   * ```
   * @example
   * ```ts
   * import { hashAsync } from "vael:crypto";
   *
   * const hex = await hashAsync("sha256", "hello", "hex");
   * console.log(hex);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function hashAsync(algorithm: HashAlgorithm, data: Uint8Array | string): Promise<Uint8Array>;

  /**
   * Compute a one-shot encoded SHA-2 digest string on the bounded worker pool.
   *
   * @param algorithm SHA-2 algorithm name (`"sha256"`, `"sha384"`, or `"sha512"`).
   * @param data Input bytes or UTF-8 string (max 16 MiB).
   * @param encoding Output digest encoding (`"hex"`, `"base64"`, `"base64url"`, `"latin1"`, or `"binary"`).
   * @returns Promise resolving to the encoded digest string.
   * @throws {TypeError} on invalid arguments or unsupported encoding.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @since 0.0.0-alpha.0
   */
  export function hashAsync(
    algorithm: HashAlgorithm,
    data: Uint8Array | string,
    encoding: DigestEncoding,
  ): Promise<string>;

  /**
   * Compute a one-shot HMAC digest on the bounded worker pool (max 64 pending
   * jobs / 64 MiB total).
   *
   * @param algorithm HMAC algorithm (`"sha1"`, `"sha256"`, `"sha384"`, or `"sha512"`).
   * @param key Key bytes or UTF-8 string (max 1 MiB).
   * @param data Input bytes or UTF-8 string (max 16 MiB).
   * @returns Promise resolving to raw HMAC digest bytes.
   * @throws {TypeError} on invalid arguments.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { hmacAsync } from "vael:crypto";
   *
   * const bytes = await hmacAsync("sha256", new Uint8Array([1, 2, 3]), "payload");
   * console.log(bytes.byteLength); // 32
   * ```
   * @example
   * ```ts
   * import { hmacAsync } from "vael:crypto";
   *
   * const mac = await hmacAsync("sha256", "secret-key", "payload", "hex");
   * console.log(mac);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function hmacAsync(
    algorithm: HmacAlgorithm,
    key: Uint8Array | string,
    data: Uint8Array | string,
  ): Promise<Uint8Array>;

  /**
   * Compute a one-shot encoded HMAC digest string on the bounded worker pool.
   *
   * @param algorithm HMAC algorithm (`"sha1"`, `"sha256"`, `"sha384"`, or `"sha512"`).
   * @param key Key bytes or UTF-8 string (max 1 MiB).
   * @param data Input bytes or UTF-8 string (max 16 MiB).
   * @param encoding Output digest encoding.
   * @returns Promise resolving to the encoded HMAC digest string.
   * @throws {TypeError} on invalid arguments or unsupported encoding.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @since 0.0.0-alpha.0
   */
  export function hmacAsync(
    algorithm: HmacAlgorithm,
    key: Uint8Array | string,
    data: Uint8Array | string,
    encoding: DigestEncoding,
  ): Promise<string>;

  /**
   * Synchronously derive key material using PBKDF2-HMAC-SHA2.
   *
   * @param algorithm `"sha256"`, `"sha384"`, or `"sha512"` (case-insensitive).
   * @param password Bytes or UTF-8 string (max 1 MiB).
   * @param salt Bytes or UTF-8 string (max 1 MiB).
   * @param iterations Integer in `1..=1_000_000`.
   * @param length Output byte length in `1..=1024`.
   * @returns Derived key bytes of length `length`.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `iterations` or `length` is outside its bounds.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, or `"VAEL_CRYPTO_DETACHED"`.
   * @example
   * ```ts
   * import { pbkdf2, randomBytes } from "vael:crypto";
   *
   * const salt = randomBytes(16);
   * const derived = pbkdf2("sha256", "passphrase", salt, 100_000, 32);
   * console.log(derived.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.0
   */
  export function pbkdf2(
    algorithm: HashAlgorithm,
    password: Uint8Array | string,
    salt: Uint8Array | string,
    iterations: number,
    length: number,
  ): Uint8Array;

  /**
   * Derive key material using PBKDF2-HMAC-SHA2 on the bounded worker pool.
   *
   * Shares the 64-job / 64 MiB pending async crypto budget (`VAEL_CRYPTO_BUSY`).
   *
   * @param algorithm `"sha256"`, `"sha384"`, or `"sha512"` (case-insensitive).
   * @param password Bytes or UTF-8 string (max 1 MiB).
   * @param salt Bytes or UTF-8 string (max 1 MiB).
   * @param iterations Integer in `1..=1_000_000`.
   * @param length Output byte length in `1..=1024`.
   * @returns Promise resolving to derived key bytes of length `length`.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `iterations` or `length` is outside its bounds.
   * @throws {Error} with `code` `"VAEL_CRYPTO_ALGORITHM"`, `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { pbkdf2Async, randomBytes } from "vael:crypto";
   *
   * const salt = randomBytes(16);
   * const key = await pbkdf2Async("sha256", "passphrase", salt, 100_000, 32);
   * console.log(key.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.0
   */
  export function pbkdf2Async(
    algorithm: HashAlgorithm,
    password: Uint8Array | string,
    salt: Uint8Array | string,
    iterations: number,
    length: number,
  ): Promise<Uint8Array>;

  /**
   * Synchronously hash a password with bcrypt, returning a 60-character `$2b$`
   * modular-crypt string.
   *
   * @param password Bytes or UTF-8 string (max 72 bytes; never truncated).
   * @param cost Logarithmic work factor integer in `4..=16` (default: `10`).
   * @returns 60-character `$2b$` bcrypt hash string.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `cost` is not an integer in `4..=16`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_RANDOM"`, or `"VAEL_CRYPTO_DETACHED"`.
   * @example
   * ```ts
   * import { bcryptHash, bcryptVerify } from "vael:crypto";
   *
   * const hash = bcryptHash("correct horse battery staple", 4);
   * console.log(bcryptVerify("correct horse battery staple", hash)); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function bcryptHash(password: Uint8Array | string, cost?: number): string;

  /**
   * Hash a password with bcrypt on the bounded worker pool (`$2b$` format,
   * max 72 bytes, `cost` in `4..=16`, default `10`).
   *
   * @param password Bytes or UTF-8 string (max 72 bytes; never truncated).
   * @param cost Logarithmic work factor integer in `4..=16` (default: `10`).
   * @returns Promise resolving to a 60-character `$2b$` bcrypt hash string.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `cost` is not an integer in `4..=16`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_RANDOM"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { bcryptHashAsync, bcryptVerifyAsync } from "vael:crypto";
   *
   * const hash = await bcryptHashAsync("correct horse battery staple", 4);
   * console.log(await bcryptVerifyAsync("correct horse battery staple", hash)); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function bcryptHashAsync(password: Uint8Array | string, cost?: number): Promise<string>;

  /**
   * Synchronously verify `password` against a `$2a$`/`$2b$`/`$2y$` bcrypt hash
   * in constant time.
   *
   * Passwords over 72 bytes and malformed or over-cost (> 16) hashes return `false`.
   *
   * @param password Candidate password bytes or UTF-8 string.
   * @param hash Modular-crypt bcrypt hash string (`$2a$`, `$2b$`, or `$2y$`).
   * @returns `true` if `password` matches `hash`.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {Error} with `code = "VAEL_CRYPTO_DETACHED"` when a detached buffer is supplied.
   * @example
   * ```ts
   * import { bcryptHash, bcryptVerify } from "vael:crypto";
   *
   * const hash = bcryptHash("s3cret", 4);
   * console.log(bcryptVerify("s3cret", hash), bcryptVerify("wrong", hash)); // true false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function bcryptVerify(password: Uint8Array | string, hash: string): boolean;

  /**
   * Verify `password` against a bcrypt hash on the bounded worker pool.
   *
   * @param password Candidate password bytes or UTF-8 string.
   * @param hash Modular-crypt bcrypt hash string.
   * @returns Promise resolving to `true` if `password` matches `hash`.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {Error} with `code` `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { bcryptHashAsync, bcryptVerifyAsync } from "vael:crypto";
   *
   * const hash = await bcryptHashAsync("s3cret", 4);
   * console.log(await bcryptVerifyAsync("s3cret", hash)); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function bcryptVerifyAsync(password: Uint8Array | string, hash: string): Promise<boolean>;

  /**
   * Synchronously split `secret` into `shareCount` GF(256) Shamir shares
   * requiring `threshold` shares to reconstruct.
   *
   * Shares are **not** authenticated. Limits: `secret` `1..=8 MiB`,
   * `2 <= threshold <= shareCount <= 255`, `secret.length * shareCount <= 64 MiB`.
   * Rejects `SharedArrayBuffer`-backed views with `VAEL_CRYPTO_SHAMIR_SHARED`.
   *
   * @param secret Non-empty secret byte slice (`1..=8 MiB`).
   * @param threshold Minimum shares needed for reconstruction (`2..=shareCount`).
   * @param shareCount Total number of shares to produce (`threshold..=255`).
   * @returns Array of `shareCount` frozen `{ index, value }` share records.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `threshold` or `shareCount` is out of range.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_RANDOM"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_SHAMIR_SHARED"`.
   * @example
   * ```ts
   * import { shamirCombine, shamirSplit } from "vael:crypto";
   *
   * const shares = shamirSplit(new Uint8Array([1, 2, 3, 4]), 2, 3);
   * const recovered = shamirCombine([shares[0], shares[2]]);
   * console.log(recovered);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function shamirSplit(
    secret: Uint8Array,
    threshold: number,
    shareCount: number,
  ): ShamirShare[];

  /**
   * Split `secret` into GF(256) Shamir shares on the bounded worker pool.
   *
   * @param secret Non-empty secret byte slice (`1..=8 MiB`).
   * @param threshold Minimum shares needed for reconstruction (`2..=shareCount`).
   * @param shareCount Total number of shares to produce (`threshold..=255`).
   * @returns Promise resolving to `shareCount` frozen `{ index, value }` share records.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `threshold` or `shareCount` is out of range.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_RANDOM"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_SHAMIR_SHARED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { shamirCombineAsync, shamirSplitAsync } from "vael:crypto";
   *
   * const shares = await shamirSplitAsync(new Uint8Array([9, 8, 7]), 2, 3);
   * const recovered = await shamirCombineAsync([shares[0], shares[1]]);
   * console.log(recovered);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function shamirSplitAsync(
    secret: Uint8Array,
    threshold: number,
    shareCount: number,
  ): Promise<ShamirShare[]>;

  /**
   * Synchronously reconstruct a secret from GF(256) Shamir shares.
   *
   * Shares are **not** authenticated. Limits: `2..=255` shares with identical
   * non-zero length (max 8 MiB per share, 64 MiB total).
   *
   * @param shares At least 2 valid `ShamirShare` records with identical non-zero byte lengths.
   * @param threshold Optional minimum share count (`2..=255`, `<= shares.length`).
   * @returns Reconstructed secret bytes.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `threshold` or share index is out of range.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_SHAMIR_DUPLICATE"`, `"VAEL_CRYPTO_SHAMIR_LENGTH"`, or `"VAEL_CRYPTO_SHAMIR_SHARED"`.
   * @example
   * ```ts
   * import { shamirCombine, shamirSplit } from "vael:crypto";
   *
   * const shares = shamirSplit(new Uint8Array([42, 99]), 2, 4);
   * const secret = shamirCombine([shares[1], shares[3]], 2);
   * console.log(secret); // Uint8Array(2) [ 42, 99 ]
   * ```
   * @since 0.0.0-alpha.0
   */
  export function shamirCombine(shares: readonly ShamirShare[], threshold?: number): Uint8Array;

  /**
   * Reconstruct a secret from GF(256) Shamir shares on the bounded worker pool.
   *
   * @param shares At least 2 valid `ShamirShare` records with identical non-zero byte lengths.
   * @param threshold Optional minimum share count (`2..=255`, `<= shares.length`).
   * @returns Promise resolving to reconstructed secret bytes.
   * @throws {TypeError} on wrong argument types or arity.
   * @throws {RangeError} when `threshold` or share index is out of range.
   * @throws {Error} with `code` `"VAEL_CRYPTO_LIMIT"`, `"VAEL_CRYPTO_DETACHED"`, `"VAEL_CRYPTO_SHAMIR_DUPLICATE"`, `"VAEL_CRYPTO_SHAMIR_LENGTH"`, `"VAEL_CRYPTO_SHAMIR_SHARED"`, `"VAEL_CRYPTO_BUSY"`, or `"VAEL_CRYPTO_NO_EXECUTOR"`.
   * @example
   * ```ts
   * import { shamirCombineAsync, shamirSplitAsync } from "vael:crypto";
   *
   * const shares = await shamirSplitAsync(new Uint8Array([42, 99]), 2, 4);
   * const secret = await shamirCombineAsync([shares[0], shares[2]], 2);
   * console.log(secret);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function shamirCombineAsync(
    shares: readonly ShamirShare[],
    threshold?: number,
  ): Promise<Uint8Array>;

  /**
   * Compute a synchronous BLAKE3 digest or extendable output (XOF) of `data`.
   *
   * @param data Input bytes or UTF-8 string.
   * @param options Optional XOF output length (`1..=65_536`, default `32`).
   * @returns Digest bytes of length `options?.outputLength ?? 32`.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {RangeError} when `outputLength` is outside `1..=65_536`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_DETACHED"` or `"VAEL_CRYPTO_LIMIT"`.
   * @example
   * ```ts
   * import { blake3 } from "vael:crypto";
   *
   * const digest = blake3("hello");
   * console.log(digest.byteLength); // 32
   * ```
   * @example
   * ```ts
   * import { blake3 } from "vael:crypto";
   *
   * const xof = blake3(new Uint8Array([1, 2, 3]), { outputLength: 64 });
   * console.log(xof.byteLength); // 64
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blake3(data: Uint8Array | string, options?: Blake3Options): Uint8Array;

  /**
   * Compute a synchronous keyed BLAKE3 MAC/PRF over `data` using a 32-byte
   * `key`.
   *
   * @param key Exactly 32 key bytes.
   * @param data Input bytes or UTF-8 string.
   * @param options Optional XOF output length (`1..=65_536`, default `32`).
   * @returns Keyed digest bytes of length `options?.outputLength ?? 32`.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {RangeError} when `outputLength` is outside `1..=65_536`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_LIMIT"`.
   * @example
   * ```ts
   * import { blake3Keyed, randomBytes } from "vael:crypto";
   *
   * const key = randomBytes(32);
   * const mac = blake3Keyed(key, "message");
   * console.log(mac.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blake3Keyed(
    key: Uint8Array,
    data: Uint8Array | string,
    options?: Blake3Options,
  ): Uint8Array;

  /**
   * Synchronously derive key material from `keyMaterial` using BLAKE3 key
   * derivation with domain-separation `context`.
   *
   * @param context Domain-separation context string.
   * @param keyMaterial Input key material bytes or UTF-8 string.
   * @param options Optional XOF output length (`1..=65_536`, default `32`).
   * @returns Derived key bytes of length `options?.outputLength ?? 32`.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {RangeError} when `outputLength` is outside `1..=65_536`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_DETACHED"` or `"VAEL_CRYPTO_LIMIT"`.
   * @example
   * ```ts
   * import { blake3DeriveKey, randomBytes } from "vael:crypto";
   *
   * const ikm = randomBytes(32);
   * const subkey = blake3DeriveKey("vaeljs 2026 session key", ikm, { outputLength: 32 });
   * console.log(subkey.byteLength); // 32
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blake3DeriveKey(
    context: string,
    keyMaterial: Uint8Array | string,
    options?: Blake3Options,
  ): Uint8Array;

  /**
   * Compute a synchronous BLAKE2b digest or keyed MAC over `data`.
   *
   * @param data Input bytes or UTF-8 string.
   * @param options Optional `outputLength` (`1..=64`, default `64`) and `key` (`0..=64` bytes).
   * @returns Digest bytes of length `options?.outputLength ?? 64`.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {RangeError} when `outputLength` is outside `1..=64`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_LIMIT"`.
   * @example
   * ```ts
   * import { blake2b } from "vael:crypto";
   *
   * console.log(blake2b("hello").byteLength); // 64
   * console.log(blake2b("hello", { outputLength: 32 }).byteLength); // 32
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blake2b(data: Uint8Array | string, options?: Blake2Options): Uint8Array;

  /**
   * Compute a synchronous BLAKE2s digest or keyed MAC over `data`.
   *
   * @param data Input bytes or UTF-8 string.
   * @param options Optional `outputLength` (`1..=32`, default `32`) and `key` (`0..=32` bytes).
   * @returns Digest bytes of length `options?.outputLength ?? 32`.
   * @throws {TypeError} on invalid argument types or arity.
   * @throws {RangeError} when `outputLength` is outside `1..=32`.
   * @throws {Error} with `code` `"VAEL_CRYPTO_KEY"`, `"VAEL_CRYPTO_DETACHED"`, or `"VAEL_CRYPTO_LIMIT"`.
   * @example
   * ```ts
   * import { blake2s, randomBytes } from "vael:crypto";
   *
   * const mac = blake2s("hello", { key: randomBytes(32), outputLength: 16 });
   * console.log(mac.byteLength); // 16
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blake2s(data: Uint8Array | string, options?: Blake2Options): Uint8Array;
}
