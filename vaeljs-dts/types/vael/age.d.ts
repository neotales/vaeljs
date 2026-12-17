/**
 * Post-quantum hybrid (`mlkem768x25519`) and classical (`X25519`) binary age v1
 * encryption, decryption, header inspection, and keypair utilities.
 *
 * Available in the `vjs` (`vaeljs`) runtime only; absent in `vjs-lite`.
 * Supports single-recipient binary age v1 encryption and authenticated
 * decryption up to 8 MiB of plaintext.
 *
 * @example
 * ```ts
 * import { decrypt, encrypt, generateIdentity, inspect } from "vael:age";
 *
 * const { identity, recipient } = generateIdentity();
 * const plaintext = new Uint8Array([115, 101, 99, 114, 101, 116]);
 * const ciphertext = encrypt(recipient, plaintext);
 * const header = inspect(ciphertext);
 * const recovered = decrypt(identity, ciphertext);
 * console.log(header.isPostQuantum, recovered.length === plaintext.length);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:age" {
  /**
   * Key-generation algorithm accepted by {@link generateIdentity}.
   *
   * - `"mlkem768x25519"` (default): post-quantum hybrid ML-KEM-768 + X25519
   *   (`AGE-SECRET-KEY-PQ-1...` / `age1pq1...`).
   * - `"x25519"`: legacy classical X25519 (`AGE-SECRET-KEY-1...` / `age1...`).
   *
   * @since 0.0.0-alpha.10
   */
  export type AgeGenerateAlgorithm = "mlkem768x25519" | "x25519";

  /**
   * Options accepted by {@link generateIdentity}.
   *
   * The runtime accepts a plain object with enumerable string data properties
   * only: no getters, setters, symbol keys, or unknown keys, and either
   * `Object.prototype` or a null prototype. Class instances and objects created
   * with a custom prototype are rejected. `algorithm` must be the lowercase
   * string `"mlkem768x25519"` or `"x25519"`.
   *
   * @since 0.0.0-alpha.10
   */
  export interface AgeGenerateIdentityOptions {
    /**
     * Key-generation algorithm. Defaults to `"mlkem768x25519"`.
     *
     * @since 0.0.0-alpha.10
     */
    algorithm?: AgeGenerateAlgorithm;
  }

  /**
   * Generated age keypair in standard Bech32 text form.
   *
   * @since 0.0.0-alpha.0
   */
  export interface AgeIdentity {
    /**
     * Secret identity string (`AGE-SECRET-KEY-PQ-1...` or `AGE-SECRET-KEY-1...`). Keep confidential.
     *
     * @since 0.0.0-alpha.0
     */
    identity: string;

    /**
     * Public recipient string (`age1pq1...` or `age1...`).
     *
     * @since 0.0.0-alpha.0
     */
    recipient: string;
  }

  /**
   * Post-quantum assessment of an age file header returned by {@link inspect}.
   *
   * @since 0.0.0-alpha.10
   */
  export type AgePostQuantumStatus = "yes" | "no" | "unknown";

  /**
   * Metadata parsed from a binary age v1 file header without decrypting the payload.
   *
   * @since 0.0.0-alpha.10
   */
  export interface AgeHeaderInspection {
    /**
     * Whether every non-grease recipient stanza uses a known post-quantum construction.
     *
     * This value comes from the same label classifier used by age: a header
     * whose only non-grease stanza is a `scrypt` passphrase stanza reports
     * `"yes"`, because `scrypt` is not a classical public-key construction.
     * `decrypt()` nevertheless rejects `scrypt` with `VAEL_AGE_FORMAT`; treat
     * `"yes"` as "no classical public-key recipient was seen", not as proof
     * that this module can decrypt the file.
     *
     * @since 0.0.0-alpha.10
     */
    postQuantumStatus: AgePostQuantumStatus;

    /**
     * Convenience boolean (`true` iff `postQuantumStatus === "yes"`).
     *
     * @since 0.0.0-alpha.10
     */
    isPostQuantum: boolean;

    /**
     * Recipient stanza types in header order.
     *
     * @since 0.0.0-alpha.10
     */
    stanzaTypes: string[];

    /**
     * Total number of recipient stanzas (`stanzaTypes.length`).
     *
     * @since 0.0.0-alpha.10
     */
    stanzaCount: number;
  }

  /**
   * Error codes thrown by `vael:age` operations on `Error.code`.
   *
   * @since 0.0.0-alpha.0
   */
  export type AgeErrorCode =
    | "VAEL_AGE_IDENTITY"
    | "VAEL_AGE_RECIPIENT"
    | "VAEL_AGE_UNSUPPORTED"
    | "VAEL_AGE_FORMAT"
    | "VAEL_AGE_IDENTITY_MISMATCH"
    | "VAEL_AGE_AUTH"
    | "VAEL_AGE_DETACHED"
    | "VAEL_AGE_LIMIT"
    | "VAEL_AGE_RANDOM"
    | "VAEL_AGE_INTERNAL";

  /**
   * Generate a new age identity and its matching recipient using the OS CSPRNG.
   *
   * Defaults to post-quantum hybrid ML-KEM-768 + X25519
   * (`AGE-SECRET-KEY-PQ-1...` / `age1pq1...`). Pass `{ algorithm: "x25519" }`
   * to generate a legacy X25519 keypair (`AGE-SECRET-KEY-1...` / `age1...`).
   *
   * Keep the identity secret. The returned strings are ordinary JavaScript
   * strings held in the V8 heap, so they cannot be zeroized in place; the
   * module stores no keys, does not derive or rotate them for the caller, and
   * does not promise zeroization.
   *
   * This function is synchronous and runs on the calling thread. Large follow-on
   * `encrypt`/`decrypt` payloads (near the 8 MiB cap) should be offloaded to a
   * `Worker` (`node:worker_threads`).
   *
   * @param options Optional plain-object key-generation options (`{ algorithm?: "mlkem768x25519" | "x25519" }`). Enumerable string data properties only; no getters, symbols, or unknown keys.
   * @returns A `{ identity, recipient }` pair.
   * @throws {TypeError} when `options` is not a plain object, has getters/symbols/unknown keys, or `algorithm` is not `"mlkem768x25519"` or `"x25519"`.
   * @throws {Error} with `code = "VAEL_AGE_RANDOM"` when the OS CSPRNG fails, or `"VAEL_AGE_INTERNAL"` when identity generation fails for another reason (including `"allocation failed"`).
   * @example
   * ```ts
   * import { generateIdentity } from "vael:age";
   *
   * const pq = generateIdentity();
   * const legacy = generateIdentity({ algorithm: "x25519" });
   * console.log(
   *   pq.recipient.startsWith("age1pq1"),
   *   legacy.recipient.startsWith("age1") && !legacy.recipient.startsWith("age1pq1"),
   * );
   * ```
   * @since 0.0.0-alpha.0
   */
  export function generateIdentity(options?: AgeGenerateIdentityOptions): AgeIdentity;

  /**
   * Derive the Bech32 recipient (`age1pq1...` or `age1...`) for an
   * `AGE-SECRET-KEY-PQ-1...` or `AGE-SECRET-KEY-1...` identity.
   *
   * Leading and trailing whitespace is trimmed; input is bounded to 4096 bytes.
   * Recognized unsupported key formats — SSH/PEM text beginning with
   * `-----BEGIN `, and `AGE-SECRET-KEY-` HRPs other than `AGE-SECRET-KEY-` and
   * `AGE-SECRET-KEY-PQ-` — fail with `VAEL_AGE_UNSUPPORTED`. Unrecognized text
   * fails with `VAEL_AGE_IDENTITY`.
   *
   * @param identity Bech32 `mlkem768x25519` or `X25519` identity string (max 4096 bytes).
   * @returns The corresponding `age1pq1...` or `age1...` Bech32 public recipient string.
   * @throws {TypeError} when `identity` is not a string or arity is wrong.
   * @throws {Error} with `code` `"VAEL_AGE_IDENTITY"`, `"VAEL_AGE_UNSUPPORTED"`, or `"VAEL_AGE_INTERNAL"`.
   * @example
   * ```ts
   * import { generateIdentity, identityToRecipient } from "vael:age";
   *
   * const { identity, recipient } = generateIdentity();
   * console.log(identityToRecipient(identity) === recipient);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function identityToRecipient(identity: string): string;

  /**
   * Synchronously encrypt `plaintext` to one `mlkem768x25519` (`age1pq1...`)
   * or `X25519` (`age1...`) `recipient` as a binary age v1 file.
   *
   * Limits: `plaintext` is at most 8 MiB (`8_388_608` bytes), ciphertext at
   * most 9 MiB (`9_437_184` bytes), and recipient text at most 4096 bytes.
   * ASCII armor, passphrases, and tagged recipients are not supported. Other
   * `age1*` HRPs (separator is the last `1`) and OpenSSH recipient lines
   * (`ssh-ed25519 `, `ssh-rsa `, `ecdsa-sha2-`) fail with `VAEL_AGE_UNSUPPORTED`
   * rather than `VAEL_AGE_RECIPIENT`.
   *
   * A recipient whose X25519 public key is a low-order point cannot produce a
   * usable shared secret and is rejected with `VAEL_AGE_RECIPIENT`. That check
   * covers both classical `age1...` recipients and the trailing X25519 share of
   * an `age1pq1...` hybrid recipient.
   *
   * Synchronous. A payload near the 8 MiB cap blocks the calling thread; offload
   * it to a `Worker` (`node:worker_threads`).
   *
   * Security: the backend draws the file key and payload nonce from the
   * operating system CSPRNG and throws `VAEL_AGE_RANDOM` on failure with no
   * weaker fallback. The plaintext and ciphertext are `Uint8Array`s in the V8
   * heap and cannot be zeroized in place; the module does not store keys or
   * promise zeroization.
   *
   * @param recipient Bech32 `mlkem768x25519` (`age1pq1...`) or `X25519` (`age1...`) recipient string.
   * @param plaintext Attached `Uint8Array` of at most 8 MiB.
   * @returns Binary age v1 ciphertext bytes.
   * @throws {TypeError} when an argument has the wrong type or arity is wrong.
   * @throws {Error} with `code` `"VAEL_AGE_RECIPIENT"`, `"VAEL_AGE_UNSUPPORTED"`,
   * `"VAEL_AGE_LIMIT"`, `"VAEL_AGE_RANDOM"`, `"VAEL_AGE_DETACHED"`, or `"VAEL_AGE_INTERNAL"`.
   * @example
   * ```ts
   * import { encrypt, generateIdentity } from "vael:age";
   *
   * const { recipient } = generateIdentity();
   * const ciphertext = encrypt(recipient, new Uint8Array([1, 2, 3, 4]));
   * console.log(ciphertext.byteLength > 0);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function encrypt(recipient: string, plaintext: Uint8Array): Uint8Array;

  /**
   * Synchronously verify and decrypt a binary age v1 file using one
   * `mlkem768x25519` or `X25519` `identity`.
   *
   * Authenticates the header MAC and every payload chunk tag before returning
   * plaintext. Limits: `ciphertext` is at most 9 MiB, recovered plaintext
   * at most 8 MiB, and identity text at most 4096 bytes.
   *
   * The recovered plaintext is a `Uint8Array` in the V8 heap and cannot be
   * zeroized in place; the module does not store keys or promise zeroization.
   *
   * Hybrid low-order pre-screen is fail-closed for the whole file: if any
   * `mlkem768x25519` stanza carries a low-order X25519 share, decryption returns
   * `VAEL_AGE_FORMAT` before stanza selection. A second, otherwise valid stanza
   * in the same header does not bypass that rejection.
   *
   * Synchronous. A payload near the 8 MiB cap blocks the calling thread; offload
   * it to a `Worker` (`node:worker_threads`).
   *
   * @param identity Bech32 `AGE-SECRET-KEY-PQ-1...` or `AGE-SECRET-KEY-1...` identity string.
   * @param ciphertext Attached `Uint8Array` containing a binary age v1 file.
   * @returns Authenticated plaintext bytes.
   * @throws {TypeError} when an argument has the wrong type or arity is wrong.
   * @throws {Error} with `code` `"VAEL_AGE_AUTH"`, `"VAEL_AGE_FORMAT"`,
   * `"VAEL_AGE_IDENTITY"`, `"VAEL_AGE_IDENTITY_MISMATCH"`, `"VAEL_AGE_LIMIT"`,
   * `"VAEL_AGE_DETACHED"`, `"VAEL_AGE_UNSUPPORTED"`, or `"VAEL_AGE_INTERNAL"`.
   * `VAEL_AGE_UNSUPPORTED` is thrown when `identity` is a recognized identity
   * format this module will not use (for example an SSH/PEM private key, or a
   * Bech32 identity whose HRP starts with `AGE-SECRET-KEY-` but neither the X25519 nor
   * the hybrid HRP). Unsupported encrypted file shapes are `VAEL_AGE_FORMAT`,
   * not `VAEL_AGE_UNSUPPORTED`.
   * @example
   * ```ts
   * import { decrypt, encrypt, generateIdentity } from "vael:age";
   *
   * const { identity, recipient } = generateIdentity();
   * const sealed = encrypt(recipient, new Uint8Array([42]));
   * const plain = decrypt(identity, sealed);
   * console.log(plain[0]);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function decrypt(identity: string, ciphertext: Uint8Array): Uint8Array;

  /**
   * Synchronously inspect the header of a binary age v1 file without decrypting
   * its payload.
   *
   * `inspect()` parses the header **without verifying the header MAC**. Its
   * result is unauthenticated metadata that an attacker can forge; it is not a
   * substitute for `decrypt()`, which verifies the header MAC and every payload
   * chunk tag. The `postQuantumStatus` label follows age's recipient label
   * classifier, so a lone `scrypt` passphrase stanza reports `"yes"` even
   * though `decrypt()` still rejects `scrypt` with `VAEL_AGE_FORMAT`.
   *
   * Rejects ASCII armor and malformed headers with `"VAEL_AGE_FORMAT"`, and
   * enforces the module's ciphertext (9 MiB), header (64 KiB), stanza count
   * (1024), and stanza body (64 KiB) limits with `"VAEL_AGE_LIMIT"`.
   *
   * @param ciphertext Attached `Uint8Array` containing a binary age v1 file.
   * @returns Parsed header stanza types and post-quantum status.
   * @throws {TypeError} when `ciphertext` is not a `Uint8Array` or arity is wrong.
   * @throws {Error} with `code` `"VAEL_AGE_FORMAT"`, `"VAEL_AGE_LIMIT"`,
   * `"VAEL_AGE_DETACHED"`, or `"VAEL_AGE_INTERNAL"`.
   * @example
   * ```ts
   * import { encrypt, generateIdentity, inspect } from "vael:age";
   *
   * const { recipient } = generateIdentity();
   * const sealed = encrypt(recipient, new Uint8Array([1, 2, 3]));
   * const info = inspect(sealed);
   * console.log(info.postQuantumStatus, info.stanzaTypes);
   * ```
   * @since 0.0.0-alpha.10
   */
  export function inspect(ciphertext: Uint8Array): AgeHeaderInspection;
}
