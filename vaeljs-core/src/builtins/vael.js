// vaeljs built-in modules.
//
// This script is evaluated once per realm before the entry module. It installs
// the global `Vael` object and the module objects that object caches.
// `Vael.engine` is `"vael"` for this V8 runtime, and
// `Vael.getBuiltInModulesList` returns every canonical `vael:` module specifier
// as one frozen array. `Vael.getBuiltInModule` takes the canonical specifier; a
// bare registry name is not a module key and returns `undefined`. `assert`
// calls one private host op that observes a genuine native Promise; `console`
// is plain ECMAScript and `chars` and `strings` are native Rust bindings
// installed before this shim; `crypto` calls thirty-two private host ops:
// four use the operating system CSPRNG and AES-256-GCM in
// `vaeljs-core/src/crypto.rs`; eight implement bounded AES-256-CBC/AES-256-GCM
// ciphers in `vaeljs-core/src/crypto_cipher.rs`; seven implement SHA-2 hashing and HMAC in
// `vaeljs-core/src/crypto_hash.rs`; seven implement PBKDF2 and bcrypt in
// `vaeljs-core/src/crypto_hash/password.rs`; and six implement GF(256) Shamir
// secret sharing in `vaeljs-core/src/crypto_shamir.rs`. The hash-family and
// Shamir ops include bounded asynchronous calls on the runtime's Tokio blocking
// pool; the hash and cipher families also have explicit incremental-object
// disposal; `age` calls five private host ops that use the
// `neotales-age` crate
// for binary age v1 post-quantum hybrid and X25519 encryption; `stdio` calls
// private host ops to copy bytes, read from explicit host input, and write to
// the runtime output streams. `ssh` calls private host ops that dial one host, verify an
// explicit host-key pin or known-hosts document, authenticate (via password,
// in-memory private key, or explicit Unix/Windows SSH agent opt-in), run one
// command at a time, and perform bounded async-first (on a dedicated bounded
// SSH blocking pool) and synchronous command execution and SFTP operations. None of
// them is a permission or sandbox and none is gated on a secure context or TLS.
// `stdio` adds no filesystem, arbitrary descriptor, or environment access; its
// `stdin` reads only from a reader the embedder supplied with `with_stdin`. `ssh`
// adds outbound TCP, SSH command execution, and SFTP file transfer; explicit
// agent opt-in (`agent: true` or `agentSocket`) contacts the agent only after
// host verification, while other modes read no environment and no agent. It adds
// no ambient stdin or permission capability and never forwards an agent.
// `uuid` calls two private host ops that generate RFC 9562 version 4 and
// version 7 UUIDs from the operating system CSPRNG and return canonical
// lowercase text; it has no insecure fallback and promises no monotonic order.
// `fs` installs the shared facade with private V8 dispatch/resource hooks,
// backed by the engine-neutral `vaeljs-std (fs)` crate.
// The `console` module is the realm's installed console
// object, not a separate console or an isolation boundary. The `test` module
// runs in the realm without a private host op: it registers sync and async
// tests, reports failures, pending tests, timeouts, and unhandled rejections,
// and uses the runtime's existing print, timer, and event-loop primitives. It
// is not Node's `node:test` and is not an isolation boundary.
//
// The `cron` module parses UTC five-field cron expressions and runs a callback
// on the schedule through six private host ops. It keeps one callback at a time,
// reports overlap, missed ticks, and callback errors through an optional
// observer, and keeps the event loop alive until the job is disposed. It has no
// local-time, DST, time-zone, or fake-timer surface, and it is not Deno's
// `Deno.cron`, Bun's `Bun.cron`, or `node-cron`.
//
// The `os` module exposes the build target's twelve compile-time constants
// (from `vaeljs_builtins::os`, substituted before this script runs) with zero
// runtime host probes. The sibling `os/dirs`, `os/release`, and `os/user`
// modules expose standard user directories, host OS release metadata, and OS
// user/group/elevation introspection backed by `vaeljs-std (os)` host ops.
// None of them installs any global.
//
// The `chars` and `strings` modules are native Rust bindings shared with VaelJS
// Lite through the engine-neutral `vaeljs-builtins` crate. The runtime creates the
// function objects and registers the native V8 modules before this shim runs, so
// the registry, `slices`, and each module namespace all see one set of function
// objects. Character classification and simple case folding use the crate's
// Unicode 16.0 tables, not V8's, so both engines classify and fold the same input
// the same way.
(() => {
    "use strict";
    // Taken from the bootstrap carrier published for this script only. Deleted
    // before any later host or guest code can observe the property.
    const promiseHooks = globalThis.__vaelPromiseHooksCarrier;
    delete globalThis.__vaelPromiseHooksCarrier;

    // Capture the built-ins used below so later replacements in the same realm
    // do not change classification. This is not isolation from code that
    // replaced them before this script ran, and it is not a sandbox.
    const fromCharCode = String.fromCharCode;
    const lowerCase = Function.prototype.call.bind(String.prototype.toLowerCase);
    // Look up modules through a bound intrinsic, not `modules.get`. A dynamic
    // property lookup would consult the mutable `Map.prototype.get`, letting
    // later code replace lookups or receive the private registry map itself.
    // The same reasoning applies to the one-time iteration that builds the
    // public module list.
    const mapGet = Function.prototype.call.bind(Map.prototype.get);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapDelete = Function.prototype.call.bind(Map.prototype.delete);
    const mapForEachEntry = Function.prototype.call.bind(Map.prototype.forEach);
    const makeWeakMap = WeakMap;
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const weakMapHas = Function.prototype.call.bind(WeakMap.prototype.has);
    const weakMapDelete = Function.prototype.call.bind(WeakMap.prototype.delete);
    const makePromise = Promise;
    const promiseThen = Function.prototype.call.bind(Promise.prototype.then);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetDelete = Function.prototype.call.bind(WeakSet.prototype.delete);
    const makeWeakSet = WeakSet;
    const arrayIsArray = Array.isArray;
    const expandLimitErrors = new makeWeakSet();
    function markExpandLimitError(err) {
        weakSetAdd(expandLimitErrors, err);
        return err;
    }
    function isExpandLimitError(err) {
        if (err === null || (typeof err !== "object" && typeof err !== "function")) return false;
        return weakSetHas(expandLimitErrors, err) === true;
    }
    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const freeze = Object.freeze;
    // Capture typed-array intrinsics at bootstrap, not after user code starts.
    const makeUint8Array = Uint8Array;
    const typedArrayProto = Object.getPrototypeOf(Uint8Array.prototype);
    const typedArraySet = Function.prototype.call.bind(Uint8Array.prototype.set);
    const uint8Slice = Function.prototype.call.bind(Uint8Array.prototype.slice);
    // `%TypedArray%.prototype.indexOf` validates attached and in-bounds state
    // (including for resizable-ArrayBuffer views) in O(1) when passed `Infinity`
    // as `fromIndex`, without consulting prototype mutations or reading elements.
    const typedArrayIndexOf = Function.prototype.call.bind(typedArrayProto.indexOf);
    const typedArrayByteLength = Function.prototype.call.bind(
        Object.getOwnPropertyDescriptor(typedArrayProto, "byteLength").get,
    );
    const typedArrayByteOffset = Function.prototype.call.bind(
        Object.getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get,
    );
    const makeDataView = DataView;
    const dataViewGetUint8 = Function.prototype.call.bind(DataView.prototype.getUint8);
    const typedArrayLength = Function.prototype.call.bind(
        Object.getOwnPropertyDescriptor(typedArrayProto, "length").get,
    );
    const typedArrayBuffer = Function.prototype.call.bind(
        Object.getOwnPropertyDescriptor(typedArrayProto, "buffer").get,
    );
    const typedArrayToStringTag = Function.prototype.call.bind(
        Object.getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get,
    );
    // Raw (uncurried) internal-slot getters + methods for `vael:db`:
    // captured here, before user code, and handed to `db.js` through
    // `vaelEnv` so genuine-instance checks dispatch through these
    // exact functions (applied via the captured `Reflect.apply`)
    // even when globals/prototypes were replaced before the first
    // dynamic import of `vael:db`.
    const typedArrayBufferGet = Object.getOwnPropertyDescriptor(typedArrayProto, "buffer").get;
    const typedArrayByteOffsetGet =
        Object.getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get;
    const typedArrayByteLengthGet =
        Object.getOwnPropertyDescriptor(typedArrayProto, "byteLength").get;
    const typedArrayToStringTagGet =
        Object.getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get;
    const uint8Set = Uint8Array.prototype.set;
    const makeDate = Date;
    const dateGetTime = Date.prototype.getTime;
    // R7: bootstrap-captured `Object.getPrototypeOf` for `vael:db`
    // (handed through `vaelEnv`), so `db.js` never needs to read or
    // call the mutable global when the host supplied every other
    // bootstrap getter.
    const bootObjectGetPrototypeOf = Object.getPrototypeOf;
    // R9: bootstrap-captured raw `String.prototype.charCodeAt` for
    // `vael:db` (handed through `vaelEnv` -> `builtins.rs`
    // `bootStringCharCodeAt`), so a replacement installed before the
    // first dynamic import of `vael:db` cannot corrupt savepoint-name
    // surrogate validation in `db.js`.
    const bootStringCharCodeAt = String.prototype.charCodeAt;
    // R9: bootstrap-captured `Promise.prototype.constructor`
    // descriptor for `vael:db` (handed through `vaelEnv` ->
    // `builtins.rs` `bootPromisePrototypeConstructorDesc`), so the
    // dispatch guard in `db.js` can restore the genuine descriptor
    // around synchronous native-op dispatch even when a throwing
    // getter was installed before the first dynamic import.
    const bootPromisePrototypeConstructorDesc =
        Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
    // R12: bootstrap-captured `Promise[Symbol.species]` descriptor
    // for `vael:db` (handed through `vaelEnv` ->
    // `builtins.rs` `bootPromiseSpeciesDesc`), guarded identically
    // to the prototype constructor descriptor in `db.js`.
    const bootPromiseSpeciesDesc =
        Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    // R13: the actual `Symbol.species` well-known symbol itself,
    // captured at bootstrap for `vael:db` (handed through `vaelEnv`
    // -> `builtins.rs` `bootSymbolSpecies`), so `db.js` never reads
    // the mutable global `Symbol.species` at dispatch time.
    const bootSymbolSpecies = Symbol.species;
    // R10: bootstrap-captured `Reflect.ownKeys` / `Object.keys` for
    // `vael:db` (handed through `vaelEnv` -> `builtins.rs`
    // `bootReflectOwnKeys` / `bootObjectKeys`), so a replacement
    // installed before the first dynamic import of `vael:db` cannot
    // blind the strict typed-parameter key validation or the
    // 16 MiB pre-copy bound in `db.js`.
    const bootReflectOwnKeys = Reflect.ownKeys;
    const bootObjectKeys = Object.keys;
    // R14: bootstrap-captured `Object.hasOwn` for `vael:db` /
    // `vael:db/migrate` (handed through `vaelEnv.hasOwn` /
    // `vaelEnv.bootObjectHasOwn` -> `builtins.rs`), so a replacement
    // installed before the first dynamic import cannot corrupt
    // descriptor inspection in `db.js` (`dbHasOwn`).
    const bootObjectHasOwn = Object.hasOwn;

    // The shared `chars` module is a native V8 object installed by Rust before
    // this shim runs. The registry entry below spreads that object in; the
    // object and every function are native V8 values. `slices` reads the same
    // object from the internal entries global at evaluation time.

    // `strings` is a native V8 object installed by Rust before this shim runs.
    // The registry entry below refers to that object; every export is a native
    // V8 function and the same function object is the matching registry
    // property and module export. There is no ECMAScript implementation.
    // `slices` reads the same native `chars` object from the internal entries
    // global at evaluation time.

    // Intrinsics shared by the JavaScript modules below. Capturing them at shim
    // evaluation means a later replacement does not change those modules. This
    // is not isolation from code that replaced an intrinsic before this script
    // ran, and it is not a sandbox.

    // The host ops for `crypto` are captured now, before user code runs. Later
    // replacement of `Deno.core.ops` therefore does not change what the module
    // calls. This is not isolation from code that replaced them before this
    // script ran, and it is not a sandbox.
    const cryptoOps = Deno.core.ops;
    const opGenerateEnvelopeKey = cryptoOps.op_vael_crypto_generate_envelope_key;
    const opRandomBytes = cryptoOps.op_vael_crypto_random_bytes;
    const opRandomInt = cryptoOps.op_vael_crypto_random_int;
    const opTimingSafeEqual = cryptoOps.op_vael_crypto_timing_safe_equal;
    const opEncrypt = cryptoOps.op_vael_crypto_encrypt;
    const opDecrypt = cryptoOps.op_vael_crypto_decrypt;
    const opCipherCreate = cryptoOps.op_vael_crypto_cipher_create;
    const opCipherUpdate = cryptoOps.op_vael_crypto_cipher_update;
    const opCipherFinal = cryptoOps.op_vael_crypto_cipher_final;
    const opCipherSetAad = cryptoOps.op_vael_crypto_cipher_set_aad;
    const opCipherSetTag = cryptoOps.op_vael_crypto_cipher_set_tag;
    const opCipherGetTag = cryptoOps.op_vael_crypto_cipher_get_tag;
    const opCipherSetPadding = cryptoOps.op_vael_crypto_cipher_set_padding;
    const opCipherRelease = cryptoOps.op_vael_crypto_cipher_release;
    const opHashCreate = cryptoOps.op_vael_crypto_hash_create;
    const opHmacCreate = cryptoOps.op_vael_crypto_hmac_create;
    const opHmacVerify = cryptoOps.op_vael_crypto_hmac_verify;
    const opHmacVerifyAsyncSubmit = cryptoOps.op_vael_crypto_hmac_verify_async_submit;
    const opScrypt = cryptoOps.op_vael_crypto_scrypt;
    const opScryptAsyncSubmit = cryptoOps.op_vael_crypto_scrypt_async_submit;
    const opHashRelease = cryptoOps.op_vael_crypto_hash_release;
    const cipherFinalizationRegister =
        typeof FinalizationRegistry === "function"
            ? Function.prototype.call.bind(FinalizationRegistry.prototype.register)
            : null;
    const cipherFinalizationUnregister =
        typeof FinalizationRegistry === "function"
            ? Function.prototype.call.bind(FinalizationRegistry.prototype.unregister)
            : null;
    const cipherRegistry =
        typeof FinalizationRegistry === "function"
            ? new FinalizationRegistry((id) => {
                  try {
                      opCipherRelease(id);
                  } catch {
                      // Ignore teardown races.
                  }
              })
            : null;
    const hashRegistry =
        typeof FinalizationRegistry === "function"
            ? new FinalizationRegistry((id) => {
                  try {
                      opHashRelease(id);
                  } catch {
                      // Ignore teardown races.
                  }
              })
            : null;
    const opHashUpdate = cryptoOps.op_vael_crypto_hash_update;
    const opHashDigest = cryptoOps.op_vael_crypto_hash_digest;
    const opAsyncSubmit = cryptoOps.op_vael_crypto_async_submit;
    const opAsyncJoin = cryptoOps.op_vael_crypto_async_join;
    const opPbkdf2 = cryptoOps.op_vael_crypto_pbkdf2;
    const opPbkdf2Async = cryptoOps.op_vael_crypto_pbkdf2_async_submit;
    const opPasswordJoin = cryptoOps.op_vael_crypto_password_async_join;
    const opBcryptHash = cryptoOps.op_vael_crypto_bcrypt_hash;
    const opBcryptHashAsync = cryptoOps.op_vael_crypto_bcrypt_hash_async_submit;
    const opBcryptVerify = cryptoOps.op_vael_crypto_bcrypt_verify;
    const opBcryptVerifyAsync = cryptoOps.op_vael_crypto_bcrypt_verify_async_submit;
    const opShamirSplit = cryptoOps.op_vael_crypto_shamir_split;
    const opShamirSplitAsync = cryptoOps.op_vael_crypto_shamir_split_async_submit;
    const opShamirCombine = cryptoOps.op_vael_crypto_shamir_combine;
    const opShamirCombineAsync = cryptoOps.op_vael_crypto_shamir_combine_async_submit;
    const opShamirJoin = cryptoOps.op_vael_crypto_shamir_async_join;
    const opShamirTake = cryptoOps.op_vael_crypto_shamir_take_result;
    const opBlake3 = cryptoOps.op_vael_crypto_blake3;
    const opBlake3Keyed = cryptoOps.op_vael_crypto_blake3_keyed;
    const opBlake3DeriveKey = cryptoOps.op_vael_crypto_blake3_derive_key;
    const opBlake2b = cryptoOps.op_vael_crypto_blake2b;
    const opBlake2s = cryptoOps.op_vael_crypto_blake2s;

    // The age host ops are captured here for the same reason: replacing
    // `Deno.core.ops` later does not change what the age module calls. The ops
    // are synchronous and return a result object; the wrapper below throws.
    const ageOps = Deno.core.ops;
    const opAgeGenerateIdentity = ageOps.op_vael_age_generate_identity;
    const opAgeIdentityToRecipient = ageOps.op_vael_age_identity_to_recipient;
    const opAgeEncrypt = ageOps.op_vael_age_encrypt;
    const opAgeDecrypt = ageOps.op_vael_age_decrypt;
    const opAgeInspect = ageOps.op_vael_age_inspect;


    // The ssh host ops are captured here for the same reason: replacing
    // `Deno.core.ops` later does not change what the module calls. They dial
    // one host, verify an explicit host-key pin or known-hosts document,
    // authenticate, and run async-first and synchronous commands or SFTP operations.
    const sshOps = Deno.core.ops;
    const opSshConnect = sshOps.op_vael_ssh_connect;
    const opSshConnectSync = sshOps.op_vael_ssh_connect_sync;
    const opSshExec = sshOps.op_vael_ssh_exec;
    const opSshExecSync = sshOps.op_vael_ssh_exec_sync;
    const opSshSftpMemory = sshOps.op_vael_ssh_sftp_memory;
    const opSshSftpMemorySync = sshOps.op_vael_ssh_sftp_memory_sync;
    const opSshDecodeOutput = sshOps.op_vael_ssh_decode_output;
    const opSshClose = sshOps.op_vael_ssh_close;
    const opSshCloseSync = sshOps.op_vael_ssh_close_sync;
    const opSshIsClosed = sshOps.op_vael_ssh_is_closed;
    const opSshSftpStat = sshOps.op_vael_ssh_sftp_stat;
    const opSshSftpStatSync = sshOps.op_vael_ssh_sftp_stat_sync;
    const opSshSftpReadDir = sshOps.op_vael_ssh_sftp_read_dir;
    const opSshSftpReadDirSync = sshOps.op_vael_ssh_sftp_read_dir_sync;
    const opSshSftpMkdir = sshOps.op_vael_ssh_sftp_mkdir;
    const opSshSftpMkdirSync = sshOps.op_vael_ssh_sftp_mkdir_sync;
    const opSshSftpRemove = sshOps.op_vael_ssh_sftp_remove;
    const opSshSftpRemoveSync = sshOps.op_vael_ssh_sftp_remove_sync;
    const opSshSftpRmdir = sshOps.op_vael_ssh_sftp_rmdir;
    const opSshSftpRmdirSync = sshOps.op_vael_ssh_sftp_rmdir_sync;
    const opSshSftpUpload = sshOps.op_vael_ssh_sftp_upload;
    const opSshSftpUploadSync = sshOps.op_vael_ssh_sftp_upload_sync;
    const opSshSftpDownload = sshOps.op_vael_ssh_sftp_download;
    const opSshSftpDownloadSync = sshOps.op_vael_ssh_sftp_download_sync;
    const sshDisposeSymbol =
        typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;
    const sshAsyncDisposeSymbol =
        typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;
    const sshFinalizationRegister =
        typeof FinalizationRegistry === "function"
            ? Function.prototype.call.bind(FinalizationRegistry.prototype.register)
            : null;
    const sshFinalizationUnregister =
        typeof FinalizationRegistry === "function"
            ? Function.prototype.call.bind(FinalizationRegistry.prototype.unregister)
            : null;
    const sshConnectionRegistry =
        typeof FinalizationRegistry === "function"
            ? new FinalizationRegistry((id) => {
                  try {
                      opSshCloseSync(id);
                  } catch {
                      // Ignore errors if the runtime or resource table is already tearing down.
                  }
              })
            : null;

    // The uuid host ops are captured here for the same reason: replacing
    // `Deno.core.ops` later does not change what the module calls. They draw
    // from the operating system CSPRNG and return canonical text; neither takes
    // an argument, and neither falls back to a weaker source.
    const uuidOps = Deno.core.ops;
    const opUuidV4 = uuidOps.op_vael_uuid_v4;
    const opUuidV7 = uuidOps.op_vael_uuid_v7;


    /**
     * Throw the exception described by a failed host result.
     *
     * Argument errors are `TypeError` or `RangeError` and carry no code. Other
     * failures are `Error`; `code` is defined as an own property instead of
     * assigned, so an inherited `Object.prototype.code` accessor cannot swallow
     * it. The host result object has a null prototype, so its properties cannot
     * be intercepted either.
     *
     * @param {{ok: boolean, name?: string, code?: string, message?: string}} response
     * @returns {never}
     */
    function throwCrypto(response) {
        if (response.name === "TypeError") {
            throw new makeTypeError(response.message);
        }
        if (response.name === "RangeError") {
            throw new makeRangeError(response.message);
        }
        const error = new makeError(response.message);
        defineProperty(error, "code", {
            __proto__: null,
            value: response.code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        throw error;
    }

    /**
     * Turn the host result object into a value or the documented exception.
     *
     * @param {{ok: boolean, value?: Uint8Array, name?: string, code?: string, message?: string}} response
     * @returns {Uint8Array}
     */
    function unwrapCrypto(response) {
        if (response.ok) return response.value;
        throwCrypto(response);
    }

    /**
     * Turn a host result object that carries a resource id into the id.
     *
     * @param {{ok: boolean, id?: number, name?: string, code?: string, message?: string}} response
     * @returns {number}
     */
    function unwrapId(response) {
        if (response.ok) return response.id;
        throwCrypto(response);
    }

    /** Throw unless a host result object reports success. */
    function unwrapUnit(response) {
        if (!response.ok) throwCrypto(response);
    }

    /**
     * The ordinary `Error` this module reports for hash lifecycle and worker
     * failures, with a stable own `code`.
     */
    function hashError(code, message) {
        const error = new makeError(message);
        defineProperty(error, "code", {
            __proto__: null,
            value: code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        return error;
    }

    /**
     * Generate a 32-byte AES-256 key from the operating system CSPRNG.
     *
     * This is the envelope key generator. `generateKey` is not exported in this
     * slice: that name is reserved for a future Node-compatible surface.
     *
     * Keep the key secret, use a distinct key per purpose, and retire it well
     * before about 2^32 messages under it (the AES-GCM nonce-collision risk).
     * The module stores no keys and does not promise zeroization.
     *
     * @returns {Uint8Array}
     * @throws {TypeError} when any argument is supplied.
     * @throws {Error} with `code` `VAEL_CRYPTO_RANDOM` when the CSPRNG fails.
     */
    function generateEnvelopeKey() {
        if (arguments.length !== 0) {
            throw new makeTypeError("generateEnvelopeKey takes no arguments");
        }
        return unwrapCrypto(opGenerateEnvelopeKey());
    }

    /**
     * Return `length` bytes from the operating system CSPRNG.
     *
     * For salts, IVs, or nonces used by another construction. This is the same
     * CSPRNG source as `generateEnvelopeKey`; there is no weaker fallback, and
     * a failure throws rather than returning predictable bytes. The call is
     * synchronous. It is not a statistical test of the output, and it does not
     * prove cryptographic security.
     *
     * There is no callback form in this slice and none is reserved:
     * asynchronous APIs will be `Promise`-based. Passing a second argument
     * throws instead of silently ignoring it.
     *
     * @param {number} length a non-negative integer, at most 8 MiB
     * @returns {Uint8Array}
     * @throws {TypeError} when `length` is not a number or the argument count
     * is not exactly one.
     * @throws {RangeError} when `length` is not an integer or is outside the
     * documented range.
     * @throws {Error} with `code` `VAEL_CRYPTO_RANDOM` when the OS CSPRNG fails.
     */
    function randomBytes(length) {
        if (arguments.length !== 1) {
            throw new makeTypeError("randomBytes takes exactly one argument");
        }
        return unwrapCrypto(opRandomBytes(length));
    }

    /**
     * Encrypt `plaintext` into a fresh versioned envelope.
     *
     * The nonce is drawn fresh for every call and the header, nonce, and
     * `associatedData` are authenticated. Synchronous; every argument and the
     * result are `Uint8Array`s.
     *
     * Limits: `plaintext` is limited to 8 MiB, `associatedData` to 8 MiB, and
     * the returned envelope to 8 MiB + 34 bytes. These are vaeljs limits, not
     * intrinsic AES-GCM limits.
     *
     * Security: a fresh random 96-bit nonce is used per call. Under one key the
     * nonce-collision probability reaches about 2^-32 after roughly 2^32
     * encryptions, so retire the key well before that. Never reuse a key with a
     * repeated nonce. The module does not track key use or promise zeroization.
     *
     * @param {Uint8Array} key exactly 32 bytes
     * @param {Uint8Array} plaintext
     * @param {Uint8Array} [associatedData] authenticated but not encrypted
     * @returns {Uint8Array}
     * @throws {TypeError} when an argument is not a `Uint8Array` or the
     * argument count is not two or three.
     * @throws {Error} with `code` `VAEL_CRYPTO_KEY`, `VAEL_CRYPTO_RANDOM`,
     * `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`.
     */
    function encrypt(key, plaintext, associatedData) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("encrypt takes two or three arguments");
        }
        return unwrapCrypto(opEncrypt(key, plaintext, associatedData));
    }

    /**
     * Verify and decrypt one envelope.
     *
     * The whole header and nonce, the associated data, and the ciphertext are
     * authenticated. No plaintext is returned when the tag does not verify.
     *
     * Limits: the envelope is limited to 8 MiB + 34 bytes and `associatedData`
     * to 8 MiB. These are vaeljs limits, not intrinsic AES-GCM limits.
     *
     * Security: a failed tag check returns no plaintext. AES-GCM needs unique
     * nonces under one key, so retire a key well before about 2^32 messages
     * under it. This module does not track or enforce key use, and it does not
     * promise zeroization.
     *
     * @param {Uint8Array} key exactly 32 bytes
     * @param {Uint8Array} envelope
     * @param {Uint8Array} [associatedData] must match the value used to encrypt
     * @returns {Uint8Array}
     * @throws {TypeError} when an argument is not a `Uint8Array` or the
     * argument count is not two or three.
     * @throws {Error} with `code` `VAEL_CRYPTO_AUTH`, `VAEL_CRYPTO_FORMAT`,
     * `VAEL_CRYPTO_KEY`, `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`.
     */
    function decrypt(key, envelope, associatedData) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("decrypt takes two or three arguments");
        }
        return unwrapCrypto(opDecrypt(key, envelope, associatedData));
    }

    // Stateful AES-256-CBC and AES-256-GCM. See
    // `vaeljs-core/src/crypto_cipher.rs`. `update` buffers a bounded amount of
    // input and returns `this` so calls can be chained; `final` performs the operation and
    // returns the output. GCM never releases plaintext before its tag check.

    const cipherToken = Symbol("vaeljs.crypto.Cipher");

    /**
     * Normalize an algorithm name without exposing an argument-coercion hook.
     *
     * @param {string} algorithm
     * @returns {string} the lowercased name, which the host op still validates
     */
    function cipherAlgorithmName(algorithm) {
        if (typeof algorithm !== "string") {
            throw new makeTypeError("algorithm must be a string");
        }
        return lowerCase(algorithm);
    }

    /**
     * A bounded stateful cipher created by `createEncryptor` or
     * `createDecryptor`.
     *
     * `update(data[, encoding])` copies bytes or a UTF-8 string into the
     * object's bounded buffer and returns an empty `Uint8Array`. `final()`
     * performs the operation over the whole buffered message and marks the
     * object finalized. For GCM encryption, `getAuthTag()` is available only
     * after `final()`. For GCM decryption, `setAuthTag(tag)` is required before
     * `final()`, and `final()` returns no plaintext when the tag does not
     * verify. A closed object's methods throw `VAEL_CRYPTO_CLOSED`; an operation
     * after `final()` throws `VAEL_CRYPTO_STATE`.
     *
     * Always call `close()`/`dispose()` in a `finally` block, even after a
     * successful `final()` or a thrown `final()`. Finalization releases the
     * buffered message, but the object keeps its native slot until it is closed
     * or the runtime is dropped. The per-runtime open-object and aggregate
     * buffer caps make explicit disposal mandatory for long-lived code.
     *
     * This is not Node's `Cipher` class and does not promise Node's chunk
     * timing, output encodings, or callback form.
     */
    class Cipher {
        #id;
        #encrypt;
        #gcm;
        #closed = false;
        #finalized = false;

        constructor(token, id, encrypt, gcm) {
            if (token !== cipherToken) {
                throw new makeTypeError(
                    "Cipher objects cannot be constructed directly; use createEncryptor() or createDecryptor()",
                );
            }
            this.#id = id;
            this.#encrypt = encrypt;
            this.#gcm = gcm;
            if (cipherRegistry) cipherFinalizationRegister(cipherRegistry, this, id, this);
        }

        #assertOpen() {
            if (this.#closed) {
                throw hashError("VAEL_CRYPTO_CLOSED", "the cipher object is closed");
            }
        }

        #assertBuffering() {
            this.#assertOpen();
            if (this.#finalized) {
                throw hashError("VAEL_CRYPTO_STATE", "the cipher has already been finalized");
            }
        }

        /**
         * Buffer bytes or a UTF-8 string for the cipher operation.
         *
         * @param {Uint8Array | string} data
         * @param {string} [encoding] only `utf8`/`utf-8`, and only for a string
         * @returns {Cipher} this cipher, so `update` can be chained like `Hash.update`
         * @throws {TypeError} for a wrong argument count or type, an encoding
         * supplied with binary input, or an unsupported input encoding.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`.
         */
        update(data, encoding) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("update takes one or two arguments");
            }
            this.#assertBuffering();
            let code;
            if (typeof data === "string") {
                code = inputEncodingCode(encoding);
            } else {
                if (encoding !== undefined) {
                    throw new makeTypeError("encoding must not be supplied for binary input");
                }
                code = undefined;
            }
            unwrapUnit(opCipherUpdate(this.#id, data, code));
            return this;
        }

        /**
         * Finish the operation and return its output.
         *
         * For CBC this verifies and removes PKCS#7 padding, or checks the
         * no-padding block length. For GCM decryption this checks the
         * authentication tag before returning any plaintext.
         *
         * @returns {Uint8Array} ciphertext or plaintext
         * @throws {TypeError} when any argument is supplied.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * `VAEL_CRYPTO_AUTH`, `VAEL_CRYPTO_PADDING`, `VAEL_CRYPTO_TAG`, or
         * `VAEL_CRYPTO_LIMIT`.
         */
        final() {
            if (arguments.length !== 0) {
                throw new makeTypeError("final takes no arguments");
            }
            this.#assertBuffering();
            this.#finalized = true;
            return unwrapCrypto(opCipherFinal(this.#id));
        }

        /**
         * Set GCM associated data, at most once and before `update`/`final`.
         *
         * @param {Uint8Array} aad authenticated but not encrypted
         * @returns {Cipher} this object, for chaining
         * @throws {TypeError} for a wrong argument count, a non-`Uint8Array`,
         * or a detached view.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * `VAEL_CRYPTO_UNSUPPORTED`, or `VAEL_CRYPTO_LIMIT`.
         */
        setAAD(aad) {
            if (arguments.length !== 1) {
                throw new makeTypeError("setAAD takes exactly one argument");
            }
            this.#assertBuffering();
            if (!this.#gcm) {
                throw hashError(
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "associated data is only supported for aes-256-gcm",
                );
            }
            unwrapUnit(opCipherSetAad(this.#id, aad));
            return this;
        }

        /**
         * Set the expected 16-byte GCM authentication tag before `final`.
         *
         * @param {Uint8Array} tag exactly 16 bytes
         * @returns {Cipher} this object, for chaining
         * @throws {TypeError} for a wrong argument count or a non-`Uint8Array`.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * `VAEL_CRYPTO_UNSUPPORTED`, or `VAEL_CRYPTO_TAG`.
         */
        setAuthTag(tag) {
            if (arguments.length !== 1) {
                throw new makeTypeError("setAuthTag takes exactly one argument");
            }
            this.#assertBuffering();
            if (!this.#gcm || this.#encrypt) {
                throw hashError(
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "setAuthTag is only supported on aes-256-gcm decryptors",
                );
            }
            unwrapUnit(opCipherSetTag(this.#id, tag));
            return this;
        }

        /**
         * Return the 16-byte GCM tag produced by `final`.
         *
         * @returns {Uint8Array}
         * @throws {TypeError} when any argument is supplied.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * or `VAEL_CRYPTO_UNSUPPORTED`.
         */
        getAuthTag() {
            if (arguments.length !== 0) {
                throw new makeTypeError("getAuthTag takes no arguments");
            }
            this.#assertOpen();
            if (!this.#gcm || !this.#encrypt) {
                throw hashError(
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "getAuthTag is only supported on aes-256-gcm encryptors",
                );
            }
            if (!this.#finalized) {
                throw hashError("VAEL_CRYPTO_STATE", "final must be called before getAuthTag");
            }
            return unwrapCrypto(opCipherGetTag(this.#id));
        }

        /**
         * Enable or disable CBC PKCS#7 padding before `final`.
         *
         * With padding disabled, the plaintext or ciphertext must already be a
         * multiple of 16 bytes.
         *
         * @param {boolean} enabled
         * @returns {Cipher} this object, for chaining
         * @throws {TypeError} for a wrong argument count or a non-boolean.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`, `VAEL_CRYPTO_STATE`,
         * or `VAEL_CRYPTO_UNSUPPORTED`.
         */
        setAutoPadding(enabled) {
            if (arguments.length !== 1) {
                throw new makeTypeError("setAutoPadding takes exactly one argument");
            }
            this.#assertBuffering();
            if (this.#gcm) {
                throw hashError(
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "padding is not supported for aes-256-gcm",
                );
            }
            if (typeof enabled !== "boolean") {
                throw new makeTypeError("setAutoPadding expects a boolean");
            }
            unwrapUnit(opCipherSetPadding(this.#id, enabled));
            return this;
        }

        /**
         * Release this object's native state.
         *
         * Idempotent. A later method throws `VAEL_CRYPTO_CLOSED`. Closing is the
         * deterministic way to stay below the per-runtime open-object and
         * buffer caps.
         *
         * @throws {TypeError} when any argument is supplied.
         */
        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            if (this.#closed) return;
            opCipherRelease(this.#id);
            if (cipherRegistry) {
                try {
                    cipherFinalizationUnregister(cipherRegistry, this);
                } catch {
                    // Ignore if already unregistered.
                }
            }
            this.#closed = true;
        }

        /**
         * Alias for `close()`, for explicit-disposal call sites.
         *
         * @throws {TypeError} when any argument is supplied.
         */
        dispose() {
            if (arguments.length !== 0) {
                throw new makeTypeError("dispose takes no arguments");
            }
            this.close();
        }
    }

    /**
     * Create a bounded stateful encryptor for AES-256-CBC or AES-256-GCM.
     *
     * The caller supplies the IV/nonce and must keep it unique: never reuse a
     * GCM nonce under one key, and use an unpredictable CBC IV per key. This
     * module does not generate, count, or track IVs.
     *
     * Always call `close()`/`dispose()` in a `finally` block, even after
     * `final()` or a thrown `final()`. Finalization frees the message buffer
     * but the object keeps its native slot until it is closed or the runtime is
     * dropped, so explicit disposal is required to stay below the per-runtime
     * open-object cap and to release the object deterministically.
     *
     * `options` must be `undefined` or a plain or null-prototype non-Proxy
     * record whose own properties are enumerable data properties with string
     * keys. Validation is own-only: own symbols, accessors, and non-enumerable
     * properties are rejected, and a custom prototype is rejected. Inherited
     * properties on the intrinsic `Object.prototype` or a null prototype are
     * ignored, including a polluted `Object.prototype.padding`. Arrays, class
     * instances, functions, and Proxies throw `TypeError` before a resource is
     * created. CBC accepts only `padding`; GCM accepts none.
     *
     * @param {"aes-256-cbc" | "aes-256-gcm"} algorithm case-insensitive
     * @param {Uint8Array} key exactly 32 bytes
     * @param {Uint8Array} iv 16 bytes for CBC, 12 bytes for GCM
     * @param {{padding?: boolean}} [options] CBC only; no other key is accepted
     * @returns {Cipher}
     * @throws {TypeError} for a wrong argument count or an unsupported option.
     * @throws {Error} with `code` `VAEL_CRYPTO_ALGORITHM`, `VAEL_CRYPTO_KEY`,
     * `VAEL_CRYPTO_IV`, `VAEL_CRYPTO_DETACHED`, or
     * `VAEL_CRYPTO_TOO_MANY_OBJECTS`.
     */
    function createEncryptor(algorithm, key, iv, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("createEncryptor takes three or four arguments");
        }
        const name = cipherAlgorithmName(algorithm);
        const id = unwrapId(opCipherCreate(0, name, key, iv, options));
        return new Cipher(cipherToken, id, true, name === "aes-256-gcm");
    }

    /**
     * Create a bounded stateful decryptor for AES-256-CBC or AES-256-GCM.
     *
     * GCM decryptors require `setAuthTag(tag)` before `final()`. No plaintext
     * is returned from `update`, so an unauthenticated message cannot leak
     * plaintext before the tag check. CBC decryption is unauthenticated; if it
     * is needed for interoperability, verify an independent encrypt-then-MAC
     * tag over the IV and ciphertext before calling this object, and do not
     * expose padding validity as an oracle.
     *
     * Always call `close()`/`dispose()` in a `finally` block, even after
     * `final()` or a thrown `final()`. Finalization frees the message buffer
     * but the object keeps its native slot until it is closed or the runtime is
     * dropped, so explicit disposal is required to stay below the per-runtime
     * open-object cap and to release the object deterministically.
     *
     * `options` must be `undefined` or a plain or null-prototype non-Proxy
     * record whose own properties are enumerable data properties with string
     * keys. Validation is own-only: own symbols, accessors, and non-enumerable
     * properties are rejected, and a custom prototype is rejected. Inherited
     * properties on the intrinsic `Object.prototype` or a null prototype are
     * ignored, including a polluted `Object.prototype.padding`. Arrays, class
     * instances, functions, and Proxies throw `TypeError` before a resource is
     * created. CBC accepts only `padding`; GCM accepts none.
     *
     * @param {"aes-256-cbc" | "aes-256-gcm"} algorithm case-insensitive
     * @param {Uint8Array} key exactly 32 bytes
     * @param {Uint8Array} iv 16 bytes for CBC, 12 bytes for GCM
     * @param {{padding?: boolean}} [options] CBC only; no other key is accepted
     * @returns {Cipher}
     * @throws {TypeError} for a wrong argument count or an unsupported option.
     * @throws {Error} with `code` `VAEL_CRYPTO_ALGORITHM`, `VAEL_CRYPTO_KEY`,
     * `VAEL_CRYPTO_IV`, `VAEL_CRYPTO_DETACHED`, or
     * `VAEL_CRYPTO_TOO_MANY_OBJECTS`.
     */
    function createDecryptor(algorithm, key, iv, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("createDecryptor takes three or four arguments");
        }
        const name = cipherAlgorithmName(algorithm);
        const id = unwrapId(opCipherCreate(1, name, key, iv, options));
        return new Cipher(cipherToken, id, false, name === "aes-256-gcm");
    }

    // Hash and HMAC. The synchronous factories return an incremental object
    // with `update` and `digest`. The asynchronous helpers are one-shot and
    // return a Promise resolved by a bounded worker pool; they are not
    // Promise-wrapped blocking calls. See `vaeljs-core/src/crypto_hash.rs`.

    const hashToken = Symbol("vaeljs.crypto.Hash");

    /**
     * Return the numeric code for a digest output encoding.
     *
     * The accepted names are `hex`, `base64`, `base64url`, `latin1`, and the
     * Node alias `binary`. `undefined` means raw bytes. Any other value throws
     * `TypeError`, and the hash state is not consumed.
     *
     * @param {string | undefined} encoding
     * @returns {number} 0 raw, 1 hex, 2 base64, 3 base64url, 4 latin1
     */
    function outputEncodingCode(encoding) {
        if (encoding === undefined) return 0;
        if (typeof encoding !== "string") {
            throw new makeTypeError("encoding must be a string");
        }
        const name = lowerCase(encoding);
        if (name === "hex") return 1;
        if (name === "base64") return 2;
        if (name === "base64url") return 3;
        if (name === "latin1" || name === "binary") return 4;
        throw new makeTypeError("unsupported digest encoding");
    }

    /**
     * Return the numeric code for a string input encoding.
     *
     * Only UTF-8 is accepted, as `utf8` or `utf-8`, case-insensitively, and as
     * the default when the argument is `undefined`. Binary input may not name
     * an encoding at all.
     *
     * @param {string | undefined} encoding
     * @returns {number} always 0
     */
    function inputEncodingCode(encoding) {
        if (encoding === undefined) return 0;
        if (typeof encoding !== "string") {
            throw new makeTypeError("encoding must be a string");
        }
        const name = lowerCase(encoding);
        if (name === "utf8" || name === "utf-8") return 0;
        throw new makeTypeError("unsupported input encoding");
    }

    /** Map byte values 0-255 to one JavaScript code unit each. */
    function latin1String(bytes) {
        let text = "";
        for (let index = 0; index < bytes.length; index += 1) {
            text += fromCharCode(bytes[index]);
        }
        return text;
    }

    /**
     * A synchronous incremental SHA-2 hash or HMAC.
     *
     * Created by `createHash` or `createHmac`, not by user code. `update`
     * copies the current view's bytes or encodes the string as UTF-8, so later
     * mutation of the input does not change the result. `digest` consumes the
     * state; a second `digest` or a later `update` throws
     * `VAEL_CRYPTO_DIGESTED`. `close()`/`dispose()` release the state without a
     * digest; later calls throw `VAEL_CRYPTO_CLOSED`. Open objects are capped per
     * runtime, so close objects you do not finish.
     */
    class Hash {
        #id;
        #digested = false;
        #closed = false;

        constructor(token, id) {
            if (token !== hashToken) {
                throw new makeTypeError(
                    "Hash objects cannot be constructed directly; use createHash() or createHmac()",
                );
            }
            this.#id = id;
            if (hashRegistry) cipherFinalizationRegister(hashRegistry, this, id, this);
        }

        /**
         * Add bytes or a UTF-8 string to the hash.
         *
         * @param {Uint8Array | string} data
         * @param {string} [encoding] only `utf8`/`utf-8`, and only for a string
         * @returns {Hash} this object, for chaining
         * @throws {TypeError} for a wrong argument count or type, an encoding
         * supplied with binary input, or an unsupported input encoding.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`,
         * `VAEL_CRYPTO_DIGESTED`, `VAEL_CRYPTO_LIMIT`, or
         * `VAEL_CRYPTO_DETACHED`.
         */
        update(data, encoding) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("update takes one or two arguments");
            }
            if (this.#closed) {
                throw hashError("VAEL_CRYPTO_CLOSED", "the hash object is closed");
            }
            if (this.#digested) {
                throw hashError("VAEL_CRYPTO_DIGESTED", "digest has already been called");
            }
            const isText = typeof data === "string";
            if (!isText && encoding !== undefined) {
                throw new makeTypeError("encoding must not be supplied for binary input");
            }
            const code = isText ? inputEncodingCode(encoding) : undefined;
            unwrapUnit(opHashUpdate(this.#id, data, code));
            return this;
        }

        /**
         * Finish the hash and return the digest.
         *
         * `digest()` returns a `Uint8Array`. A string encoding returns a
         * string: lowercase hex, padded standard Base64, unpadded URL-safe
         * Base64, or one code unit per byte for `latin1`/`binary`. An
         * unsupported encoding is rejected before the state is consumed.
         *
         * @param {"hex" | "base64" | "base64url" | "latin1" | "binary"} [encoding]
         * @returns {Uint8Array | string}
         * @throws {TypeError} for a second argument when the count is over one
         * or an unsupported encoding.
         * @throws {Error} with `code` `VAEL_CRYPTO_CLOSED`,
         * `VAEL_CRYPTO_DIGESTED`, or `VAEL_CRYPTO_LIMIT`.
         */
        digest(encoding) {
            if (arguments.length > 1) {
                throw new makeTypeError("digest takes at most one argument");
            }
            if (this.#closed) {
                throw hashError("VAEL_CRYPTO_CLOSED", "the hash object is closed");
            }
            if (this.#digested) {
                throw hashError("VAEL_CRYPTO_DIGESTED", "digest has already been called");
            }
            const code = outputEncodingCode(encoding);
            this.#digested = true;
            const response = opHashDigest(this.#id, code);
            if (!response.ok) throwCrypto(response);
            return response.value;
        }

        /**
         * Release this object's native state without producing a digest.
         *
         * Idempotent. A later `update` or `digest` throws `VAEL_CRYPTO_CLOSED`.
         * Closing is the deterministic way to stay below the per-runtime open
         * object limit; an object that is never closed or digested keeps its
         * slot until the runtime is dropped.
         *
         * @throws {TypeError} when any argument is supplied.
         */
        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            if (this.#closed) return;
            opHashRelease(this.#id);
            if (hashRegistry) {
                try {
                    cipherFinalizationUnregister(hashRegistry, this);
                } catch {
                    // Ignore if already unregistered.
                }
            }
            this.#closed = true;
        }

        /**
         * Alias for `close()`, for explicit-disposal call sites.
         *
         * @throws {TypeError} when any argument is supplied.
         */
        dispose() {
            if (arguments.length !== 0) {
                throw new makeTypeError("dispose takes no arguments");
            }
            this.close();
        }
    }

    /**
     * Create an incremental SHA-2 hash.
     *
     * @param {"sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @returns {Hash}
     * @throws {TypeError} when the argument count is not one or the value is
     * not a string.
     * @throws {Error} with `code` `VAEL_CRYPTO_ALGORITHM` for another name, or
     * `VAEL_CRYPTO_TOO_MANY_OBJECTS` when the per-runtime open-object cap is
     * reached. Close objects you will not digest with `close()`/`dispose()`;
     * an abandoned object counts against the cap until the runtime is dropped.
     */
    function createHash(algorithm) {
        if (arguments.length !== 1) {
            throw new makeTypeError("createHash takes exactly one argument");
        }
        return new Hash(hashToken, unwrapId(opHashCreate(algorithm)));
    }

    /**
     * Create an incremental HMAC.
     *
     * The key is a `Uint8Array` of exact bytes or a UTF-8 string. HMAC accepts
     * a key of any length, including zero. The key is copied now, so mutating
     * the caller's view afterwards does not change the MAC.
     *
     * @param {"sha1" | "sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @param {Uint8Array | string} key
     * @returns {Hash}
     * @throws {TypeError} when the argument count is not two or a value has
     * the wrong type.
     * @throws {Error} with `code` `VAEL_CRYPTO_ALGORITHM`,
     * `VAEL_CRYPTO_TOO_MANY_OBJECTS` when the per-runtime open-object cap is
     * reached, `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`. Close objects you
     * will not digest with `close()`/`dispose()`; an abandoned object counts
     * against the cap until the runtime is dropped.
     */
    function createHmac(algorithm, key) {
        if (arguments.length !== 2) {
            throw new makeTypeError("createHmac takes exactly two arguments");
        }
        return new Hash(hashToken, unwrapId(opHmacCreate(algorithm, key)));
    }

    /**
     * Await one asynchronous digest job and decode its bytes.
     *
     * Calling the join op removes the job from the resource table immediately.
     * An unawaited result is retained by this promise, not by the table. The
     * join op rejects if the worker could not produce a digest.
     */
    async function joinDigest(id, code) {
        let bytes;
        try {
            bytes = await opAsyncJoin(id);
        } catch {
            throw hashError("VAEL_CRYPTO_INTERNAL", "the hash worker failed");
        }
        return code === 0 ? bytes : latin1String(bytes);
    }

    /**
     * Hash one input on the runtime's bounded worker pool.
     *
     * Genuinely asynchronous: validation, budget admission, and a single bounded
     * copy of `data` into a module-owned buffer run before the returned Promise
     * exists, then all hashing runs on a blocking worker and the Promise
     * resolves on the isolate thread.
     * It does not wrap a blocking call in `Promise.resolve`. The input is copied
     * before the promise is returned, so mutating it afterwards does not change
     * the digest. The join starts immediately: ignoring the returned Promise
     * does not cancel the work, and dropping only the `run_file_async` entry
     * future does not either. Only runtime teardown aborts a queued job; a
     * running job cannot be stopped. At most 64 jobs, even empty ones, and 64 MiB of
     * copied data and HMAC key bytes may be pending; a submission over either
     * bound rejects with `VAEL_CRYPTO_BUSY`.
     *
     * @param {"sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @param {Uint8Array | string} data a string is encoded as UTF-8
     * @param {"hex" | "base64" | "base64url" | "latin1" | "binary"} [encoding]
     * @returns {Promise<Uint8Array | string>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function hashAsync(algorithm, data, encoding) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("hashAsync takes two or three arguments");
        }
        const code = outputEncodingCode(encoding);
        const id = unwrapId(opAsyncSubmit(algorithm, 0, undefined, data, code));
        return joinDigest(id, code);
    }

    /**
     * Compute an HMAC on the runtime's bounded worker pool.
     *
     * The asynchronous form of `createHmac(algorithm, key).update(data).digest
     * (encoding)`. The key and data are copied before the promise is returned.
     * The join starts immediately; ignoring the returned Promise does not
     * cancel the work. Only runtime teardown aborts a queued job; a running job
     * cannot be stopped.
     *
     * @param {"sha1" | "sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @param {Uint8Array | string} key a string is encoded as UTF-8
     * @param {Uint8Array | string} data a string is encoded as UTF-8
     * @param {"hex" | "base64" | "base64url" | "latin1" | "binary"} [encoding]
     * @returns {Promise<Uint8Array | string>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function hmacAsync(algorithm, key, data, encoding) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("hmacAsync takes three or four arguments");
        }
        const code = outputEncodingCode(encoding);
        const id = unwrapId(opAsyncSubmit(algorithm, 1, key, data, code));
        return joinDigest(id, code);
    }

    /**
     * Verify an HMAC tag in constant time.
     *
     * Rejects a truncated tag by returning `false`. The comparison covers the
     * full tag length and does not stop at the first differing byte.
     *
     * @param {"sha1" | "sha256" | "sha384" | "sha512"} algorithm
     * @param {Uint8Array | string} key
     * @param {Uint8Array | string} data
     * @param {Uint8Array} tag
     * @returns {boolean}
     */
    function hmacVerify(algorithm, key, data, tag) {
        if (arguments.length !== 4) {
            throw new makeTypeError("hmacVerify takes exactly four arguments");
        }
        return unwrapCrypto(opHmacVerify(algorithm, key, data, tag));
    }

    /**
     * Asynchronous form of `hmacVerify`, offloaded to the crypto blocking pool.
     *
     * @returns {Promise<boolean>}
     */
    async function hmacVerifyAsync(algorithm, key, data, tag) {
        if (arguments.length !== 4) {
            throw new makeTypeError("hmacVerifyAsync takes exactly four arguments");
        }
        const id = unwrapId(opHmacVerifyAsyncSubmit(algorithm, key, data, tag));
        return joinPassword(id, 2);
    }

    /**
     * Derive a key with RFC 7914 scrypt.
     *
     * `options` may set `N` (power of two, default 16384), `logN` (default 14),
     * `r` (default 8), `p` (default 1), and `maxmem` (default 32 MiB, hard cap
     * 64 MiB so one `scryptAsync` scratch reservation fits the 80 MiB pending
     * budget). The host rejects iterators, including ones whose prototype was
     * replaced, without advancing them or reading their backing objects.
     *
     * @param {Uint8Array | string} password
     * @param {Uint8Array | string} salt
     * @param {number} keyLen
     * @param {{ N?: number, logN?: number, r?: number, p?: number, maxmem?: number }} [options]
     * @returns {Uint8Array}
     */
    function scrypt(password, salt, keyLen, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("scrypt takes three or four arguments");
        }
        return unwrapCrypto(opScrypt(password, salt, keyLen, options));
    }

    /**
     * Asynchronous form of `scrypt`, offloaded to the crypto blocking pool.
     *
     * Options are validated by the same host check as `scrypt` before the job
     * is queued, so a rejected iterator is not advanced.
     *
     * @returns {Promise<Uint8Array>}
     */
    async function scryptAsync(password, salt, keyLen, options) {
        if (arguments.length < 3 || arguments.length > 4) {
            throw new makeTypeError("scryptAsync takes three or four arguments");
        }
        const id = unwrapId(opScryptAsyncSubmit(password, salt, keyLen, options));
        return joinPassword(id, 0);
    }

    /**
     * Compare two `Uint8Array`s in constant time when their lengths match.
     *
     * Non-`Uint8Array` throws `TypeError`. Detached buffers throw
     * `VAEL_CRYPTO_DETACHED`. `SharedArrayBuffer` views throw
     * `VAEL_CRYPTO_SHARED`. Different lengths return `false` without comparing
     * bytes. Equal lengths fold XOR differences over the whole slice.
     *
     * @param {Uint8Array} a
     * @param {Uint8Array} b
     * @returns {boolean}
     */
    function timingSafeEqual(a, b) {
        if (arguments.length !== 2) {
            throw new makeTypeError("timingSafeEqual takes exactly two arguments");
        }
        return unwrapCrypto(opTimingSafeEqual(a, b));
    }

    /**
     * Uniform random integer in `[min, max)`.
     *
     * `max` must be greater than `min`, both must be safe integers, and
     * `max - min` must be at most `2^48 - 1`.
     *
     * @param {number} min
     * @param {number} max
     * @returns {number}
     */
    function randomInt(min, max) {
        if (arguments.length !== 2) {
            throw new makeTypeError("randomInt takes exactly two arguments");
        }
        return unwrapCrypto(opRandomInt(min, max));
    }

    // PBKDF2 and bcrypt. These share the hash worker's bounded executor and
    // pending-job budget. The sync forms block the isolate; the async forms
    // return a Promise resolved by the same blocking pool. See
    // `vaeljs-core/src/crypto_hash/password.rs`.

    /**
     * Await one asynchronous PBKDF2 or bcrypt job and decode its bytes.
     *
     * Calling the join op removes the job from the resource table immediately.
     * An empty result is the worker-failure sentinel. `kind` is 0 for raw
     * PBKDF2 bytes, 1 for an ASCII bcrypt hash, and 2 for a verification
     * boolean encoded as one byte.
     */
    function uint8At(bytes, index) {
        const view = new makeDataView(
            typedArrayBuffer(bytes),
            typedArrayByteOffset(bytes),
            typedArrayByteLength(bytes),
        );
        return dataViewGetUint8(view, index);
    }

    async function joinPassword(id, kind) {
        const bytes = await opPasswordJoin(id);
        // An empty buffer means the join/resource was missing or the worker
        // panicked. A tagged buffer carries either success or a stable worker
        // failure category, so a failed CSPRNG draw is not flattened into an
        // internal error. Length and bytes are read through captured intrinsics
        // so a mutated `Uint8Array.prototype` cannot change the outcome.
        const byteLength = typedArrayByteLength(bytes);
        if (byteLength === 0) {
            throw hashError(
                "VAEL_CRYPTO_INTERNAL",
                "the password hashing worker failed",
            );
        }
        const tag = uint8At(bytes, 0);
        if (tag === 1) {
            throw hashError(
                "VAEL_CRYPTO_RANDOM",
                "operating system random number generator failed",
            );
        }
        if (tag === 2) {
            throw hashError(
                "VAEL_CRYPTO_LIMIT",
                "input exceeds the password hashing size limit",
            );
        }
        if (tag !== 0) {
            throw hashError(
                "VAEL_CRYPTO_INTERNAL",
                "the password hashing worker failed",
            );
        }
        if (kind === 1) {
            // The bcrypt hash is ASCII. Build the string from the payload
            // without slicing the host buffer through a mutable prototype.
            let text = "";
            for (let index = 1; index < byteLength; index += 1) {
                text += fromCharCode(uint8At(bytes, index));
            }
            return text;
        }
        if (kind === 2) return uint8At(bytes, 1) !== 0;
        // PBKDF2 output. Copy the payload without `subarray`/`slice`, whose
        // species lookup could run user JavaScript.
        const output = new makeUint8Array(byteLength - 1);
        for (let index = 1; index < byteLength; index += 1) {
            output[index - 1] = uint8At(bytes, index);
        }
        return output;
    }

    /**
     * Derive key material with PBKDF2.
     *
     * Synchronous: it blocks the isolate for the whole derivation. Use
     * `pbkdf2Async` to keep the event loop moving. `password` and `salt` are
     * exact `Uint8Array` bytes or strings encoded as UTF-8. This is not Node's
     * `crypto.pbkdf2Sync` and does not accept a digest name such as `sha1`.
     *
     * Limits: `iterations` is 1 through 1,000,000, `length` is 1 through 1024
     * bytes, and one password or salt is at most 1 MiB. These are vaeljs limits,
     * not PBKDF2 limits. A string is measured by its UTF-8 length before it is
     * copied.
     *
     * @param {"sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @param {Uint8Array | string} password
     * @param {Uint8Array | string} salt
     * @param {number} iterations integer 1 through 1,000,000
     * @param {number} length integer 1 through 1024
     * @returns {Uint8Array}
     * @throws {TypeError} when an argument has the wrong type or the argument
     * count is not exactly five.
     * @throws {RangeError} when `iterations` or `length` is outside its range.
     * @throws {Error} with `code` `VAEL_CRYPTO_ALGORITHM`,
     * `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`.
     */
    function pbkdf2(algorithm, password, salt, iterations, length) {
        if (arguments.length !== 5) {
            throw new makeTypeError("pbkdf2 takes exactly five arguments");
        }
        return unwrapCrypto(opPbkdf2(algorithm, password, salt, iterations, length));
    }

    /**
     * Derive key material with PBKDF2 on the runtime's bounded worker pool.
     *
     * Genuinely asynchronous: validation, budget admission, and one bounded
     * copy into a module-owned zeroizing buffer run on the isolate thread, then
     * the derivation runs on a blocking worker. It is not a
     * resolved-`Promise` wrapper around blocking work. The
     * inputs are copied before the promise is returned. The join starts
     * immediately; ignoring the returned Promise does not cancel the work, and
     * dropping only the `run_file_async` entry future does not either. Only
     * runtime teardown aborts a queued job; a running job cannot be stopped and
     * stays charged until it ends.
     *
     * Limits are the same as `pbkdf2`. PBKDF2 and bcrypt share the hash
     * worker's bounds: at most 64 jobs and 64 MiB of copied input may be
     * pending. A submission over either bound rejects with
     * `VAEL_CRYPTO_BUSY`.
     *
     * @param {"sha256" | "sha384" | "sha512"} algorithm case-insensitive
     * @param {Uint8Array | string} password
     * @param {Uint8Array | string} salt
     * @param {number} iterations integer 1 through 1,000,000
     * @param {number} length integer 1 through 1024
     * @returns {Promise<Uint8Array>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function pbkdf2Async(algorithm, password, salt, iterations, length) {
        if (arguments.length !== 5) {
            throw new makeTypeError("pbkdf2Async takes exactly five arguments");
        }
        const id = unwrapId(
            opPbkdf2Async(algorithm, password, salt, iterations, length),
        );
        return joinPassword(id, 0);
    }

    /**
     * Hash a password with bcrypt.
     *
     * Returns a 60-character modular-crypt string in the `$2b$` format. The
     * salt is 16 bytes from the operating system CSPRNG. The password is exact
     * bytes or a UTF-8 string; at most 72 bytes are accepted, and exactly 72
     * bytes are hashed as 72 bytes with no added NUL. A longer password throws
     * `VAEL_CRYPTO_LIMIT`; it is never silently truncated.
     *
     * `cost` is the logarithmic work factor, an integer from 4 through 16,
     * defaulting to 10. The upper bound is a vaeljs policy that keeps a single
     * call bounded; it is deliberately lower than bcrypt's format maximum.
     *
     * This is synchronous and blocks the isolate. Use `bcryptHashAsync` to
     * keep the event loop moving.
     *
     * @param {Uint8Array | string} password
     * @param {number} [cost=10] integer 4 through 16
     * @returns {string}
     * @throws {TypeError} when an argument has the wrong type or the argument
     * count is not one or two.
     * @throws {RangeError} when `cost` is not an integer in its range.
     * @throws {Error} with `code` `VAEL_CRYPTO_LIMIT`, `VAEL_CRYPTO_RANDOM`, or
     * `VAEL_CRYPTO_DETACHED`.
     */
    function bcryptHash(password, cost) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("bcryptHash takes one or two arguments");
        }
        return unwrapCrypto(opBcryptHash(password, cost));
    }

    /**
     * Hash a password with bcrypt on the runtime's bounded worker pool.
     *
     * The asynchronous form of `bcryptHash`, with the same password and cost
     * bounds. Argument validation, budget admission, and the copy run before
     * the promise is returned; the password is hashed on a blocking worker. The
     * join starts immediately; ignoring the returned Promise does not cancel
     * the work. Only runtime teardown aborts a queued job; a running job cannot
     * be stopped.
     *
     * @param {Uint8Array | string} password
     * @param {number} [cost=10] integer 4 through 16
     * @returns {Promise<string>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function bcryptHashAsync(password, cost) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("bcryptHashAsync takes one or two arguments");
        }
        const id = unwrapId(opBcryptHashAsync(password, cost));
        return joinPassword(id, 1);
    }

    /**
     * Verify a password against a bcrypt modular-crypt string.
     *
     * Accepts `$2a$`, `$2b$`, and `$2y$` hashes. A malformed string, an
     * unsupported version (`$2x$` included), or an encoded cost outside 4
     * through 16 returns `false` without computing a hash, so a malicious hash
     * cannot force an unbounded work factor. A password longer than 72 bytes
     * also returns `false`; it is not an error and is never truncated to a
     * partial match.
     *
     * The comparison inside the bcrypt primitive is constant-time. This is
     * synchronous and blocks the isolate for the work factor in `hash`; use
     * `bcryptVerifyAsync` to keep the event loop moving.
     *
     * @param {Uint8Array | string} password
     * @param {string} hash
     * @returns {boolean}
     * @throws {TypeError} when an argument has the wrong type or the argument
     * count is not exactly two.
     * @throws {Error} with `code` `VAEL_CRYPTO_LIMIT` or
     * `VAEL_CRYPTO_DETACHED` for an input that is too large or detached.
     */
    function bcryptVerify(password, hash) {
        if (arguments.length !== 2) {
            throw new makeTypeError("bcryptVerify takes exactly two arguments");
        }
        return unwrapCrypto(opBcryptVerify(password, hash));
    }

    /**
     * Verify a bcrypt hash on the runtime's bounded worker pool.
     *
     * A well-formed hash runs on a blocking worker. An oversized password or a
     * malformed or over-cost hash resolves to `false` without starting a
     * worker, because there is no expensive work to do. An invalid argument
     * type still rejects. When a worker is started, the join starts
     * immediately; ignoring the returned Promise does not cancel the work. Only
     * runtime teardown aborts a queued job; a running job cannot be stopped.
     *
     * @param {Uint8Array | string} password
     * @param {string} hash
     * @returns {Promise<boolean>}
     * @throws rejects with `TypeError` or an `Error` carrying a stable `code`.
     */
    async function bcryptVerifyAsync(password, hash) {
        if (arguments.length !== 2) {
            throw new makeTypeError("bcryptVerifyAsync takes exactly two arguments");
        }
        const response = opBcryptVerifyAsync(password, hash);
        if (!response.ok) throwCrypto(response);
        if (typeof response.value === "boolean") return response.value;
        return joinPassword(response.id, 2);
    }

    // GF(256) Shamir secret sharing. See `vaeljs-core/src/crypto_shamir.rs`.
    // Shares are bytewise compatible with the Neotales PLAB and rust-libraries
    // encodings, but the JavaScript objects are this module's own shape.

    /**
     * The ordinary `Error` this module reports for Shamir worker failures.
     *
     * @param {string} code
     * @param {string} message
     * @returns {Error}
     */
    function shamirError(code, message) {
        const error = new makeError(message);
        defineProperty(error, "code", {
            __proto__: null,
            value: code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        return error;
    }

    /**
     * Freeze a host-produced share record.
     *
     * The object's `index` property cannot be replaced afterwards, but its
     * `value` bytes remain an ordinary mutable `Uint8Array`.
     *
     * @param {{index: number, value: Uint8Array}} share
     * @returns {{index: number, value: Uint8Array}}
     */
    function freezeShare(share) {
        return freeze({ index: share.index, value: share.value });
    }

    /**
     * Copy host-produced share records into frozen objects.
     *
     * @param {Array<{index: number, value: Uint8Array}>} shares
     * @returns {Array<{index: number, value: Uint8Array}>}
     */
    function freezeShares(shares) {
        const out = [];
        for (let position = 0; position < shares.length; position += 1) {
            // Define an own data property. Assigning `out[position]` would walk
            // Array.prototype and could invoke a poisoned numeric setter.
            defineProperty(out, position, {
                __proto__: null,
                value: freezeShare(shares[position]),
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        return out;
    }

    /**
     * Split a secret into shares using Shamir secret sharing over GF(256).
     *
     * The field uses reduction polynomial `0x11b`, generator `0x03`, and
     * one-based share indexes, so the emitted share values are bytewise
     * compatible with the Neotales PLAB .NET and rust-libraries Shamir
     * encodings. Every non-constant polynomial coefficient comes from the
     * operating-system CSPRNG; there is no fallback. A CSPRNG failure throws
     * `VAEL_CRYPTO_RANDOM` rather than returning predictable shares.
     *
     * Every share has the same length as `secret`, so the secret length is
     * public. The share values are copies; mutating one does not change the
     * others. The returned records are frozen but their `Uint8Array` values are
     * mutable. This function is synchronous; `shamirSplitAsync` is the
     * nonblocking form.
     *
     * Automatic backing-store zeroization on GC applies to V8 (`vjs`). Lite
     * (`vjs-lite`) copies Shamir outputs into ordinary `Uint8Array`s; callers
     * that need them cleared immediately should `.fill(0)` after use.
     * Shares are not authenticated. Tampered shares, shares from different
     * splits, and too few shares reconstruct a different byte string, often
     * without any error. Use a separate authenticated envelope or out-of-band
     * check if wrong reconstruction must be detected.
     *
     * A `Uint8Array` backed by a `SharedArrayBuffer` is rejected with
     * `VAEL_CRYPTO_SHAMIR_SHARED`. Copying shared memory is not one coherent
     * snapshot: another agent can change it mid-copy. If shared memory is the
     * source, copy a synchronized snapshot into an ordinary non-shared buffer
     * first.
     *
     * Limits: `secret` is at most 8 MiB, `threshold` and `shareCount` are
     * integers from 2 through 255 with `shareCount >= threshold`, and
     * `secret.length * shareCount` is at most 64 MiB.
     *
     * @param {Uint8Array} secret
     * @param {number} threshold
     * @param {number} shareCount
     * @returns {Array<{index: number, value: Uint8Array}>}
     * @throws {TypeError} for a wrong argument count, a non-`Uint8Array`
     * secret, or a non-number threshold or share count.
     * @throws {RangeError} for an empty secret or a threshold or share count
     * outside its documented range.
     * @throws {Error} with `code` `VAEL_CRYPTO_LIMIT`, `VAEL_CRYPTO_RANDOM`,
     * `VAEL_CRYPTO_DETACHED`, or `VAEL_CRYPTO_SHAMIR_SHARED`.
     */
    function shamirSplit(secret, threshold, shareCount) {
        if (arguments.length !== 3) {
            throw new makeTypeError("shamirSplit takes exactly three arguments");
        }
        const response = opShamirSplit(secret, threshold, shareCount);
        return freezeShares(unwrapCrypto(response));
    }

    /**
     * Split a secret on the runtime's bounded blocking pool.
     *
     * Validation, budget admission, and one bounded copy of `secret` run before
     * the returned Promise exists; the random coefficients and all polynomial
     * arithmetic run on a blocking worker. Copying the finished shares into
     * JavaScript happens when the Promise resolves. This is not a resolved
     * Promise around a blocking call. Mutating `secret` after the call does not
     * change the result. The join starts immediately, so ignoring the Promise
     * does not cancel the work; only runtime teardown aborts a queued job.
     *
     * The same limits, share encoding, randomness source, authenticity, and
     * shared-buffer limitations as `shamirSplit` apply. Pending work shares the
     * `hashAsync` budget of at most 64 jobs and 64 MiB of the worker's exact
     * owned peak: the secret copy, one packed output, and the temporary noise
     * buffer. A submission over either bound rejects with `VAEL_CRYPTO_BUSY`.
     * The finished result is held in a zeroizing resource until it is
     * transferred to a zeroizing V8 backing store; if the runtime is dropped
     * first, the resource drop clears it.
     *
     * @param {Uint8Array} secret
     * @param {number} threshold
     * @param {number} shareCount
     * @returns {Promise<Array<{index: number, value: Uint8Array}>>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function shamirSplitAsync(secret, threshold, shareCount) {
        if (arguments.length !== 3) {
            throw new makeTypeError("shamirSplitAsync takes exactly three arguments");
        }
        const id = unwrapId(opShamirSplitAsync(secret, threshold, shareCount));
        const status = await opShamirJoin(id);
        const response = opShamirTake(id, 1);
        if (status.length !== 0) {
            // The worker reported a stable category; `take` also releases the
            // resource and returns the matching failure object.
            if (response.ok) {
                throw shamirError("VAEL_CRYPTO_INTERNAL", "the Shamir worker failed");
            }
            throwCrypto(response);
        }
        return freezeShares(unwrapCrypto(response));
    }

    /**
     * Recover a secret from Shamir shares over GF(256).
     *
     * The shares are interpolated at `x = 0`; interpolation coefficients are
     * computed once from the public indexes, not once per secret byte. When
     * `threshold` is supplied it must be an integer from 2 through 255 and at
     * least that many shares must be present; omitting it accepts any set of at
     * least two shares.
     *
     * This function does not authenticate shares. A genuine reconstruction is
     * only possible when the shares are untampered and from the same split. A
     * tampered set, a mixed set, or fewer than the original threshold produces
     * a byte string that is not the secret, and this function cannot tell.
     * Verify the result with a separate authenticated envelope or out-of-band
     * digest if that matters. The returned bytes are a new `Uint8Array`.
     *
     * A share `value` backed by a `SharedArrayBuffer` is rejected with
     * `VAEL_CRYPTO_SHAMIR_SHARED`. Copying shared memory is not one coherent
     * snapshot: another agent can change it mid-copy. If shared memory is the
     * source, copy a synchronized snapshot into an ordinary non-shared buffer
     * first.
     *
     * Limits: at least two and at most 255 shares are accepted, every share
     * value must have the same non-zero length of at most 8 MiB, and the total
     * share bytes are at most 64 MiB. The per-share limit is checked before
     * any value is copied and does not depend on the sync or async path.
     *
     * @param {Array<{index: number, value: Uint8Array}>} shares
     * @param {number} [threshold]
     * @returns {Uint8Array}
     * @throws {TypeError} for a wrong argument count, a non-array `shares`, a
     * non-object share, an accessor property, a missing or non-number index, or
     * a non-`Uint8Array` value.
     * @throws {RangeError} for a malformed count, a zero or out-of-range index,
     * an empty or unequal share value, or a supplied threshold that is invalid
     * or larger than the share count.
     * @throws {Error} with `code` `VAEL_CRYPTO_SHAMIR_DUPLICATE`,
     * `VAEL_CRYPTO_SHAMIR_LENGTH`, `VAEL_CRYPTO_SHAMIR_SHARED`,
     * `VAEL_CRYPTO_LIMIT`, or `VAEL_CRYPTO_DETACHED`.
     */
    function shamirCombine(shares, threshold) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("shamirCombine takes one or two arguments");
        }
        const response = opShamirCombine(shares, threshold);
        return unwrapCrypto(response);
    }

    /**
     * Recover a secret from Shamir shares on the runtime's bounded blocking
     * pool.
     *
     * Validation, budget admission, and one bounded copy of every share value
     * run before the returned Promise exists; interpolation runs on a blocking
     * worker. Copying the recovered bytes into JavaScript happens when the
     * Promise resolves. Mutating the share objects or their values after the
     * call does not change the result. The same authenticity and threshold
     * limitations as `shamirCombine` apply.
     *
     * Pending work shares the `hashAsync` budget of at most 64 jobs and 64 MiB
     * of the worker's exact owned peak: the copied shares, the recovered
     * secret, and the public interpolation basis. A submission over either
     * bound rejects with `VAEL_CRYPTO_BUSY`. The finished result is held in a
     * zeroizing resource until it is transferred to a zeroizing V8 backing
     * store; if the runtime is dropped first, the resource drop clears it.
     *
     * @param {Array<{index: number, value: Uint8Array}>} shares
     * @param {number} [threshold]
     * @returns {Promise<Uint8Array>}
     * @throws rejects with `TypeError`, `RangeError`, or an `Error` carrying a
     * stable `code`.
     */
    async function shamirCombineAsync(shares, threshold) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("shamirCombineAsync takes one or two arguments");
        }
        const id = unwrapId(opShamirCombineAsync(shares, threshold));
        const status = await opShamirJoin(id);
        const response = opShamirTake(id, 2);
        if (status.length !== 0) {
            if (response.ok) {
                throw shamirError("VAEL_CRYPTO_INTERNAL", "the Shamir worker failed");
            }
            throwCrypto(response);
        }
        return unwrapCrypto(response);
    }

    function blake3(data, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("blake3 takes one or two arguments");
        }
        return unwrapCrypto(opBlake3(data, options));
    }

    function blake3Keyed(key, data, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("blake3Keyed takes two or three arguments");
        }
        return unwrapCrypto(opBlake3Keyed(key, data, options));
    }

    function blake3DeriveKey(context, keyMaterial, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("blake3DeriveKey takes two or three arguments");
        }
        return unwrapCrypto(opBlake3DeriveKey(context, keyMaterial, options));
    }

    function blake2b(data, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("blake2b takes one or two arguments");
        }
        return unwrapCrypto(opBlake2b(data, options));
    }

    function blake2s(data, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("blake2s takes one or two arguments");
        }
        return unwrapCrypto(opBlake2s(data, options));
    }

    // A frozen module object, like `chars`: the properties cannot be replaced,
    // but the function objects themselves are shared with the imports.
    const crypto = Object.freeze({
        generateEnvelopeKey,
        randomBytes,
        randomInt,
        scrypt,
        scryptAsync,
        encrypt,
        decrypt,
        createEncryptor,
        createDecryptor,
        createHash,
        createHmac,
        hashAsync,
        hmacAsync,
        hmacVerify,
        hmacVerifyAsync,
        pbkdf2,
        pbkdf2Async,
        bcryptHash,
        bcryptHashAsync,
        bcryptVerify,
        bcryptVerifyAsync,
        shamirSplit,
        shamirSplitAsync,
        shamirCombine,
        shamirCombineAsync,
        blake3,
        blake3Keyed,
        blake3DeriveKey,
        blake2b,
        blake2s,
        timingSafeEqual,
    });

    /**
     * Turn an age host result object into a value or the documented exception.
     *
     * A host-side argument error is `TypeError`; every other failure is `Error`
     * with an own `code` defined through the captured `Object.defineProperty`,
     * so an inherited `Object.prototype.code` accessor cannot swallow it. The
     * host result object has a null prototype, so its properties cannot be
     * intercepted either.
     *
     * @param {{ok: boolean, value?: string, identity?: string, recipient?: string, name?: string, code?: string, message?: string}} response
     * @returns {string | Uint8Array | undefined}
     */
    function unwrapAge(response) {
        if (response.ok) return response.value;
        let error;
        if (response.name === "TypeError") {
            error = new makeTypeError(response.message);
        } else {
            error = new makeError(response.message);
            defineProperty(error, "code", {
                __proto__: null,
                value: response.code,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        throw error;
    }

    /**
     * Generate a new age identity and its recipient.
     *
     * Defaults to post-quantum hybrid ML-KEM-768 + X25519
     * (`AGE-SECRET-KEY-PQ-1...` / `age1pq1...`). Pass `{ algorithm: "x25519" }`
     * to generate a legacy X25519 key pair (`AGE-SECRET-KEY-1...` / `age1...`).
     *
     * Keep the identity secret. The returned strings are ordinary JavaScript
     * strings held in the V8 heap, so they cannot be zeroized in place; this
     * module stores no keys, does not derive or rotate them for the caller, and
     * does not promise zeroization.
     *
     * @param {{algorithm?: "mlkem768x25519" | "x25519"}} [options]
     * @returns {{identity: string, recipient: string}}
     * @throws {TypeError} when `options` or `options.algorithm` is invalid or too many arguments are supplied.
     * @throws {Error} with `code` `VAEL_AGE_RANDOM` when the OS CSPRNG fails.
     */
    function generateIdentity(options) {
        if (arguments.length > 1) {
            throw new makeTypeError("generateIdentity takes at most one argument");
        }
        const response = opAgeGenerateIdentity(options);
        if (!response.ok) unwrapAge(response);
        return { identity: response.identity, recipient: response.recipient };
    }

    /**
     * Derive the Bech32 recipient for an `mlkem768x25519` or `X25519` identity.
     *
     * @param {string} identity an `AGE-SECRET-KEY-PQ-1...` or `AGE-SECRET-KEY-1...` identity
     * @returns {string} the matching `age1pq1...` or `age1...` recipient
     * @throws {TypeError} when the argument is not a string or the argument
     * count is not exactly one.
     * @throws {Error} with `code` `VAEL_AGE_IDENTITY`, `VAEL_AGE_UNSUPPORTED`, or
     * `VAEL_AGE_INTERNAL`.
     */
    function identityToRecipient(identity) {
        if (arguments.length !== 1) {
            throw new makeTypeError("identityToRecipient takes exactly one argument");
        }
        if (typeof identity !== "string") {
            throw new makeTypeError("identity must be a string");
        }
        return unwrapAge(opAgeIdentityToRecipient(identity));
    }

    /**
     * Encrypt bytes to one `mlkem768x25519` or `X25519` recipient as a binary age v1 file.
     *
     * A recipient whose X25519 public key is a low-order point cannot produce a
     * usable shared secret and is rejected with `VAEL_AGE_RECIPIENT`.
     *
     * Security: the file key and payload nonce come from the operating system
     * CSPRNG; an entropy failure throws `VAEL_AGE_RANDOM` rather than falling
     * back. The plaintext and ciphertext are `Uint8Array`s in the V8 heap and
     * cannot be zeroized in place; this module does not store keys or promise
     * zeroization.
     *
     * @param {string} recipient an `age1pq1...` or `age1...` recipient
     * @param {Uint8Array} plaintext
     * @returns {Uint8Array} a binary age v1 file
     * @throws {TypeError} when an argument has the wrong type or the argument
     * count is not exactly two.
     * @throws {Error} with `code` `VAEL_AGE_RECIPIENT`, `VAEL_AGE_UNSUPPORTED`,
     * `VAEL_AGE_LIMIT`, `VAEL_AGE_RANDOM`, `VAEL_AGE_DETACHED`, or
     * `VAEL_AGE_INTERNAL`.
     */
    function ageEncrypt(recipient, plaintext) {
        if (arguments.length !== 2) {
            throw new makeTypeError("encrypt takes exactly two arguments");
        }
        if (typeof recipient !== "string") {
            throw new makeTypeError("recipient must be a string");
        }
        return unwrapAge(opAgeEncrypt(recipient, plaintext));
    }

    /**
     * Verify and decrypt one binary age v1 file with one `mlkem768x25519` or `X25519` identity.
     *
     * The header MAC and every payload chunk tag are verified before any
     * plaintext is returned. The recovered plaintext is a `Uint8Array` in the
     * V8 heap and cannot be zeroized in place; this module does not store keys
     * or promise zeroization.
     *
     * @param {string} identity an `AGE-SECRET-KEY-PQ-1...` or `AGE-SECRET-KEY-1...` identity
     * @param {Uint8Array} ciphertext a binary age v1 file
     * @returns {Uint8Array}
     * @throws {TypeError} when an argument has the wrong type or the argument
     * count is not exactly two.
     * @throws {Error} with `code` `VAEL_AGE_AUTH`, `VAEL_AGE_FORMAT`,
     * `VAEL_AGE_IDENTITY`, `VAEL_AGE_IDENTITY_MISMATCH`, `VAEL_AGE_UNSUPPORTED`,
     * `VAEL_AGE_LIMIT`, `VAEL_AGE_DETACHED`, or `VAEL_AGE_INTERNAL`.
     */
    function ageDecrypt(identity, ciphertext) {
        if (arguments.length !== 2) {
            throw new makeTypeError("decrypt takes exactly two arguments");
        }
        if (typeof identity !== "string") {
            throw new makeTypeError("identity must be a string");
        }
        return unwrapAge(opAgeDecrypt(identity, ciphertext));
    }

    /**
     * Inspect a binary age v1 file header without decrypting its payload.
     *
     * The header is parsed **without verifying its MAC**, so the result is
     * unauthenticated metadata that an attacker can forge; it is not a
     * substitute for `decrypt()`, which verifies the header MAC and every
     * payload chunk tag. `postQuantumStatus` follows age's recipient label
     * classifier, so a lone `scrypt` passphrase stanza reports `"yes"` even
     * though `decrypt()` still rejects `scrypt` with `VAEL_AGE_FORMAT`.
     *
     * @param {Uint8Array} ciphertext a binary age v1 file
     * @returns {{postQuantumStatus: "yes" | "no" | "unknown", isPostQuantum: boolean, stanzaTypes: string[], stanzaCount: number}}
     * @throws {TypeError} when the argument is not a `Uint8Array` or the argument
     * count is not exactly one.
     * @throws {Error} with `code` `VAEL_AGE_FORMAT`, `VAEL_AGE_LIMIT`,
     * `VAEL_AGE_DETACHED`, or `VAEL_AGE_INTERNAL`.
     */
    function ageInspect(ciphertext) {
        if (arguments.length !== 1) {
            throw new makeTypeError("inspect takes exactly one argument");
        }
        const value = unwrapAge(opAgeInspect(ciphertext));
        return {
            postQuantumStatus: value.postQuantumStatus,
            isPostQuantum: value.isPostQuantum,
            stanzaTypes: value.stanzaTypes,
            stanzaCount: value.stanzaCount,
        };
    }

    // A frozen module object, like `chars` and `crypto`: the properties cannot
    // be replaced, but the function objects themselves are shared with imports.
    const age = Object.freeze({
        generateIdentity,
        identityToRecipient,
        encrypt: ageEncrypt,
        decrypt: ageDecrypt,
        inspect: ageInspect,
    });

    /**
     * Turn a uuid host result object into a value or the documented exception.
     *
     * The host result object has a null prototype, so its properties cannot be
     * intercepted. The `code` is defined as an own property instead of assigned,
     * so an inherited `Object.prototype.code` accessor cannot swallow it.
     *
     * @param {{ok: boolean, value?: string, name?: string, code?: string, message?: string}} response
     * @returns {string}
     */
    function unwrapUuid(response) {
        if (response.ok) return response.value;
        const error = new makeError(response.message);
        defineProperty(error, "code", {
            __proto__: null,
            value: response.code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        // The host sends only a fixed diagnostic: an OS error number or one of
        // getrandom's fixed categories. It never sends entropy, UUID bytes, a
        // clock value, or the OS error text. `cause` is non-enumerable like a
        // native Error cause.
        if (typeof response.cause === "string") {
            defineProperty(error, "cause", {
                __proto__: null,
                value: response.cause,
                writable: true,
                enumerable: false,
                configurable: true,
            });
        }
        throw error;
    }

    /**
     * Generate a new RFC 9562 version 4 UUID.
     *
     * The 122 payload bits come from the operating system CSPRNG; the four
     * version bits are `0100` and the two variant bits are `10`. The result is
     * canonical lowercase text, 36 characters long. A version 4 UUID carries no
     * timestamp or sequence, so it has no order and must not be used as a sort
     * key.
     *
     * There is no insecure fallback: an entropy failure throws instead of
     * returning predictable or time-derived bytes.
     *
     * @returns {string}
     * @throws {TypeError} when any argument is supplied.
     * @throws {Error} with `code` `VAEL_UUID_RANDOM` when the OS CSPRNG fails.
     * Its optional `cause` is a fixed diagnostic such as
     * `getrandom: OS error 5`; it never contains entropy or UUID bytes.
     */
    function uuidV4() {
        if (arguments.length !== 0) {
            throw new makeTypeError("v4 takes no arguments");
        }
        return unwrapUuid(opUuidV4());
    }

    /**
     * Generate a new RFC 9562 version 7 UUID.
     *
     * The first 48 bits are the current Unix time in milliseconds, big-endian.
     * The version is `0111`, the variant is `10`, and the remaining 74 payload
     * bits come from the operating system CSPRNG. The result is canonical
     * lowercase text, 36 characters long.
     *
     * Ordering is only what the timestamp prefix provides: values from
     * different milliseconds sort by that timestamp when the system clock moves
     * forward, while values from the same millisecond are randomly ordered.
     * A clock step backwards can produce a value that sorts before an earlier
     * one, and values from different processes are not ordered. This function
     * does not promise monotonicity, uniqueness, or a total order; use an
     * explicit sequence or ordering field when the application needs one.
     *
     * A time before the Unix epoch or at or beyond 2^48 milliseconds is refused
     * rather than wrapped or clamped. There is no insecure fallback: an entropy
     * failure throws instead of returning predictable bytes.
     *
     * @returns {string}
     * @throws {TypeError} when any argument is supplied.
     * @throws {Error} with `code` `VAEL_UUID_CLOCK` when the clock is outside the
     * 48-bit timestamp range, or `VAEL_UUID_RANDOM` when the OS CSPRNG fails.
     * A random failure's optional `cause` is a fixed diagnostic such as
     * `getrandom: OS error 5`; it never contains entropy or UUID bytes.
     */
    function uuidV7() {
        if (arguments.length !== 0) {
            throw new makeTypeError("v7 takes no arguments");
        }
        return unwrapUuid(opUuidV7());
    }

    // A frozen module object, like `chars`, `crypto`, and `age`: the properties
    // cannot be replaced, but the function objects themselves are shared with
    // imports. There is no default export.
    const uuid = Object.freeze({
        v4: uuidV4,
        v7: uuidV7,
    });

    // The `uuid/v4` and `uuid/v7` subpath modules are thin views over the two
    // functions above. They expose the function as both the named export and the
    // default export, matching the conventional `uuid/v4` import shape, while
    // the aggregate `uuid` module has no default. The registry objects and the
    // ES module namespaces therefore list the same properties, and every path
    // shares the one function object.
    const uuidV4Module = Object.freeze({
        default: uuidV4,
        v4: uuidV4,
    });
    const uuidV7Module = Object.freeze({
        default: uuidV7,
        v7: uuidV7,
    });

    const fsHost = __VAEL_FS_HOST__;
    const fs = (__VAEL_FS_FACADE__)(fsHost);
    fsHost.setApi(fs);

    // The ssh module provides async-first and synchronous command execution and SFTP. Host
    // trust is mandatory and fail-closed: exactly one of `hostKey` or
    // `knownHosts` is required, and there is no unknown-host mode. The limits
    // below must match the constants in `vaeljs-core/src/ssh.rs`; the boundary
    // tests exercise both sides.
    const MAX_COMMAND_BYTES = 32768;
    const MAX_OUTPUT_BYTES = 8388608;
    const DEFAULT_CONNECT_TIMEOUT_MS = 15000;
    const DEFAULT_EXEC_TIMEOUT_MS = 30000;

    // The token that makes `SshConnection` constructible only by this shim.
    // It is module-private, so a caller cannot fabricate a connection handle.
    const sshConnectionToken = Symbol("vaeljs.ssh.Connection");

    /**
     * Create the ordinary `Error` this module reports, with a stable own
     * `code` and `name = "SshError"`. `code` is defined rather than assigned
     * so an inherited `Object.prototype.code` accessor cannot swallow it. The
     * message never contains a password, passphrase, key byte, command, or
     * output byte.
     */
    function sshError(code, message) {
        const error = new makeError(message);
        defineProperty(error, "name", {
            __proto__: null,
            value: "SshError",
            writable: true,
            enumerable: false,
            configurable: true,
        });
        defineProperty(error, "code", {
            __proto__: null,
            value: code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        return error;
    }

    /** Throw the exception described by one host result object. */
    function throwSsh(response) {
        if (response.name === "TypeError") {
            throw new makeTypeError(response.message);
        }
        if (response.name === "RangeError") {
            throw new makeRangeError(response.message);
        }
        throw sshError(response.code, response.message);
    }

    function decodeSshOutput(bytes) {
        typedArrayIndexOf(bytes, 0, Infinity);
        const response = opSshDecodeOutput(bytes);
        if (!response.ok) throwSsh(response);
        return response.value;
    }

    function checkSftpArity(count, required) {
        if (count < required || count > required + 1) {
            throw new makeTypeError("invalid SFTP argument count");
        }
    }

    function sshExecResult({ stdout, stderr, status, signal }) {
        const result = objectCreate(null);
        // Snapshot at creation so mutating the exposed buffers cannot change
        // text() / stderrText(). Lite captures the same snapshot.
        const stdoutText = decodeSshOutput(stdout);
        const stderrText = decodeSshOutput(stderr);
        function own(key, value) {
            const desc = objectCreate(null);
            desc.value = value;
            desc.writable = false;
            desc.enumerable = true;
            desc.configurable = false;
            defineProperty(result, key, desc);
        }
        own("stdout", stdout);
        own("stderr", stderr);
        own("status", status);
        own("signal", signal == null ? null : signal);
        own("text", () => stdoutText);
        own("stderrText", () => stderrText);
        return freeze(result);
    }

    /**
     * An authenticated SSH connection supporting async-first and synchronous
     * command execution and SFTP.
     *
     * Returned by `connect()` or `connectSync()`, not constructible by user
     * code. Operations serialize per connection (`VAEL_SSH_BUSY` if another
     * operation is already in flight). `close()` / `closeSync()` and `[Symbol.asyncDispose]`
     * / `[Symbol.dispose]` abort any in-flight operation immediately by
     * shutting down the underlying TCP socket without sending a graceful SSH
     * disconnect.
     */
    class SshConnection {
        #id;
        #closed = false;
        #gcToken = null;
        #sftp;

        static {
            if (sshDisposeSymbol !== null) {
                defineProperty(this.prototype, sshDisposeSymbol, {
                    __proto__: null,
                    value: function () {
                        if (
                            (typeof this !== "object" && typeof this !== "function") ||
                            this === null ||
                            !(#id in this)
                        ) {
                            throw new makeTypeError("SshConnection expected");
                        }
                        this.#closeSync();
                    },
                    enumerable: false,
                    writable: false,
                    configurable: false,
                });
            }
            if (sshAsyncDisposeSymbol !== null) {
                defineProperty(this.prototype, sshAsyncDisposeSymbol, {
                    __proto__: null,
                    value: async function () {
                        if (
                            (typeof this !== "object" && typeof this !== "function") ||
                            this === null ||
                            !(#id in this)
                        ) {
                            throw new makeTypeError("SshConnection expected");
                        }
                        await this.#close();
                    },
                    enumerable: false,
                    writable: false,
                    configurable: false,
                });
            }
        }

        constructor(token, id) {
            if (token !== sshConnectionToken) {
                throw new makeTypeError(
                    "SSH connections cannot be constructed directly; use connect() or connectSync()",
                );
            }
            this.#id = id;
            if (sshConnectionRegistry !== null) {
                this.#gcToken = { __proto__: null };
                sshFinalizationRegister(sshConnectionRegistry, this, id, this.#gcToken);
            }
            const conn = this;
            this.#sftp = freeze({
                __proto__: null,
                async readFile(path, options = undefined) {
                    checkSftpArity(arguments.length, 1);
                    return conn.#finishSftp(await opSshSftpMemory(id, path, [options, false]));
                },
                readFileSync(path, options = undefined) {
                    checkSftpArity(arguments.length, 1);
                    return conn.#finishSftp(opSshSftpMemorySync(id, path, [options, false]));
                },
                async readTextFile(path, options = undefined) {
                    checkSftpArity(arguments.length, 1);
                    return conn.#finishSftp(await opSshSftpMemory(id, path, [options, true]));
                },
                readTextFileSync(path, options = undefined) {
                    checkSftpArity(arguments.length, 1);
                    return conn.#finishSftp(opSshSftpMemorySync(id, path, [options, true]));
                },
                async writeFile(path, data, options = undefined) {
                    checkSftpArity(arguments.length, 2);
                    typedArrayIndexOf(data, 0, Infinity);
                    conn.#finishSftp(await opSshSftpMemory(id, path, [options, false, data]));
                },
                writeFileSync(path, data, options = undefined) {
                    checkSftpArity(arguments.length, 2);
                    typedArrayIndexOf(data, 0, Infinity);
                    conn.#finishSftp(opSshSftpMemorySync(id, path, [options, false, data]));
                },
                async writeTextFile(path, text, options = undefined) {
                    checkSftpArity(arguments.length, 2);
                    conn.#finishSftp(await opSshSftpMemory(id, path, [options, true, text]));
                },
                writeTextFileSync(path, text, options = undefined) {
                    checkSftpArity(arguments.length, 2);
                    conn.#finishSftp(opSshSftpMemorySync(id, path, [options, true, text]));
                },
                async stat(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.stat takes exactly one argument");
                    }
                    return conn.#finishSftp(await opSshSftpStat(conn.#id, remotePath));
                },
                statSync(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.statSync takes exactly one argument");
                    }
                    return conn.#finishSftp(opSshSftpStatSync(conn.#id, remotePath));
                },
                async readDir(remotePath, options = undefined) {
                    if (arguments.length < 1 || arguments.length > 2) {
                        throw new makeTypeError("sftp.readDir takes one or two arguments");
                    }
                    return conn.#finishSftp(await opSshSftpReadDir(conn.#id, remotePath, options));
                },
                readDirSync(remotePath, options = undefined) {
                    if (arguments.length < 1 || arguments.length > 2) {
                        throw new makeTypeError("sftp.readDirSync takes one or two arguments");
                    }
                    return conn.#finishSftp(opSshSftpReadDirSync(conn.#id, remotePath, options));
                },
                async mkdir(remotePath, options = undefined) {
                    if (arguments.length < 1 || arguments.length > 2) {
                        throw new makeTypeError("sftp.mkdir takes one or two arguments");
                    }
                    conn.#finishSftp(await opSshSftpMkdir(conn.#id, remotePath, options));
                },
                mkdirSync(remotePath, options = undefined) {
                    if (arguments.length < 1 || arguments.length > 2) {
                        throw new makeTypeError("sftp.mkdirSync takes one or two arguments");
                    }
                    conn.#finishSftp(opSshSftpMkdirSync(conn.#id, remotePath, options));
                },
                async remove(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.remove takes exactly one argument");
                    }
                    conn.#finishSftp(await opSshSftpRemove(conn.#id, remotePath));
                },
                removeSync(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.removeSync takes exactly one argument");
                    }
                    conn.#finishSftp(opSshSftpRemoveSync(conn.#id, remotePath));
                },
                async rmdir(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.rmdir takes exactly one argument");
                    }
                    conn.#finishSftp(await opSshSftpRmdir(conn.#id, remotePath));
                },
                rmdirSync(remotePath) {
                    if (arguments.length !== 1) {
                        throw new makeTypeError("sftp.rmdirSync takes exactly one argument");
                    }
                    conn.#finishSftp(opSshSftpRmdirSync(conn.#id, remotePath));
                },
                async upload(localPath, remotePath, options = undefined) {
                    if (arguments.length < 2 || arguments.length > 3) {
                        throw new makeTypeError("sftp.upload takes two or three arguments");
                    }
                    return conn.#finishSftp(
                        await opSshSftpUpload(conn.#id, localPath, remotePath, options),
                    );
                },
                uploadSync(localPath, remotePath, options = undefined) {
                    if (arguments.length < 2 || arguments.length > 3) {
                        throw new makeTypeError("sftp.uploadSync takes two or three arguments");
                    }
                    return conn.#finishSftp(
                        opSshSftpUploadSync(conn.#id, localPath, remotePath, options),
                    );
                },
                async download(remotePath, localPath, options = undefined) {
                    if (arguments.length < 2 || arguments.length > 3) {
                        throw new makeTypeError("sftp.download takes two or three arguments");
                    }
                    return conn.#finishSftp(
                        await opSshSftpDownload(conn.#id, remotePath, localPath, options),
                    );
                },
                downloadSync(remotePath, localPath, options = undefined) {
                    if (arguments.length < 2 || arguments.length > 3) {
                        throw new makeTypeError("sftp.downloadSync takes two or three arguments");
                    }
                    return conn.#finishSftp(
                        opSshSftpDownloadSync(conn.#id, remotePath, localPath, options),
                    );
                },
            });
            freeze(this);
        }

        #markClosed() {
            this.#closed = true;
            if (sshConnectionRegistry !== null && this.#gcToken !== null) {
                const token = this.#gcToken;
                this.#gcToken = null;
                try {
                    sshFinalizationUnregister(sshConnectionRegistry, token);
                } catch {
                    // Ignore if already unregistered.
                }
            }
        }

        #finishSftp(response) {
            if (!response.ok) {
                if (response.closed === true) this.#markClosed();
                throwSsh(response);
            }
            return response.value;
        }

        /** Whether this connection can no longer run a command or SFTP operation. */
        get closed() {
            if (this.#closed) return true;
            if (opSshIsClosed(this.#id)) {
                this.#markClosed();
                return true;
            }
            return false;
        }

        /** Frozen null-prototype SFTP client namespace bound to this connection. */
        get sftp() {
            return this.#sftp;
        }

        /**
         * Asynchronously execute one command on the blocking pool and return
         * its captured stdout, stderr, and exit status.
         *
         * @param {string | Uint8Array} command
         * @returns {Promise<SshExecResult>}
         */
        async exec(command) {
            if (arguments.length !== 1) {
                throw new makeTypeError("exec takes exactly one argument");
            }
            const response = await opSshExec(this.#id, command);
            if (!response.ok) {
                if (response.closed === true) this.#markClosed();
                throwSsh(response);
            }
            return sshExecResult(response);
        }

        /**
         * Synchronously execute one command and return its captured stdout, stderr, and
         * exit status.
         *
         * @param {string | Uint8Array} command
         * @returns {SshExecResult}
         */
        execSync(command) {
            if (arguments.length !== 1) {
                throw new makeTypeError("execSync takes exactly one argument");
            }
            const response = opSshExecSync(this.#id, command);
            if (!response.ok) {
                if (response.closed === true) this.#markClosed();
                throwSsh(response);
            }
            return sshExecResult(response);
        }

        async #close() {
            if (this.#closed) return;
            this.#markClosed();
            await opSshClose(this.#id);
        }

        #closeSync() {
            if (this.#closed) return;
            this.#markClosed();
            opSshCloseSync(this.#id);
        }

        /**
         * Close this connection asynchronously. Idempotent.
         *
         * Executes abortive socket shutdown immediately without awaiting any
         * in-flight worker lock.
         */
        async close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            await this.#close();
        }

        /**
         * Close this connection synchronously. Idempotent.
         *
         * Dropping/shutting down the native socket closes its TCP connection
         * immediately without sending an SSH disconnect message.
         */
        closeSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("closeSync takes no arguments");
            }
            this.#closeSync();
        }
    }

    freeze(SshConnection.prototype);
    freeze(SshConnection);

    /**
     * Asynchronously dial, verify, authenticate, and return an SSH connection
     * without blocking the V8 event loop.
     *
     * @param {object} options
     * @returns {Promise<SshConnection>}
     */
    async function sshConnect(options) {
        if (arguments.length !== 1) {
            throw new makeTypeError("connect takes exactly one argument");
        }
        const response = await opSshConnect(options);
        if (!response.ok) throwSsh(response);
        if (typeof response.id !== "number") {
            throw sshError(
                "VAEL_SSH_INTERNAL",
                "the SSH module returned an invalid connection handle",
            );
        }
        return new SshConnection(sshConnectionToken, response.id);
    }

    /**
     * Synchronously dial, verify, authenticate, and return an SSH connection.
     *
     * @param {object} options
     * @returns {SshConnection}
     */
    function sshConnectSync(options) {
        if (arguments.length !== 1) {
            throw new makeTypeError("connectSync takes exactly one argument");
        }
        const response = opSshConnectSync(options);
        if (!response.ok) throwSsh(response);
        if (typeof response.id !== "number") {
            throw sshError(
                "VAEL_SSH_INTERNAL",
                "the SSH module returned an invalid connection handle",
            );
        }
        return new SshConnection(sshConnectionToken, response.id);
    }

    // A frozen module object, like `chars` and `crypto`: the properties cannot
    // be replaced, but `connect` and `connectSync` are shared with the imports.
    // Host trust and credentials are per-call arguments; this module stores no keys.
    const ssh = Object.freeze({
        connect: sshConnect,
        connectSync: sshConnectSync,
        MAX_COMMAND_BYTES,
        MAX_OUTPUT_BYTES,
        DEFAULT_CONNECT_TIMEOUT_MS,
        DEFAULT_EXEC_TIMEOUT_MS,
    });
    const stdio = __VAEL_STDIO_FACTORY__({
        copy: Deno.core.ops.op_vael_stdio_copy,
        viewLength: Deno.core.ops.op_vael_stdio_view_length,
        slice: Deno.core.ops.op_vael_stdio_slice,
        write: Deno.core.ops.op_vael_stdio_write,
        writeBytes: Deno.core.ops.op_vael_stdio_write_bytes,
        read: Deno.core.ops.op_vael_stdio_read,
    }, __VAEL_STDIO_MAX_BYTES__);
    // The console module is the realm's installed console object. The console
    // shim runs before this script, so the registry, the module, and the global
    // share the exact function objects at installation time. It is deliberately
    // not frozen: it is the live console object, and replacing a method stays
    // visible through every path that holds the object. That is a mutation
    // contract, not a security boundary.
    const consoleModule = globalThis.console;

    // The `vael:os` built-in module object.
    //
    // Exposes twelve compile-time build-target constants (`platform`, `arch`,
    // `WINDOWS`, `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`,
    // `DIR_SEP`, `DEV_NULL`, `EXE_EXT`) substituted before this script runs.
    // `platform` uses Deno's `Deno.build.os` target vocabulary (`darwin`,
    // `linux`, `windows`, etc.), and `arch` uses normalized OCI/Go-style short
    // names (`amd64`, `arm64`, `386`, etc., not Rust's `x86_64`/`aarch64` or
    // Node's `x64`/`ia32`) for the target this runtime was compiled for.
    // Host release inspection (`release()`, `parseOsRelease()`,
    // `parseSystemVersionPlist()`), user directories (`vael:os/dirs`), and
    // user/group/elevation queries (`vael:os/user`) live in their dedicated
    // sibling modules. vaeljs installs no `os` global.
    // The `vael:cron` built-in module object.
    //
    // This is a UTC five-field cron parser and an in-process scheduler. The
    // grammar, the POSIX day-of-month/day-of-week rule, the 100-year occurrence
    // search, the scheduler's overlap and missed-tick rules, and the liveness
    // contract are documented in `vaeljs-core/src/cron.rs`. It is not Deno's
    // `Deno.cron`, Bun's `Bun.cron`, `node-cron`, or any other implementation's
    // compatibility layer.
    //
    // `cron(expression, callback, options?)` returns a frozen controller.
    // `dispose()` is idempotent and is also installed as `[Symbol.dispose]`
    // when the engine provides that symbol. `next(expression, after?)` returns
    // a `Date` or `null`. The host ops are captured once, so replacing
    // `Deno.core.ops` later does not change what this module calls.
    //
    // Scheduling: one callback runs at a time. A tick that arrives while the
    // previous callback is still running is skipped and reported as `overlap`.
    // A wake-up so late that the following occurrence is already due is
    // reported as `missed`; the stale occurrence is not run, and the schedule
    // continues from the current time. When `due` is the last occurrence the
    // `Date` range can represent, it is dispatched once and the job then stops
    // and releases its host resource, unless the preceding callback is still in
    // flight: the normal overlap rule then skips that occurrence and reports
    // `overlap`, and the job still stops and releases. The host wait re-reads
    // the wall clock at
    // least once a minute and resolves only once the clock reaches the due
    // time; the scheduler also re-reads it before dispatch, so a backward clock
    // adjustment postpones a tick instead of running it early. A forward jump
    // can still make a tick late, which the `missed` rule then discards rather
    // than replaying a backlog. A callback's thrown value or rejected Promise
    // is reported as `error` and does not stop the schedule. With no `onEvent`
    // observer, callback failures are written as a diagnostic line to stderr
    // so they are not silently lost; an exception thrown by `onEvent` itself is
    // discarded to keep the schedule alive.
    //
    // An undisposed job keeps the isolate alive: its pending wait op is
    // event-loop work. `dispose()` cancels the pending wait, but an already
    // started callback is not interrupted. Dropping the runtime abandons all
    // jobs. The scheduler uses the runtime's Tokio timer, not `setTimeout`, so a
    // callback that blocks the isolate delays every timer. There is no fake
    // timer surface: the deterministic test clock is a Rust-only test-support
    // hook and is absent from a normal build.
    const cron = (() => {
        const cronOps = Deno.core.ops;
        const opCreate = cronOps.op_vael_cron_create;
        const opDispose = cronOps.op_vael_cron_dispose;
        const opNext = cronOps.op_vael_cron_next;
        const opFollowing = cronOps.op_vael_cron_following;
        const opWait = cronOps.op_vael_cron_wait;
        const opNow = cronOps.op_vael_cron_now;
        const opActive = cronOps.op_vael_cron_active;

        const cronError = Error;
        const cronTypeError = TypeError;
        const cronRangeError = RangeError;
        const cronDate = Date;
        const cronGetTime = Function.prototype.call.bind(Date.prototype.getTime);
        const cronFreeze = Object.freeze;
        const cronDefineProperty = Object.defineProperty;
        const cronObjectKeys = Object.keys;
        const cronIsFinite = Number.isFinite;
        const cronIsNaN = Number.isNaN;
        const cronIsPromise =
            typeof Deno.core.isPromise === "function" ? Deno.core.isPromise : () => false;
        const cronObserve =
            typeof Deno.core.ops.op_vael_assert_observe_promise === "function"
                ? Deno.core.ops.op_vael_assert_observe_promise
                : null;
        const cronApply = Reflect.apply;
        const cronCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
        const cronDispose =
            typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;
        const cronPrint = Deno.core.print;
        const cronUnref =
            typeof Deno.core.unrefOpPromise === "function"
                ? Deno.core.unrefOpPromise
                : null;
        const cronRef =
            typeof Deno.core.refOpPromise === "function"
                ? Deno.core.refOpPromise
                : null;
        const MAX_EXPRESSION_BYTES = 512;
        const MAX_DATE_MS = 8_640_000_000_000_000;

        /**
         * A cron expression, length, limit, no-occurrence, or argument failure.
         *
         * `code` is one of `VAEL_CRON_EXPRESSION`, `VAEL_CRON_EXPRESSION_LENGTH`,
         * `VAEL_CRON_LIMIT`, `VAEL_CRON_NO_OCCURRENCE`, or `VAEL_CRON_ARGUMENT`.
         * The message is for people and may change; match on the code.
         */
        class CronError extends cronError {
            constructor(code, message) {
                super(message);
                cronDefineProperty(this, "name", {
                    __proto__: null,
                    value: "CronError",
                    writable: true,
                    enumerable: false,
                    configurable: true,
                });
                cronDefineProperty(this, "code", {
                    __proto__: null,
                    value: code,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        }

        function failure(outcome) {
            return new CronError(outcome.code, outcome.message);
        }

        function utf8Exceeds(text, limit) {
            let bytes = 0;
            for (let index = 0; index < text.length; index += 1) {
                const code = cronCharCodeAt(text, index);
                let add;
                if (code < 0x80) add = 1;
                else if (code < 0x800) add = 2;
                else if (code >= 0xd800 && code <= 0xdbff) {
                    const next = index + 1 < text.length ? cronCharCodeAt(text, index + 1) : 0;
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        add = 4;
                        index += 1;
                    } else add = 3;
                } else add = 3;
                bytes += add;
                if (bytes > limit) return true;
            }
            return false;
        }

        function requireExpression(expression) {
            if (typeof expression !== "string") {
                throw new cronTypeError("cron expression must be a string");
            }
            if (utf8Exceeds(expression, MAX_EXPRESSION_BYTES)) {
                throw new CronError(
                    "VAEL_CRON_EXPRESSION_LENGTH",
                    `the cron expression exceeds the ${MAX_EXPRESSION_BYTES}-byte limit`,
                );
            }
        }

        function parseAfter(after) {
            if (after === undefined) return opNow();
            if (typeof after === "number") {
                if (!cronIsFinite(after)) {
                    throw new cronRangeError(
                        "after must be a finite epoch millisecond number",
                    );
                }
                if (after > MAX_DATE_MS || after < -MAX_DATE_MS) {
                    throw new cronRangeError(
                        "after must be within the JavaScript Date range",
                    );
                }
                return after;
            }
            if (after !== null && typeof after === "object") {
                let time;
                try {
                    time = cronGetTime(after);
                } catch {
                    throw new cronTypeError(
                        "after must be a Date or an epoch millisecond number",
                    );
                }
                if (!cronIsFinite(time)) {
                    throw new cronRangeError("after is an invalid Date");
                }
                return time;
            }
            throw new cronTypeError(
                "after must be a Date or an epoch millisecond number",
            );
        }

        /**
         * The first occurrence strictly after `after`, as a `Date`, or `null`.
         *
         * `after` is a `Date` or an epoch millisecond number and defaults to
         * the host clock. Occurrences are UTC and have zero seconds and
         * milliseconds. An invalid expression throws `CronError`; a valid
         * expression with no occurrence in the 100-year search window, or none
         * within the `Date` range, returns `null`. This is a pure query: it
         * creates no job and schedules nothing.
         */
        function next(expression, after) {
            requireExpression(expression);
            if (arguments.length > 2) {
                throw new cronTypeError("next takes one or two arguments");
            }
            const at = parseAfter(after);
            const outcome = opNext(expression, at);
            if (!outcome.ok) throw failure(outcome);
            return outcome.value === null ? null : new cronDate(outcome.value);
        }

        /**
         * Run `callback` on a UTC cron schedule.
         *
         * The first tick is strictly after this call. The returned controller is
         * frozen; `dispose()` is idempotent and cancels the pending wait.
         * `options.onEvent(event)` receives `{ type: "overlap" | "missed" |
         * "error" | "stop", ... }` events. The callback is called with no
         * arguments; a returned Promise is awaited before the next tick is
         * considered available. If the next occurrence is the last minute the
         * `Date` range represents, it runs once and the job then stops and
         * releases its host resource. If the preceding callback is still in
         * flight, the overlap rule skips that final occurrence and reports
         * `overlap` instead; the job still stops and releases. Throws
         * `TypeError` for bad arguments and `CronError` for an invalid
         * expression or one with no future occurrence.
         */
        function cronJob(expression, callback, options) {
            requireExpression(expression);
            if (typeof callback !== "function") {
                throw new cronTypeError("cron callback must be a function");
            }
            let observer = null;
            if (options !== undefined) {
                if (options === null || typeof options !== "object") {
                    throw new cronTypeError("cron options must be an object");
                }
                const keys = cronObjectKeys(options);
                for (let index = 0; index < keys.length; index += 1) {
                    if (keys[index] !== "onEvent") {
                        throw new cronTypeError(`unknown cron option: ${keys[index]}`);
                    }
                }
                const candidate = options.onEvent;
                if (candidate !== undefined) {
                    if (typeof candidate !== "function") {
                        throw new cronTypeError("cron option onEvent must be a function");
                    }
                    observer = candidate;
                }
            }

            const created = opCreate(expression);
            if (!created.ok) throw failure(created);
            const token = created.token;
            let disposed = false;
            let inFlight = false;
            let unrefed = false;
            let currentWait = null;
            let stopReason = "disposed";
            let job;

            const MAX_THENABLE_DEPTH = 16;

            function assimilate(value, onFulfilled, onRejected, depth) {
                if (depth > MAX_THENABLE_DEPTH) {
                    onRejected(new cronTypeError("thenable assimilation exceeded the depth limit"));
                    return;
                }
                let settled = false;
                const finish = function (fn, payload) {
                    if (settled) return;
                    settled = true;
                    fn(payload);
                };
                if (value === null || (typeof value !== "object" && typeof value !== "function")) {
                    finish(onFulfilled, value);
                    return;
                }
                if (cronIsPromise(value) && cronObserve !== null) {
                    try {
                        cronObserve(
                            value,
                            function (fulfilled) {
                                finish(onFulfilled, fulfilled);
                            },
                            function (error) {
                                finish(onRejected, error);
                            },
                        );
                    } catch (error) {
                        finish(onRejected, error);
                    }
                    return;
                }
                let thenFn;
                try {
                    thenFn = value.then;
                } catch (error) {
                    finish(onRejected, error);
                    return;
                }
                if (typeof thenFn !== "function") {
                    finish(onFulfilled, value);
                    return;
                }
                try {
                    cronApply(thenFn, value, [
                        function (fulfilled) {
                            if (settled) return;
                            settled = true;
                            assimilate(fulfilled, onFulfilled, onRejected, depth + 1);
                        },
                        function (error) {
                            finish(onRejected, error);
                        },
                    ]);
                } catch (error) {
                    finish(onRejected, error);
                }
            }

            function emit(event) {
                if (observer === null) return;
                let returned;
                try {
                    returned = observer(cronFreeze(event));
                } catch {
                    // An observer that throws must not stop the schedule.
                    return;
                }
                assimilate(returned, function () {}, function () {
                    // An async observer rejection must not become unhandled or
                    // stop the schedule.
                }, 0);
            }

            function describeError(error) {
                try {
                    if (
                        error !== null &&
                        typeof error === "object" &&
                        typeof error.message === "string"
                    ) {
                        const name =
                            typeof error.name === "string" && error.name.length > 0
                                ? error.name
                                : "Error";
                        return `${name}: ${error.message}`;
                    }
                    return String(error);
                } catch {
                    return "unprintable error";
                }
            }

            function reportError(error, fatal) {
                if (observer !== null) {
                    emit({ type: "error", error, fatal });
                    return;
                }
                // No observer: write a diagnostic to stderr instead of throwing
                // from a microtask, so a failing callback never terminates the
                // schedule or the process.
                try {
                    cronPrint(`cron callback error: ${describeError(error)}\n`, true);
                } catch {
                    // A closed stderr must not stop the schedule either.
                }
            }

            function dispose(reason) {
                if (disposed) return;
                disposed = true;
                if (reason !== undefined) stopReason = reason;
                opDispose(token);
                emit({ type: "stop", reason: stopReason });
            }

            function jobNext(after) {
                if (arguments.length > 1) {
                    throw new cronTypeError("job.next takes zero or one argument");
                }
                const at = parseAfter(after);
                const value = opFollowing(token, at);
                if (cronIsNaN(value)) return null;
                return new cronDate(value);
            }

            function unref() {
                if (!disposed) {
                    unrefed = true;
                    if (currentWait !== null && cronUnref !== null) {
                        try {
                            cronUnref(currentWait);
                        } catch {
                            // The wait already settled.
                        }
                    }
                }
                return job;
            }

            function ref() {
                if (!disposed) {
                    unrefed = false;
                    if (currentWait !== null && cronRef !== null) {
                        try {
                            cronRef(currentWait);
                        } catch {
                            // The wait already settled.
                        }
                    }
                }
                return job;
            }

            let released = false;
            function releaseToken() {
                if (released) return;
                released = true;
                try {
                    opDispose(token);
                } catch {
                    // The slot is already released.
                }
                disposed = true;
            }
            try {
            job = {
                expression,
                dispose,
                next: jobNext,
                unref,
                ref,
            };
            cronDefineProperty(job, "disposed", {
                __proto__: null,
                get() {
                    return disposed;
                },
                enumerable: true,
                configurable: false,
            });
            cronDefineProperty(job, "active", {
                __proto__: null,
                get() {
                    return !disposed;
                },
                enumerable: true,
                configurable: false,
            });
            if (cronDispose !== null) {
                cronDefineProperty(job, cronDispose, {
                    __proto__: null,
                    value: dispose,
                    enumerable: false,
                    writable: false,
                    configurable: false,
                });
            }
            cronFreeze(job);
            (async () => {
                let due = created.next;
                try {
                    while (!disposed) {
                        const pending = opWait(token, due);
                        currentWait = pending;
                        if (unrefed && cronUnref !== null) {
                            try {
                                cronUnref(pending);
                            } catch {
                                // The wait already settled.
                            }
                        }
                        let woke;
                        try {
                            woke = await pending;
                        } finally {
                            currentWait = null;
                        }
                        if (disposed || woke === -1 || cronIsNaN(woke)) break;
                        due = woke;
                        const now = opNow();

                        // The wall clock can move backward between the wait
                        // resolving and this read. Waiting again for the same
                        // occurrence is the only safe response: dispatching
                        // here would run it before its due time.
                        if (now < due) continue;

                        if (inFlight) {
                            emit({
                                type: "overlap",
                                scheduledTime: new cronDate(due),
                                wokeAt: new cronDate(now),
                            });
                            const nextDue = opFollowing(token, now);
                            if (cronIsNaN(nextDue)) {
                                stopReason = "completed";
                                break;
                            }
                            due = nextDue;
                            continue;
                        }

                        // No following occurrence means `due` is the last
                        // representable one. It is still due and must run;
                        // the lookup after the callback stops the loop and
                        // releases the job.
                        const following = opFollowing(token, due);
                        if (cronIsNaN(following)) stopReason = "completed";
                        if (!cronIsNaN(following) && following <= now) {
                            emit({
                                type: "missed",
                                scheduledTime: new cronDate(due),
                                wokeAt: new cronDate(now),
                                skipped: 1,
                            });
                            if (following === now) {
                                due = following;
                            } else {
                                const nextDue = opFollowing(token, now);
                                if (cronIsNaN(nextDue)) {
                                    stopReason = "completed";
                                    break;
                                }
                                due = nextDue;
                            }
                            continue;
                        }

                        inFlight = true;
                        try {
                            const result = callback();
                            assimilate(
                                result,
                                function () {
                                    inFlight = false;
                                },
                                function (error) {
                                    inFlight = false;
                                    reportError(error, false);
                                },
                                0,
                            );
                        } catch (error) {
                            inFlight = false;
                            reportError(error, false);
                        }

                        const nextDue = opFollowing(token, due);
                        if (cronIsNaN(nextDue)) {
                            stopReason = "completed";
                            break;
                        }
                        due = nextDue;
                    }
                } catch (error) {
                    reportError(error, true);
                } finally {
                    dispose();
                }
            })();
            return job;
            } catch (error) {
                releaseToken();
                throw error;
            }
        }

        function activeJobs() {
            if (arguments.length !== 0) {
                throw new cronTypeError("activeJobs takes no arguments");
            }
            return opActive();
        }

        return cronFreeze({
            cron: cronJob,
            next,
            activeJobs,
            CronError,
        });
    })();

    const osOps = Deno.core.ops;
    const opOsRelease = osOps.op_vael_os_release;
    const opOsParseOsRelease = osOps.op_vael_os_parse_os_release;
    const opOsParseSystemVersionPlist = osOps.op_vael_os_parse_system_version_plist;
    const opOsUserCurrent = osOps.op_vael_os_user_current;
    const opOsUserLookup = osOps.op_vael_os_user_lookup;
    const opOsUserLookupGroup = osOps.op_vael_os_user_lookup_group;
    const opOsUserGroups = osOps.op_vael_os_user_groups;
    const opOsUserIsElevated = osOps.op_vael_os_user_is_elevated;
    const opOsUserCurrentAsync = osOps.op_vael_os_user_current_async;
    const opOsUserLookupAsync = osOps.op_vael_os_user_lookup_async;
    const opOsUserLookupGroupAsync = osOps.op_vael_os_user_lookup_group_async;
    const opOsUserGroupsAsync = osOps.op_vael_os_user_groups_async;
    const opOsDirsHome = osOps.op_vael_os_dirs_home;
    const opOsDirsConfig = osOps.op_vael_os_dirs_config;
    const opOsDirsData = osOps.op_vael_os_dirs_data;
    const opOsDirsLocalData = osOps.op_vael_os_dirs_local_data;
    const opOsDirsCache = osOps.op_vael_os_dirs_cache;
    const opOsDirsState = osOps.op_vael_os_dirs_state;
    const opOsDirsRuntime = osOps.op_vael_os_dirs_runtime;
    const opOsDirsTemp = osOps.op_vael_os_dirs_temp;
    const opOsDirsDesktop = osOps.op_vael_os_dirs_desktop;
    const opOsDirsDocuments = osOps.op_vael_os_dirs_documents;
    const opOsDirsDownloads = osOps.op_vael_os_dirs_downloads;
    const opOsDirsPictures = osOps.op_vael_os_dirs_pictures;
    const opOsDirsSpecialFolder = osOps.op_vael_os_dirs_special_folder;
    const opOsDirsXdg = osOps.op_vael_os_dirs_xdg;
    const opOsSignalsMap = osOps.op_vael_os_signals_map;
    const opOsSignalsSubscribe = osOps.op_vael_os_signals_subscribe;
    const opOsSignalsNext = osOps.op_vael_os_signals_next;
    const opOsSignalsDispose = osOps.op_vael_os_signals_dispose;
    const opOsSignalsWaitStart = osOps.op_vael_os_signals_wait_start;
    const opOsSignalsWaitJoin = osOps.op_vael_os_signals_wait_join;
    const opOsSignalsWaitDispose = osOps.op_vael_os_signals_wait_dispose;
    const opOsSignalsSend = osOps.op_vael_os_signals_send;
    const opOsSignalsRaise = osOps.op_vael_os_signals_raise;
    const opOsSysinfoHostname = osOps.op_vael_os_sysinfo_hostname;
    const opOsSysinfoUptime = osOps.op_vael_os_sysinfo_uptime;
    const opOsSysinfoCpus = osOps.op_vael_os_sysinfo_cpus;
    const opOsSysinfoMemory = osOps.op_vael_os_sysinfo_memory;
    const opOsSysinfoDiskUsage = osOps.op_vael_os_sysinfo_disk_usage;
    const opOsSysinfoLoadavg = osOps.op_vael_os_sysinfo_loadavg;
    const opOsSysinfoNetworkInterfaces = osOps.op_vael_os_sysinfo_network_interfaces;
    const opOsProcCurrent = osOps.op_vael_os_proc_current;
    const opOsProcList = osOps.op_vael_os_proc_list;
    const opOsProcGet = osOps.op_vael_os_proc_get;
    const opOsProcFindByName = osOps.op_vael_os_proc_find_by_name;
    const opOsProcIsRunning = osOps.op_vael_os_proc_is_running;

    const os = Object.freeze({
        platform: __VAEL_OS_PLATFORM__,
        arch: __VAEL_OS_ARCH__,
        WINDOWS: __VAEL_OS_WINDOWS__,
        LINUX: __VAEL_OS_LINUX__,
        DARWIN: __VAEL_OS_DARWIN__,
        FREEBSD: __VAEL_OS_FREEBSD__,
        UNIX: __VAEL_OS_UNIX__,
        EOL: __VAEL_OS_EOL__,
        PATH_SEP: __VAEL_OS_PATH_SEP__,
        DIR_SEP: __VAEL_OS_DIR_SEP__,
        DEV_NULL: __VAEL_OS_DEV_NULL__,
        EXE_EXT: __VAEL_OS_EXE_EXT__,
    });

    function unwrapOsOutcome(outcome) {
        if (outcome.ok) {
            return outcome.value;
        }
        if (outcome.name === "TypeError") {
            throw new makeTypeError(outcome.message);
        }
        if (outcome.name === "RangeError") {
            throw new makeRangeError(outcome.message);
        }
        const err = new makeError(outcome.message);
        if (outcome.code !== undefined) {
            defineProperty(err, "code", {
                __proto__: null,
                value: outcome.code,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        throw err;
    }

    function release() {
        if (arguments.length !== 0) {
            throw new makeTypeError("release takes no arguments");
        }
        return opOsRelease();
    }

    function parseOsRelease(content, kernelRelease) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("parseOsRelease takes 1 or 2 arguments");
        }
        return unwrapOsOutcome(opOsParseOsRelease(content, kernelRelease));
    }

    function parseSystemVersionPlist(content) {
        if (arguments.length !== 1) {
            throw new makeTypeError("parseSystemVersionPlist takes exactly one argument");
        }
        return unwrapOsOutcome(opOsParseSystemVersionPlist(content));
    }

    const osRelease = Object.freeze({
        release,
        parseOsRelease,
        parseSystemVersionPlist,
    });

    function current() {
        if (arguments.length !== 0) {
            throw new makeTypeError("current takes no arguments");
        }
        return unwrapOsOutcome(opOsUserCurrent());
    }

    function lookup(nameOrId) {
        if (arguments.length !== 1) {
            throw new makeTypeError("lookup takes exactly one argument");
        }
        return unwrapOsOutcome(opOsUserLookup(nameOrId));
    }

    function lookupGroup(nameOrId) {
        if (arguments.length !== 1) {
            throw new makeTypeError("lookupGroup takes exactly one argument");
        }
        return unwrapOsOutcome(opOsUserLookupGroup(nameOrId));
    }

    function groups(username) {
        if (arguments.length > 1) {
            throw new makeTypeError("groups takes at most one argument");
        }
        return unwrapOsOutcome(opOsUserGroups(username));
    }

    function isElevated() {
        if (arguments.length !== 0) {
            throw new makeTypeError("isElevated takes no arguments");
        }
        return unwrapOsOutcome(opOsUserIsElevated());
    }

    const textSlice = Function.prototype.call.bind(String.prototype.slice);
    const textStarts = Function.prototype.call.bind(String.prototype.startsWith);
    const jsonParse = JSON.parse;
    const objectKeys = Object.keys;
    const numberIsSafeInteger = Number.isSafeInteger;
    function hydrateOsValue(value) {
        if (value === null || typeof value !== "object") return value;
        if (arrayIsArray(value)) {
            const out = [];
            for (let i = 0; i < value.length; i += 1) {
                defineProperty(out, i, {
                    __proto__: null,
                    value: hydrateOsValue(value[i]),
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            return freeze(out);
        }
        const obj = objectCreate(null);
        const keys = objectKeys(value);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            obj[key] = hydrateOsValue(value[key]);
        }
        return freeze(obj);
    }

    function rejectOsName(name, label) {
        if (typeof name !== "string") {
            throw new makeTypeError(label + " requires a string or safe uint32");
        }
        if (name.length === 0) {
            throw new makeTypeError(label + " name must be a non-empty string");
        }
    }

    function hydrateOsJson(text) {
        if (text === "null") return null;
        if (textStarts(text, "err:")) {
            throw new makeError(textSlice(text, 4));
        }
        const raw = jsonParse(textStarts(text, "ok:") ? textSlice(text, 3) : text);
        return hydrateOsValue(raw);
    }

    async function currentAsync() {
        if (arguments.length !== 0) {
            throw new makeTypeError("currentAsync takes no arguments");
        }
        return hydrateOsJson(await opOsUserCurrentAsync());
    }

    async function lookupAsync(nameOrId) {
        if (arguments.length !== 1) {
            throw new makeTypeError("lookupAsync takes exactly one argument");
        }
        if (typeof nameOrId === "number") {
            if (!numberIsSafeInteger(nameOrId) || nameOrId < 0 || nameOrId > 0xffffffff) {
                throw new makeTypeError("lookupAsync id must be a safe uint32");
            }
            return hydrateOsJson(await opOsUserLookupAsync(true, nameOrId, ""));
        }
        rejectOsName(nameOrId, "lookupAsync");
        return hydrateOsJson(await opOsUserLookupAsync(false, 0, nameOrId));
    }

    async function lookupGroupAsync(nameOrId) {
        if (arguments.length !== 1) {
            throw new makeTypeError("lookupGroupAsync takes exactly one argument");
        }
        if (typeof nameOrId === "number") {
            if (!numberIsSafeInteger(nameOrId) || nameOrId < 0 || nameOrId > 0xffffffff) {
                throw new makeTypeError("lookupGroupAsync id must be a safe uint32");
            }
            return hydrateOsJson(await opOsUserLookupGroupAsync(true, nameOrId, ""));
        }
        rejectOsName(nameOrId, "lookupGroupAsync");
        return hydrateOsJson(await opOsUserLookupGroupAsync(false, 0, nameOrId));
    }

    async function groupsAsync(username) {
        if (arguments.length > 1) {
            throw new makeTypeError("groupsAsync takes at most one argument");
        }
        if (username !== undefined) {
            if (typeof username !== "string") {
                throw new makeTypeError("groupsAsync username must be a string");
            }
        }
        return hydrateOsJson(
            await opOsUserGroupsAsync(username !== undefined, username === undefined ? "" : username),
        );
    }

    const osUser = Object.freeze({
        current,
        currentAsync,
        lookup,
        lookupAsync,
        lookupGroup,
        lookupGroupAsync,
        groups,
        groupsAsync,
        isElevated,
    });

    function homeDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("homeDir takes no arguments");
        }
        return opOsDirsHome();
    }

    function configDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("configDir takes no arguments");
        }
        return opOsDirsConfig();
    }

    function dataDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("dataDir takes no arguments");
        }
        return opOsDirsData();
    }

    function localDataDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("localDataDir takes no arguments");
        }
        return opOsDirsLocalData();
    }

    function cacheDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("cacheDir takes no arguments");
        }
        return opOsDirsCache();
    }

    function stateDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("stateDir takes no arguments");
        }
        return opOsDirsState();
    }

    function runtimeDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("runtimeDir takes no arguments");
        }
        return opOsDirsRuntime();
    }

    function tempDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("tempDir takes no arguments");
        }
        return opOsDirsTemp();
    }

    function desktopDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("desktopDir takes no arguments");
        }
        return opOsDirsDesktop();
    }

    function documentsDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("documentsDir takes no arguments");
        }
        return opOsDirsDocuments();
    }

    function downloadsDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("downloadsDir takes no arguments");
        }
        return opOsDirsDownloads();
    }

    function picturesDir() {
        if (arguments.length !== 0) {
            throw new makeTypeError("picturesDir takes no arguments");
        }
        return opOsDirsPictures();
    }

    function specialFolder(folder) {
        if (arguments.length !== 1) {
            throw new makeTypeError("specialFolder takes exactly one argument");
        }
        const outcome = opOsDirsSpecialFolder(folder);
        if (!outcome.ok) {
            throw new makeTypeError(outcome.message);
        }
        return outcome.value;
    }

    function xdgDirs() {
        if (arguments.length !== 0) {
            throw new makeTypeError("xdgDirs takes no arguments");
        }
        return opOsDirsXdg();
    }

    const osDirs = Object.freeze({
        cacheDir,
        configDir,
        dataDir,
        desktopDir,
        documentsDir,
        downloadsDir,
        homeDir,
        localDataDir,
        picturesDir,
        runtimeDir,
        specialFolder,
        stateDir,
        tempDir,
        xdgDirs,
    });

    const osSignals = (() => {
        const hasOwnProp = Object.hasOwn;
        const stringStartsWith = Function.prototype.call.bind(String.prototype.startsWith);
        const stringSlice = Function.prototype.call.bind(String.prototype.slice);
        const sigQueueMicrotask = queueMicrotask;
        const sigDisposeSym =
            typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;
        const SIGNALS = opOsSignalsMap();
        const MAX_SIGNAL_LISTENERS = 1024;
        const hubs = new Map();

        function listenerCapError() {
            const err = new makeError("signal listener cap exceeded");
            defineProperty(err, "code", {
                __proto__: null,
                value: "VAEL_OS_SIGNAL_LISTENER_CAP",
                writable: true,
                enumerable: true,
                configurable: true,
            });
            return err;
        }

        function ensureHub(signal) {
            let hub = mapGet(hubs, signal);
            if (hub) return hub;
            const rid = unwrapOsOutcome(opOsSignalsSubscribe(signal));
            hub = {
                __proto__: null,
                signal,
                rid,
                handlers: [],
                disposed: false,
            };
            mapSet(hubs, signal, hub);
            pumpHub(hub);
            return hub;
        }

        function disposeHub(hub) {
            if (hub.disposed) return;
            hub.disposed = true;
            mapDelete(hubs, hub.signal);
            opOsSignalsDispose(hub.rid);
        }

        async function pumpHub(hub) {
            try {
                while (!hub.disposed) {
                    const delivered = await opOsSignalsNext(hub.rid);
                    if (!delivered || hub.disposed) break;
                    const snapshot = [];
                    for (let i = 0; i < hub.handlers.length; i += 1) {
                        defineProperty(snapshot, i, {
                            __proto__: null,
                            value: hub.handlers[i],
                            writable: true,
                            enumerable: true,
                            configurable: true,
                        });
                    }
                    for (let i = 0; i < snapshot.length; i += 1) {
                        const entry = snapshot[i];
                        if (entry.disposed) continue;
                        if (entry.isOnce) entry.disposeFn();
                        try {
                            const fn = entry.handler;
                            fn(hub.signal);
                        } catch (err) {
                            sigQueueMicrotask(() => {
                                throw err;
                            });
                        }
                    }
                }
            } finally {
                disposeHub(hub);
            }
        }

        function registerListener(signal, handler, isOnce) {
            if (typeof handler !== "function") {
                throw new makeTypeError("signal handler must be a function");
            }
            const hub = ensureHub(signal);
            if (hub.handlers.length >= MAX_SIGNAL_LISTENERS) {
                throw listenerCapError();
            }
            const entry = {
                __proto__: null,
                signal,
                handler,
                isOnce,
                disposed: false,
                disposeFn: null,
            };

            function dispose() {
                if (entry.disposed) return;
                entry.disposed = true;
                const next = [];
                for (let i = 0; i < hub.handlers.length; i += 1) {
                    if (hub.handlers[i] !== entry) {
                        defineProperty(next, next.length, {
                            __proto__: null,
                            value: hub.handlers[i],
                            writable: true,
                            enumerable: true,
                            configurable: true,
                        });
                    }
                }
                hub.handlers = next;
                if (hub.handlers.length === 0) {
                    disposeHub(hub);
                }
            }

            entry.disposeFn = dispose;
            defineProperty(hub.handlers, hub.handlers.length, {
                __proto__: null,
                value: entry,
                writable: true,
                enumerable: true,
                configurable: true,
            });

            const subscription = {
                __proto__: null,
                signal,
                dispose,
            };
            if (sigDisposeSym !== null) {
                defineProperty(subscription, sigDisposeSym, {
                    __proto__: null,
                    value: dispose,
                    enumerable: false,
                    writable: false,
                    configurable: false,
                });
            }
            freeze(subscription);
            return subscription;
        }

        function on(signal, handler) {
            if (arguments.length !== 2) {
                throw new makeTypeError("on takes exactly two arguments");
            }
            return registerListener(signal, handler, false);
        }

        function once(signal, handler) {
            if (arguments.length !== 2) {
                throw new makeTypeError("once takes exactly two arguments");
            }
            return registerListener(signal, handler, true);
        }

        function off(signal, handler) {
            if (arguments.length !== 2) {
                throw new makeTypeError("off takes exactly two arguments");
            }
            if (typeof signal !== "string" || !hasOwnProp(SIGNALS, signal)) {
                throw new makeTypeError("unsupported signal");
            }
            if (typeof handler !== "function") {
                throw new makeTypeError("signal handler must be a function");
            }
            const hub = mapGet(hubs, signal);
            if (!hub) return false;
            for (let i = 0; i < hub.handlers.length; i += 1) {
                const entry = hub.handlers[i];
                if (entry.handler === handler && !entry.disposed) {
                    entry.disposeFn();
                    return true;
                }
            }
            return false;
        }

        function raise(signal) {
            if (arguments.length !== 1) {
                throw new makeTypeError("raise takes exactly one argument");
            }
            unwrapOsOutcome(opOsSignalsRaise(signal));
        }

        async function waitFor(signal, options) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("waitFor takes 1 or 2 arguments");
            }
            const rid = unwrapOsOutcome(opOsSignalsWaitStart(signal, options));
            try {
                const status = await opOsSignalsWaitJoin(rid);
                if (stringStartsWith(status, "ok:")) {
                    return stringSlice(status, 3);
                }
                if (stringStartsWith(status, "timeout:")) {
                    const err = new makeError(stringSlice(status, 8));
                    defineProperty(err, "code", {
                        __proto__: null,
                        value: "VAEL_OS_SIGNAL_TIMEOUT",
                        writable: true,
                        enumerable: true,
                        configurable: true,
                    });
                    throw err;
                }
                if (stringStartsWith(status, "err:")) {
                    throw new makeError(stringSlice(status, 4));
                }
                throw new makeError("signal wait was cancelled");
            } finally {
                opOsSignalsWaitDispose(rid);
            }
        }

        function send(pid, signal) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("send takes 1 or 2 arguments");
            }
            unwrapOsOutcome(opOsSignalsSend(pid, signal));
        }

        return freeze({
            SIGNALS,
            on,
            once,
            off,
            waitFor,
            send,
            raise,
        });
    })();

    const osSysinfo = (() => {
        function hostname() {
            if (arguments.length !== 0) {
                throw new makeTypeError("hostname takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoHostname());
        }

        function uptime() {
            if (arguments.length !== 0) {
                throw new makeTypeError("uptime takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoUptime());
        }

        function cpus() {
            if (arguments.length !== 0) {
                throw new makeTypeError("cpus takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoCpus());
        }

        function memory() {
            if (arguments.length !== 0) {
                throw new makeTypeError("memory takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoMemory());
        }

        function diskUsage(path) {
            if (arguments.length !== 1) {
                throw new makeTypeError("diskUsage takes exactly one argument");
            }
            return unwrapOsOutcome(opOsSysinfoDiskUsage(path));
        }

        function loadavg() {
            if (arguments.length !== 0) {
                throw new makeTypeError("loadavg takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoLoadavg());
        }

        function networkInterfaces() {
            if (arguments.length !== 0) {
                throw new makeTypeError("networkInterfaces takes no arguments");
            }
            return unwrapOsOutcome(opOsSysinfoNetworkInterfaces());
        }

        return freeze({
            hostname,
            uptime,
            cpus,
            memory,
            diskUsage,
            loadavg,
            networkInterfaces,
        });
    })();

    const osProc = (() => {
        function current() {
            if (arguments.length !== 0) {
                throw new makeTypeError("current takes no arguments");
            }
            return unwrapOsOutcome(opOsProcCurrent());
        }

        function list(options) {
            if (arguments.length > 1) {
                throw new makeTypeError("list takes at most one argument");
            }
            return unwrapOsOutcome(opOsProcList(options));
        }

        function get(pid, options) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("get takes 1 or 2 arguments");
            }
            return unwrapOsOutcome(opOsProcGet(pid, options));
        }

        function findByName(name, options) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("findByName takes 1 or 2 arguments");
            }
            return unwrapOsOutcome(opOsProcFindByName(name, options));
        }

        function isRunning(pid) {
            if (arguments.length !== 1) {
                throw new makeTypeError("isRunning takes exactly one argument");
            }
            return unwrapOsOutcome(opOsProcIsRunning(pid));
        }

        return freeze({
            current,
            list,
            get,
            findByName,
            isRunning,
        });
    })();

    // The `vael:path` built-in module object.
    //
    // This is a lexical path implementation adapted from NeoLiteJS `neo:path` and
    // `@neotales/path`. See `vaeljs-core/THIRD_PARTY_NOTICES.md` for the exact
    // upstream revision, the adapted files, and the MIT notices. It is not a
    // drop-in replacement for Node's `path`, `@neotales/path`, or NeoLiteJS
    // `neo:path`.
    //
    // Scope: POSIX and Windows lexical operations only. The module does not read or
    // write files, check existence, resolve symlinks or junctions, read environment
    // variables, normalize Unicode, or validate Windows device names or alternate
    // data streams. It is not a containment check. The only host read is the
    // process working directory, through `opVaelPathCwd`, and only for
    // `resolve`/`relative`/`toNamespacedPath` when their inputs do not supply a
    // complete base. Glob and file URL helpers are deliberately absent.
    //
    // The two namespaces are frozen and available on every host. The named exports
    // select the build host's dialect from `opVaelPathIsWindows`, never from a
    // script-replaceable global. Every path argument must be a primitive string;
    // nothing is coerced. A NUL is rejected because it cannot appear in a usable
    // C path. Failures needing a working directory are `PathError` with an own
    // `code`: `PATH_CWD`, `PATH_CWD_DIALECT`, or `PATH_WINDOWS_ROOT`.
    //
    // `common` compares components as written and does not normalize or fold
    // case. On Windows it is the documented exception to the two-separator
    // input rule: it splits on `\` only, matching the reference, so `/` is not
    // a component boundary there.
    //
    // `relative` resolves its two endpoints against one lazy per-call cwd
    // snapshot. It reads the process cwd at most once per call, and not at all
    // when both endpoints already have a complete absolute base. `resolve` and
    // Windows `toNamespacedPath` likewise read at most once per call.
    //
    // This block is evaluated inside the `vael.js` IIFE before user code. It is
    // wrapped in its own scope so its captured intrinsics do not collide with the
    // other built-in modules.
    // Lazy factory loader & bootstrap-captured environment.
    // All built-in factories capture their ops and intrinsics through `vaelEnv`
    // at bootstrap time, before user code or host overrides run.
    const engine = "vael";
    let testEnsureHandler = null;
    const vaelCore = Deno.core;
    const vaelOps = vaelCore.ops;
    const coreIsPromise = vaelCore.isPromise;
    const coreCreateTimer = vaelCore.createTimer;
    const coreCancelTimer = vaelCore.cancelTimer;
    const corePrint = vaelCore.print;
    const coreSetUnhandledRejectionHandler = vaelCore.setUnhandledPromiseRejectionHandler;
    const coreEventLoopHasMoreWork = vaelCore.eventLoopHasMoreWork;
    const coreActiveWorkIds = vaelOps.op_vael_test_active_work_ids;
    const opVaelLoadFactory = vaelOps.op_vael_load_factory;
    const opVaelPermissionsCall = vaelOps.op_vael_permissions_call;
    const opVaelPermissionsLock = vaelOps.op_vael_permissions_lock;
    const opVaelPermissionsSeal = vaelOps.op_vael_permissions_seal;
    const opVaelPermissionsIsLocked = vaelOps.op_vael_permissions_is_locked;
    const opVaelPermissionsIsSealed = vaelOps.op_vael_permissions_is_sealed;

    const vaelObjectFacade = freeze({
        __proto__: null,
        create: Object.create,
        defineProperty,
        entries: Object.entries,
        freeze,
        getOwnPropertyDescriptor: Object.getOwnPropertyDescriptor,
        getOwnPropertyNames: Object.getOwnPropertyNames,
        getOwnPropertySymbols: Object.getOwnPropertySymbols,
        getPrototypeOf: Object.getPrototypeOf,
        hasOwn: Object.hasOwn,
        is: Object.is,
        keys: Object.keys,
        prototype: Object.prototype,
        setPrototypeOf: Object.setPrototypeOf,
    });
    const vaelMathFacade = freeze({
        __proto__: null,
        abs: Math.abs,
        ceil: Math.ceil,
        floor: Math.floor,
        log: Math.log,
        log10: Math.log10,
        max: Math.max,
        min: Math.min,
        pow: Math.pow,
        random: Math.random,
        round: Math.round,
        sqrt: Math.sqrt,
        trunc: Math.trunc,
    });
    const vaelJsonFacade = freeze({
        __proto__: null,
        parse: JSON.parse,
        stringify: JSON.stringify,
    });
    const vaelReflectFacade = freeze({
        __proto__: null,
        apply: Reflect.apply,
        construct: Reflect.construct,
        ownKeys: Reflect.ownKeys,
    });
    const NativeSymbolCtor = Symbol;
    const vaelSymbolFacade = (() => {
        const sym = (...args) => vaelReflectFacade.apply(NativeSymbolCtor, undefined, args);
        sym.asyncDispose = NativeSymbolCtor.asyncDispose;
        sym.asyncIterator = NativeSymbolCtor.asyncIterator;
        sym.dispose = NativeSymbolCtor.dispose;
        sym.for = NativeSymbolCtor.for.bind(NativeSymbolCtor);
        sym.hasInstance = NativeSymbolCtor.hasInstance;
        sym.iterator = NativeSymbolCtor.iterator;
        sym.species = NativeSymbolCtor.species;
        sym.toStringTag = NativeSymbolCtor.toStringTag;
        sym.prototype = NativeSymbolCtor.prototype;
        return freeze(sym);
    })();
    const vaelObjectKeys = vaelObjectFacade.keys;
    const vaelHasOwn = vaelObjectFacade.hasOwn;
    const bootDeno = freeze({
        core: freeze({
            ops: vaelOps,
            isPromise: coreIsPromise,
            createTimer: coreCreateTimer,
            cancelTimer: coreCancelTimer,
            print: corePrint,
            setPromiseHooks: typeof Deno !== "undefined" && Deno.core && typeof Deno.core.setPromiseHooks === "function" ? Deno.core.setPromiseHooks : undefined,
            setUnhandledPromiseRejectionHandler: coreSetUnhandledRejectionHandler,
            eventLoopHasMoreWork: coreEventLoopHasMoreWork,
        }),
    });

    const lazyBuilders = new Map();
    const lazyMemberGroups = new Map();
    const builtLazyGroups = new Map();

    // __VAEL_LAZY_FACTORIES__

    // The key is the canonical `vael:` specifier the loader serves. A bare
    // registry name is never a key: bare imports are not built-in modules.
    const modules = new Map([
        ["vael:age", age],
        // __VAEL_AMQP_REGISTRY_ENTRY__
        // __VAEL_ANSI_REGISTRY_ENTRY__
        // __VAEL_ARCHIVE_REGISTRY_ENTRY__
        ["vael:assert", null],
        // __VAEL_NATIVE_ENTRIES__
        // __VAEL_CONCURRENCY_REGISTRY_ENTRY__
        // __VAEL_CONFIG_REGISTRY_ENTRIES__
        ["vael:console", consoleModule],
        ["vael:cron", cron],
        ["vael:crypto", crypto],
        // __VAEL_DARWIN_REGISTRY_ENTRIES__
        // __VAEL_DB_REGISTRY_ENTRY__
        // __VAEL_DOTENV_REGISTRY_ENTRY__
        // __VAEL_ERROR_REGISTRY_ENTRY__
        // __VAEL_EXEC_REGISTRY_ENTRY__
        // __VAEL_FETCH_REGISTRY_ENTRY__
        // __VAEL_FMT_REGISTRY_ENTRIES__
        // __VAEL_FREEBSD_REGISTRY_ENTRIES__
        ["vael:fs", fs],
        ["vael:fs/acl", null],
        // __VAEL_HTML_REGISTRY_ENTRY__
        // __VAEL_HTTP_REGISTRY_ENTRY__
        // __VAEL_KEEPASS_REGISTRY_ENTRY__
        // __VAEL_LINUX_REGISTRY_ENTRIES__
        // __VAEL_LOG_REGISTRY_ENTRY__
        // __VAEL_METRICS_REGISTRY_ENTRY__
        // __VAEL_NATS_REGISTRY_ENTRY__
        ["vael:os", os],
        ["vael:os/dirs", osDirs],
        // __VAEL_ENV_REGISTRY_ENTRY__
        // __VAEL_OS_FACADES_KEYRING_REGISTRY_ENTRY__
        ["vael:os/proc", osProc],
        ["vael:os/release", osRelease],
        // __VAEL_OS_FACADES_SERVICE_REGISTRY_ENTRY__
        ["vael:os/signals", osSignals],
        ["vael:os/sysinfo", osSysinfo],
        ["vael:os/user", osUser],
        // __VAEL_OTEL_REGISTRY_ENTRY__
        ["vael:path", null],
        // __VAEL_REDIS_REGISTRY_ENTRY__
        // __VAEL_RESILIENCE_REGISTRY_ENTRIES__
        // __VAEL_RESULTS_REGISTRY_ENTRY__
        // __VAEL_S3_REGISTRY_ENTRY__
        // __VAEL_SLICES_REGISTRY_ENTRY__
        ["vael:ssh", ssh],
        ["vael:stdio", stdio],
        // __VAEL_NATIVE_STRINGS_ENTRY__
        // __VAEL_TEMPLATE_REGISTRY_ENTRY__
        ["vael:test", null],
        // __VAEL_TRACE_REGISTRY_ENTRY__
        // __VAEL_UNIX_REGISTRY_ENTRIES__
        ["vael:uuid", uuid],
        ["vael:uuid/v4", uuidV4Module],
        ["vael:uuid/v7", uuidV7Module],
        // __VAEL_WIN32_REGISTRY_ENTRIES__
    ]);

    const vaelCharsMod = mapGet(modules, "vael:chars");
    const vaelCharsHost = vaelCharsMod
        ? (() => {
            const h = vaelObjectFacade.create(null);
            h.toUpper = vaelCharsMod.toUpper;
            h.toLower = vaelCharsMod.toLower;
            return freeze(h);
        })()
        : undefined;
    // Private slot shared by the lazy `vael:fetch` and telemetry factories
    // for auto-instrumentation. Only bootstrap code receives this object
    // (through the frozen `vaelEnv` bag below); it is never installed on
    // globalThis, so guest code cannot reach or replace the handler.
    const vaelFetchInstrumentationSlot = vaelObjectFacade.create(null);
    vaelFetchInstrumentationSlot.handler = null;
    // Private slot for the `vael:http` buffered-Response inspector.
    // The web-globals installer hands the helper (which lives only on
    // the private `__vaelWebGlobals` bag) to this slot through the
    // temporary bootstrap sink below; the lazy `vael:http` factory
    // then receives it as a private closure argument. The sink is
    // deleted by the runtime assembly before user code runs, and the
    // slot itself is reachable only through the frozen bootstrap
    // bags — the legacy global inspect carrier never exists.
    const vaelHttpInspectSlot = vaelObjectFacade.create(null);
    vaelHttpInspectSlot.inspectWebResponseBody = null;
    Object.defineProperty(globalThis, "__vaelHttpInspectSink", {
        __proto__: null,
        value: (fn) => {
            vaelHttpInspectSlot.inspectWebResponseBody =
                typeof fn === "function" ? fn : null;
        },
        writable: true,
        configurable: true,
        enumerable: false,
    });
    // Private slot for the pristine AbortSignal state/subscribe hooks
    // used by the lazy `vael:fetch` factory. The web-globals installer
    // hands them to this slot through the temporary
    // `__vaelAbortSignalSink` setter below (via the fs host's
    // `__vaelFsSignalHooks` bridge) during bootstrap, BEFORE any user
    // code runs; the sink is deleted before user code runs and the
    // slot itself is reachable only through the frozen bootstrap
    // bags. The lazy fetch factory therefore never reads mutable
    // `globalThis.signalState` / `globalThis.subscribe`, which guest
    // code could replace before the first `vael:fetch` import to
    // suppress abort cancellation.
    const vaelAbortSignalSlot = vaelObjectFacade.create(null);
    vaelAbortSignalSlot.signalState = null;
    vaelAbortSignalSlot.subscribe = null;
    Object.defineProperty(globalThis, "__vaelAbortSignalSink", {
        __proto__: null,
        value: (stateHook, subscribeHook) => {
            vaelAbortSignalSlot.signalState =
                typeof stateHook === "function" ? stateHook : null;
            vaelAbortSignalSlot.subscribe =
                typeof subscribeHook === "function" ? subscribeHook : null;
        },
        writable: true,
        configurable: true,
        enumerable: false,
    });

    const primUncurry = (fn) => Function.prototype.call.bind(fn);
    const primStringCharCodeAt = primUncurry(String.prototype.charCodeAt);
    const primStringSlice = primUncurry(String.prototype.slice);
    const primStringIndexOf = primUncurry(String.prototype.indexOf);
    const primStringToLowerCase = lowerCase;
    const primArrayJoin = primUncurry(Array.prototype.join);
    const primObjectToString = primUncurry(Object.prototype.toString);
    const primStringToWellFormed =
        typeof String.prototype.toWellFormed === "function"
            ? primUncurry(String.prototype.toWellFormed)
            : undefined;
    const primFunctionHasInstance = Function.prototype[NativeSymbolCtor.hasInstance];
    const primDateCtor = Date;
    const primDateParse = Date.parse;
    const primDateNow = Date.now;
    const primDateToIsoString = primUncurry(Date.prototype.toISOString);
    const primNumberIsFinite = Number.isFinite;
    const primNumberIsInteger = Number.isInteger;
    const primNumberIsSafeInteger = Number.isSafeInteger;
    const primArrayIsArray = Array.isArray;
    const primArrayPush = primUncurry(Array.prototype.push);
    const primHasOwn = primUncurry(Object.prototype.hasOwnProperty);
    const primMaxSafeInteger = Number.MAX_SAFE_INTEGER;
    const primBigInt = typeof BigInt === "function" ? BigInt : undefined;
    const primSymbolDispose = NativeSymbolCtor.dispose;
    const primSymbolAsyncDispose = NativeSymbolCtor.asyncDispose;
    const primPromiseResolve = Function.prototype.call.bind(Promise.resolve, Promise);
    const primPromiseThen = promiseThen;
    const primReflectApply = vaelReflectFacade.apply;
    const primWeakSetAdd = weakSetAdd;
    const primMapForEach = mapForEachEntry;
    const primSetHas = primUncurry(Set.prototype.has);
    const primSetAdd = primUncurry(Set.prototype.add);
    const primSetDelete = primUncurry(Set.prototype.delete);
    const primSetClear = primUncurry(Set.prototype.clear);
    const primSetForEach = primUncurry(Set.prototype.forEach);
    // RAW (non-uncurried) intrinsics for the messaging facades, captured
    // eagerly here during bootstrap — before any user code runs — and
    // handed over only through the frozen vaelEnv bag below. Messaging
    // wrappers invoke them exclusively via the captured Reflect.apply,
    // never via live prototype reads or `.call` lookups at import time.
    const primObjectHasOwnPropertyRaw = Object.prototype.hasOwnProperty;
    const primPromiseThenRaw = Promise.prototype.then;
    const primPromiseAllSettledRaw = Promise.allSettled;
    const primFinalizationUnregisterRaw =
        typeof FinalizationRegistry === "function"
            ? FinalizationRegistry.prototype.unregister
            : undefined;
    const primFinalizationRegisterRaw =
        typeof FinalizationRegistry === "function"
            ? FinalizationRegistry.prototype.register
            : undefined;
    const primMapForEachRaw = Map.prototype.forEach;
    const primMapSetRaw = Map.prototype.set;
    const primMapGetRaw = Map.prototype.get;
    const primMapDeleteRaw = Map.prototype.delete;
    const primMapClearRaw = Map.prototype.clear;
    const primSetAddRaw = Set.prototype.add;
    const primSetDeleteRaw = Set.prototype.delete;
    const primSetForEachRaw = Set.prototype.forEach;
    const primSetClearRaw = Set.prototype.clear;
    const primSetHasRaw = Set.prototype.has;
    const primArrayPushRaw = Array.prototype.push;
    const primArrayShiftRaw = Array.prototype.shift;
    const primArrayMapRaw = Array.prototype.map;
    const primObjectKeysRaw = Object.keys;
    const primObjectEntriesRaw = Object.entries;
    const primStringToUpperCaseRaw = String.prototype.toUpperCase;
    const primGetOwnPropertyDescriptorRaw = Object.getOwnPropertyDescriptor;
    const vaelPrimordials = freeze({
        __proto__: null,
        objectCreate: vaelObjectFacade.create,
        objectDefineProperty: vaelObjectFacade.defineProperty,
        objectFreeze: vaelObjectFacade.freeze,
        objectGetOwnPropertyDescriptor: vaelObjectFacade.getOwnPropertyDescriptor,
        objectGetOwnPropertyNames: vaelObjectFacade.getOwnPropertyNames,
        objectGetOwnPropertySymbols: vaelObjectFacade.getOwnPropertySymbols,
        objectGetPrototypeOf: vaelObjectFacade.getPrototypeOf,
        objectKeys: vaelObjectFacade.keys,
        hasOwn: primHasOwn,
        arrayIsArray: primArrayIsArray,
        arrayPush: primArrayPush,
        arraySlice: primUncurry(Array.prototype.slice),
        arraySplice: primUncurry(Array.prototype.splice),
        arrayFilter: primUncurry(Array.prototype.filter),
        arrayMap: primUncurry(Array.prototype.map),
        arraySort: primUncurry(Array.prototype.sort),
        arrayJoin: primArrayJoin,
        arrayValues: primUncurry(Array.prototype.values),
        finalizationRegister: typeof FinalizationRegistry === "function"
            ? primUncurry(FinalizationRegistry.prototype.register)
            : undefined,
        finalizationUnregister: typeof FinalizationRegistry === "function"
            ? primUncurry(FinalizationRegistry.prototype.unregister)
            : undefined,
        FinalizationRegistry: typeof FinalizationRegistry === "function"
            ? FinalizationRegistry
            : undefined,
        encodeURIComponent: typeof encodeURIComponent === "function"
            ? encodeURIComponent
            : undefined,
        decodeURIComponent: typeof decodeURIComponent === "function"
            ? decodeURIComponent
            : undefined,
        stringToUpperCase: primUncurry(String.prototype.toUpperCase),
        regexpTest: primUncurry(RegExp.prototype.test),
        mapSizeGet: primUncurry(
            Object.getOwnPropertyDescriptor(Map.prototype, "size").get,
        ),
        setSizeGet: primUncurry(
            Object.getOwnPropertyDescriptor(Set.prototype, "size").get,
        ),
        objectPrototype: Object.prototype,
        arrayIncludes: primUncurry(Array.prototype.includes),
        arrayIndexOf: primUncurry(Array.prototype.indexOf),
        arrayFrom: Array.from,
        arrayShift: primUncurry(Array.prototype.shift),
        arrayReverse: primUncurry(Array.prototype.reverse),
        jsonParse: vaelJsonFacade.parse,
        jsonStringify: vaelJsonFacade.stringify,
        numberIsFinite: primNumberIsFinite,
        numberIsInteger: primNumberIsInteger,
        numberIsSafeInteger: primNumberIsSafeInteger,
        maxSafeInteger: primMaxSafeInteger,
        mathFloor: vaelMathFacade.floor,
        mathMin: vaelMathFacade.min,
        mathMax: vaelMathFacade.max,
        stringCharCodeAt: primStringCharCodeAt,
        stringSlice: primStringSlice,
        stringIndexOf: primStringIndexOf,
        stringLastIndexOf: primUncurry(String.prototype.lastIndexOf),
        stringToLowerCase: primStringToLowerCase,
        URL: typeof URL === "function" ? URL : undefined,
        urlOriginGet: (() => {
            try {
                const desc = Object.getOwnPropertyDescriptor(URL.prototype, "origin");
                return desc && typeof desc.get === "function" ? desc.get : undefined;
            } catch {
                return undefined;
            }
        })(),
        stringStartsWith: primUncurry(String.prototype.startsWith),
        stringEndsWith: primUncurry(String.prototype.endsWith),
        stringIncludes: primUncurry(String.prototype.includes),
        stringTrim: primUncurry(String.prototype.trim),
        stringSplit: primUncurry(String.prototype.split),
        stringReplace: primUncurry(String.prototype.replace),
        stringPadEnd: primUncurry(String.prototype.padEnd),
        stringPadStart: primUncurry(String.prototype.padStart),
        stringFromCharCode: String.fromCharCode,
        dateNow: primDateNow,
        Date: primDateCtor,
        dateParse: primDateParse,
        dateToIsoString: primDateToIsoString,
        BigInt: primBigInt,
        Promise: makePromise,
        promiseThen: primPromiseThen,
        promiseResolve: primPromiseResolve,
        Error: makeError,
        TypeError: makeTypeError,
        RangeError: makeRangeError,
        WeakMap: makeWeakMap,
        weakMapGet,
        weakMapSet,
        weakMapHas,
        weakMapDelete,
        WeakSet,
        weakSetAdd: primWeakSetAdd,
        weakSetHas,
        weakSetDelete,
        Map,
        Set,
        mapGet,
        mapSet,
        mapHas: Function.prototype.call.bind(Map.prototype.has),
        mapDelete,
        mapClear: Function.prototype.call.bind(Map.prototype.clear),
        mapForEach: primMapForEach,
        setHas: primSetHas,
        setAdd: primSetAdd,
        setDelete: primSetDelete,
        setClear: primSetClear,
        setForEach: primSetForEach,
        Uint8Array: makeUint8Array,
        uint8ArrayProto: makeUint8Array.prototype,
        String,
        reflectApply: primReflectApply,
        symbolDispose: primSymbolDispose,
        symbolAsyncDispose: primSymbolAsyncDispose,
    });
    const primStringCodePointAt = primUncurry(String.prototype.codePointAt);
    const primStringIncludes = primUncurry(String.prototype.includes);
    const primStringSplit = primUncurry(String.prototype.split);
    const primStringLastIndexOf = primUncurry(String.prototype.lastIndexOf);
    const primArraySlice = primUncurry(Array.prototype.slice);
    const primArrayPop = primUncurry(Array.prototype.pop);
    const primArraySort = primUncurry(Array.prototype.sort);
    const primObjectKeys = vaelObjectFacade.keys;
    const primGetOwnPropertyDescriptor = vaelObjectFacade.getOwnPropertyDescriptor;
    const primFnCall = primUncurry(Function.prototype.call);
    const primObjectIs = Object.is;
    const primNumberCtor = Number;
    const primBooleanCtor = Boolean;
    const primNumberIsNaN = Number.isNaN;
    const primNumberParseInt = Number.parseInt;
    const primNumberToString = primUncurry(Number.prototype.toString);
    const primNumberToExponential = primUncurry(Number.prototype.toExponential);
    const primNumberToPrecision = primUncurry(Number.prototype.toPrecision);
    const primNumberToFixed = primUncurry(Number.prototype.toFixed);
    const primNumberToLocaleString = primUncurry(Number.prototype.toLocaleString);
    const primNumberValueOf = primUncurry(Number.prototype.valueOf);
    const primStringValueOf = primUncurry(String.prototype.valueOf);
    const primBooleanValueOf = primUncurry(Boolean.prototype.valueOf);
    const primBigIntValueOf =
        primBigInt === undefined ? undefined : primUncurry(primBigInt.prototype.valueOf);
    const primBigIntToString =
        primBigInt === undefined ? undefined : primUncurry(primBigInt.prototype.toString);
    const primMathAbs = Math.abs;
    const primMathRound = Math.round;
    const primMathFloor = Math.floor;
    const primMathTrunc = Math.trunc;
    const primMathPow = Math.pow;
    const primMathLog = Math.log;
    const primMathLog10 = Math.log10;
    const primStringStartsWith = primUncurry(String.prototype.startsWith);
    const primStringPadStart = primUncurry(String.prototype.padStart);
    const primStringPadEnd = primUncurry(String.prototype.padEnd);
    const primStringRepeat = primUncurry(String.prototype.repeat);
    const primStringToUpperCase = primUncurry(String.prototype.toUpperCase);
    const primRegexpExec = primUncurry(RegExp.prototype.exec);
    const primRegexpToString = primUncurry(RegExp.prototype.toString);
    const primRegexpGetter = (name) => {
        const descriptor = Object.getOwnPropertyDescriptor(RegExp.prototype, name);
        return descriptor && typeof descriptor.get === "function"
            ? primUncurry(descriptor.get)
            : undefined;
    };
    const primRegexpSourceGet = primRegexpGetter("source");
    const primRegexpHasIndicesGet = primRegexpGetter("hasIndices");
    const primRegexpGlobalGet = primRegexpGetter("global");
    const primRegexpIgnoreCaseGet = primRegexpGetter("ignoreCase");
    const primRegexpMultilineGet = primRegexpGetter("multiline");
    const primRegexpDotAllGet = primRegexpGetter("dotAll");
    const primRegexpUnicodeGet = primRegexpGetter("unicode");
    const primRegexpUnicodeSetsGet = primRegexpGetter("unicodeSets");
    const primRegexpStickyGet = primRegexpGetter("sticky");
    const primErrorIsError =
        typeof Error.isError === "function" ? Error.isError.bind(Error) : null;
    const primNativeURIError = URIError;
    const primNativeDate = Date;
    const primNativeMap = Map;
    const primNativeSet = Set;
    const primSymbolDescriptionGet = (() => {
        const description = Object.getOwnPropertyDescriptor(Symbol.prototype, "description");
        return description && typeof description.get === "function"
            ? primUncurry(description.get)
            : undefined;
    })();
    const primMakeWeakSet = WeakSet;
    const primMapSizeGet = primUncurry(
        Object.getOwnPropertyDescriptor(Map.prototype, "size").get,
    );
    const primSetSizeGet = primUncurry(
        Object.getOwnPropertyDescriptor(Set.prototype, "size").get,
    );
    const primDateValueOf = primUncurry(Date.prototype.valueOf);
    const primDateToISOString = primUncurry(Date.prototype.toISOString);
    const primMapEntries = primUncurry(Map.prototype.entries);
    const primSetValues = primUncurry(Set.prototype.values);
    const primMapIteratorNext = primUncurry(
        Object.getPrototypeOf(new Map().entries()).next,
    );
    const primSetIteratorNext = primUncurry(
        Object.getPrototypeOf(new Set().values()).next,
    );
    const primArrayBufferIsView = ArrayBuffer.isView;
    // `vael:http` bootstrap captures, taken here (before user code runs) so
    // later replacement of `globalThis.Response`/`setTimeout`/`clearTimeout`
    // or of `Response`/`Headers`/`ReadableStream` prototype methods cannot
    // change what the http factory uses at first import. Timers fall back
    // to the bootstrap-captured core timer when no global timer exists yet.
    const primHttpGetter = (proto, name) => {
        if (!proto) return undefined;
        const descriptor = Object.getOwnPropertyDescriptor(proto, name);
        return descriptor && typeof descriptor.get === "function"
            ? primUncurry(descriptor.get)
            : undefined;
    };
    const primHttpMethod = (proto, name) =>
        proto && typeof proto[name] === "function" ? primUncurry(proto[name]) : undefined;
    const primHttpResponseCtor = typeof Response === "function" ? Response : null;
    const primHttpReadableStreamCtor =
        typeof ReadableStream === "function" ? ReadableStream : null;
    const primHttpHeadersCtor = typeof Headers === "function" ? Headers : null;
    const primHttpResponseStatusGet = primHttpGetter(
        primHttpResponseCtor && primHttpResponseCtor.prototype,
        "status",
    );
    const primHttpResponseHeadersGet = primHttpGetter(
        primHttpResponseCtor && primHttpResponseCtor.prototype,
        "headers",
    );
    const primHttpResponseBodyGet = primHttpGetter(
        primHttpResponseCtor && primHttpResponseCtor.prototype,
        "body",
    );
    const primHttpResponseArrayBuffer = primHttpMethod(
        primHttpResponseCtor && primHttpResponseCtor.prototype,
        "arrayBuffer",
    );
    const primHttpHeadersGet = primHttpMethod(
        primHttpHeadersCtor && primHttpHeadersCtor.prototype,
        "get",
    );
    const primHttpHeadersForEach = primHttpMethod(
        primHttpHeadersCtor && primHttpHeadersCtor.prototype,
        "forEach",
    );
    const primHttpReadableStreamGetReader = primHttpMethod(
        primHttpReadableStreamCtor && primHttpReadableStreamCtor.prototype,
        "getReader",
    );
    const primHttpReadableStreamCancel = primHttpMethod(
        primHttpReadableStreamCtor && primHttpReadableStreamCtor.prototype,
        "cancel",
    );
    const primHttpReaderProto =
        typeof ReadableStreamDefaultReader === "function"
            ? ReadableStreamDefaultReader.prototype
            : null;
    const primHttpReaderRead = primHttpMethod(primHttpReaderProto, "read");
    const primHttpReaderCancel = primHttpMethod(primHttpReaderProto, "cancel");
    const primHttpReaderReleaseLock = primHttpMethod(primHttpReaderProto, "releaseLock");
    const primHttpArrayBufferByteLengthGet = primHttpGetter(ArrayBuffer.prototype, "byteLength");
    const primHttpSetTimeoutFn =
        typeof setTimeout === "function"
            ? setTimeout
            : typeof coreCreateTimer === "function"
              ? (callback, ms) => coreCreateTimer(callback, ms, undefined, false, true, false)
              : null;
    const primHttpClearTimeoutFn =
        typeof clearTimeout === "function"
            ? clearTimeout
            : typeof coreCancelTimer === "function"
              ? (timer) => coreCancelTimer(timer)
              : null;
    // Captured at bootstrap (before user code) for lazy `vael:db`
    // host bags, which must never read the live `Math.random`.
    const primMathRandomFn = Math.random;
    const vaelIntrinsics = freeze({
        __proto__: null,
        NativeError: makeError,
        NativeTypeError: makeTypeError,
        NativeRangeError: makeRangeError,
        NativeURIError: primNativeURIError,
        NativeRegExp: RegExp,
        NativeDate: primNativeDate,
        NativeMap: primNativeMap,
        NativeSet: primNativeSet,
        NativeBigInt: primBigInt,
        TypeError: makeTypeError,
        RangeError: makeRangeError,
        defineProperty,
        freeze,
        create: vaelObjectFacade.create,
        objectCreate: vaelObjectFacade.create,
        objectDefineProperty: vaelObjectFacade.defineProperty,
        objectFreeze: vaelObjectFacade.freeze,
        objectKeys: primObjectKeys,
        getPrototypeOf: vaelObjectFacade.getPrototypeOf,
        getOwnPropertyDescriptor: primGetOwnPropertyDescriptor,
        objectGetPrototypeOf: vaelObjectFacade.getPrototypeOf,
        objectGetOwnPropertyDescriptor: vaelObjectFacade.getOwnPropertyDescriptor,
        objectPrototype: vaelObjectFacade.prototype,
        ownKeys: vaelReflectFacade.ownKeys,
        hasOwn: primHasOwn,
        fnCall: primFnCall,
        objectIs: primObjectIs,
        isArray: primArrayIsArray,
        arrayIsArray: primArrayIsArray,
        isInteger: primNumberIsInteger,
        numberIsInteger: primNumberIsInteger,
        isSafeInteger: primNumberIsSafeInteger,
        numberIsSafeInteger: primNumberIsSafeInteger,
        numberIsNaN: primNumberIsNaN,
        numberIsFinite: primNumberIsFinite,
        numberParseInt: primNumberParseInt,
        numberToString: primNumberToString,
        numberToExponential: primNumberToExponential,
        numberToPrecision: primNumberToPrecision,
        numberToFixed: primNumberToFixed,
        numberToLocaleString: primNumberToLocaleString,
        numberValueOf: primNumberValueOf,
        stringValueOf: primStringValueOf,
        booleanValueOf: primBooleanValueOf,
        bigintValueOf: primBigIntValueOf,
        bigintToString: primBigIntToString,
        toNativeBoolean: primBooleanCtor,
        toNativeNumber: primNumberCtor,
        toNativeString: String,
        mathMin: vaelMathFacade.min,
        mathMax: vaelMathFacade.max,
        mathAbs: primMathAbs,
        mathRound: primMathRound,
        mathFloor: primMathFloor,
        mathTrunc: primMathTrunc,
        mathPow: primMathPow,
        mathLog: primMathLog,
        mathLog10: primMathLog10,
        charCodeAt: primStringCharCodeAt,
        codePointAt: primStringCodePointAt,
        fromCodePoint: String.fromCodePoint,
        slice: primStringSlice,
        strSlice: primStringSlice,
        indexOf: primStringIndexOf,
        strIndexOf: primStringIndexOf,
        strIncludes: primStringIncludes,
        strToLowerCase: primStringToLowerCase,
        strStartsWith: primStringStartsWith,
        strPadStart: primStringPadStart,
        strPadEnd: primStringPadEnd,
        strRepeat: primStringRepeat,
        strToUpperCase: primStringToUpperCase,
        split: primStringSplit,
        lower: primStringToLowerCase,
        lastIndexOf: primStringLastIndexOf,
        includes: primStringIncludes,
        regexpExec: primRegexpExec,
        regexpToString: primRegexpToString,
        regexpSourceGet: primRegexpSourceGet,
        regexpHasIndicesGet: primRegexpHasIndicesGet,
        regexpGlobalGet: primRegexpGlobalGet,
        regexpIgnoreCaseGet: primRegexpIgnoreCaseGet,
        regexpMultilineGet: primRegexpMultilineGet,
        regexpDotAllGet: primRegexpDotAllGet,
        regexpUnicodeGet: primRegexpUnicodeGet,
        regexpUnicodeSetsGet: primRegexpUnicodeSetsGet,
        regexpStickyGet: primRegexpStickyGet,
        errorIsError: primErrorIsError,
        symbolDescriptionGet: primSymbolDescriptionGet,
        Symbol: NativeSymbolCtor,
        makeWeakSet: primMakeWeakSet,
        weakSetAdd: primWeakSetAdd,
        weakSetHas,
        weakSetDelete,
        mapSizeGet: primMapSizeGet,
        setSizeGet: primSetSizeGet,
        mapEntries: primMapEntries,
        setValues: primSetValues,
        setHas: primSetHas,
        setAdd: primSetAdd,
        setDelete: primSetDelete,
        setClear: primSetClear,
        mapIteratorNext: primMapIteratorNext,
        setIteratorNext: primSetIteratorNext,
        dateValueOf: primDateValueOf,
        dateToISOString: primDateToISOString,
        arrayBufferIsView: primArrayBufferIsView,
        typedArrayLengthGet: typedArrayLength,
        typedArrayTagGet: typedArrayToStringTag,
        arrayPush: primArrayPush,
        arrayPop: primArrayPop,
        arrayJoin: primArrayJoin,
        arraySlice: primArraySlice,
        arraySort: primArraySort,
        joinArray: primArrayJoin,
        sliceArray: primArraySlice,
        Map,
        mapGet,
        mapSet,
        mapDelete,
        Uint8Array: makeUint8Array,
        Uint32Array,
        Int8Array,
        Uint8ClampedArray,
        Int16Array,
        Uint16Array,
        Int32Array,
        Float32Array,
        Float64Array,
        BigInt64Array,
        BigUint64Array,
        Float16Array: typeof Float16Array === "function" ? Float16Array : undefined,
        reflectApply: vaelReflectFacade.apply,
        symbolIterator: NativeSymbolCtor.iterator,
        symbolToStringTag: NativeSymbolCtor.toStringTag,
        typedArrayPrototype: typedArrayProto,
        typedArrayLengthOf: typedArrayLength,
        typedArrayBufferOf: typedArrayBuffer,
        typedArrayByteOffsetOf: typedArrayByteOffset,
        typedArrayTagOf: typedArrayToStringTag,
        typedArraySubarrayOf: primUncurry(typedArrayProto.subarray),
        httpResponseCtor: primHttpResponseCtor,
        httpReadableStreamCtor: primHttpReadableStreamCtor,
        httpResponseStatusGet: primHttpResponseStatusGet,
        httpResponseHeadersGet: primHttpResponseHeadersGet,
        httpResponseBodyGet: primHttpResponseBodyGet,
        httpResponseArrayBuffer: primHttpResponseArrayBuffer,
        httpHeadersGet: primHttpHeadersGet,
        httpHeadersForEach: primHttpHeadersForEach,
        httpReadableStreamGetReader: primHttpReadableStreamGetReader,
        httpReaderRead: primHttpReaderRead,
        httpReaderCancel: primHttpReaderCancel,
        httpReaderReleaseLock: primHttpReaderReleaseLock,
        httpArrayBufferByteLengthGet: primHttpArrayBufferByteLengthGet,
        httpSetTimeoutFn: primHttpSetTimeoutFn,
        httpClearTimeoutFn: primHttpClearTimeoutFn,
        httpInspectSlot: vaelHttpInspectSlot,
        abortSignalSlot: vaelAbortSignalSlot,
        httpReadableStreamCancel: primHttpReadableStreamCancel,
    });
    const testIntrinsics = freeze({
        __proto__: null,
        Error: makeError,
        TypeError: makeTypeError,
        RangeError: makeRangeError,
        String,
        Promise: makePromise,
        promiseResolve: primPromiseResolve,
        Symbol: vaelSymbolFacade,
        symbolFor: vaelSymbolFacade.for,
        isInteger: primNumberIsInteger,
        arrayIsArray: primArrayIsArray,
        defineProperty,
        freeze,
        objectKeys: vaelObjectFacade.keys,
        reflectApply: primReflectApply,
        stringSlice: primStringSlice,
        stringIndexOf: primStringIndexOf,
        stringCharCodeAt: primStringCharCodeAt,
        arrayJoin: primArrayJoin,
        objectToString: primObjectToString,
        functionHasInstance: primFunctionHasInstance,
        stringToWellFormed: primStringToWellFormed,
    });
    // Brand-check primitives for messaging facades: the `aborted` getter
    // and the EventTarget add/remove methods. The AbortSignal/EventTarget
    // globals themselves are installed by bootstrap stages that run AFTER
    // this shim script is evaluated, so Rust invokes the one-shot
    // `__vaelCaptureMessagingIntrinsics` hook (registered just below,
    // deleted before it runs) immediately after those Web globals are
    // installed and STRICTLY BEFORE any user script/module — eagerly
    // latching the genuine implementations there. The lazy getters remain
    // as a fallback for realms where the hook never ran; messaging facades
    // fail closed if a capture is null and never fall back to live reads.
    let vaelAbortCtorCache;
    let vaelAbortCtorCaptured = false;
    const vaelCaptureAbortCtor = () => {
        if (!vaelAbortCtorCaptured) {
            vaelAbortCtorCaptured = true;
            vaelAbortCtorCache = typeof AbortSignal === "function" ? AbortSignal : null;
        }
        return vaelAbortCtorCache;
    };
    let vaelAbortGetCache;
    let vaelAbortGetCaptured = false;
    const vaelCaptureAbortGet = () => {
        if (!vaelAbortGetCaptured) {
            vaelAbortGetCaptured = true;
            try {
                const d = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted");
                vaelAbortGetCache = d && typeof d.get === "function" ? d.get : null;
            } catch {
                vaelAbortGetCache = null;
            }
        }
        return vaelAbortGetCache;
    };
    let vaelEventAddCache;
    let vaelEventAddCaptured = false;
    const vaelCaptureEventAdd = () => {
        if (!vaelEventAddCaptured) {
            vaelEventAddCaptured = true;
            vaelEventAddCache =
                typeof EventTarget === "function" ? EventTarget.prototype.addEventListener : null;
        }
        return vaelEventAddCache;
    };
    let vaelEventRemoveCache;
    let vaelEventRemoveCaptured = false;
    const vaelCaptureEventRemove = () => {
        if (!vaelEventRemoveCaptured) {
            vaelEventRemoveCaptured = true;
            vaelEventRemoveCache =
                typeof EventTarget === "function" ? EventTarget.prototype.removeEventListener : null;
        }
        return vaelEventRemoveCache;
    };
    // One-shot private Redis error-envelope symbol, handed over exactly
    // once at bootstrap (later calls return undefined). Never globalThis.
    const vaelRedisErrorSymbol =
        typeof vaelOps.op_vael_redis_take_error_symbol === "function"
            ? vaelOps.op_vael_redis_take_error_symbol()
            : undefined;
    const vaelEnv = freeze({
        __proto__: null,
        intrinsics: vaelIntrinsics,
        fetchInstrumentation: vaelFetchInstrumentationSlot,
        primordials: vaelPrimordials,
        testIntrinsics,
        Deno: bootDeno,
        ops: vaelOps,
        coreIsPromise,
        coreCreateTimer,
        coreCancelTimer,
        observePromise: cryptoOps.op_vael_assert_observe_promise,
        print: corePrint,
        setUnhandledRejectionHandler: coreSetUnhandledRejectionHandler,
        eventLoopHasMoreWork: coreEventLoopHasMoreWork,
        activeWorkIds: coreActiveWorkIds,
        defineProperty,
        freeze,
        makeError,
        makeRangeError,
        makeTypeError,
        makeUint8Array,
        typedArrayIndexOf,
        typedArraySet,
        typedArrayByteLength,
        typedArrayToStringTag,
        typedArrayBufferGet,
        typedArrayByteOffsetGet,
        typedArrayByteLengthGet,
        typedArrayToStringTagGet,
        uint8Set,
        makeDate,
        dateGetTime,
        bootObjectGetPrototypeOf,
        bootStringCharCodeAt,
        bootPromisePrototypeConstructorDesc,
        bootPromiseSpeciesDesc,
        bootSymbolSpecies,
        bootReflectOwnKeys,
        bootObjectKeys,
        bootObjectHasOwn,
        hasOwn: bootObjectHasOwn,
        uint8Slice,
        stringToLowerCase: lowerCase,
        os,
        mapGet,
        mapSet,
        mapDelete,
        weakMapGet,
        weakMapSet,
        weakMapHas,
        weakMapDelete,
        weakSetAdd,
        weakSetHas,
        weakSetDelete,
        promiseThen,
        unwrapUnit,
        engine,
        getBuiltIn: getBuiltInModule,
        getVaelChars: () => vaelCharsHost,
        WeakMap: makeWeakMap,
        WeakSet: makeWeakSet,
        Map,
        Set,
        Promise: makePromise,
        Error: makeError,
        TypeError: makeTypeError,
        RangeError: makeRangeError,
        Uint8Array: makeUint8Array,
        Date: makeDate,
        Array,
        Object: vaelObjectFacade,
        Math: vaelMathFacade,
        JSON: vaelJsonFacade,
        Symbol: vaelSymbolFacade,
        Reflect: vaelReflectFacade,
        FinalizationRegistry: typeof FinalizationRegistry === "function" ? FinalizationRegistry : undefined,
        functionCall: Function.prototype.call,
        registryRegister:
            typeof FinalizationRegistry === "function"
                ? Function.prototype.call.bind(FinalizationRegistry.prototype.register)
                : undefined,
        registryUnregister:
            typeof FinalizationRegistry === "function"
                ? Function.prototype.call.bind(FinalizationRegistry.prototype.unregister)
                : undefined,
        Proxy,
        RegExp,
        Number,
        String,
        BigInt: primBigInt,
        dateNow: primDateNow,
        setTimeoutFn: primHttpSetTimeoutFn,
        clearTimeoutFn: primHttpClearTimeoutFn,
        mathRandomFn: primMathRandomFn,
        promiseHooks,
        redisErrorSymbol: vaelRedisErrorSymbol,
        reflectApply: primReflectApply,
        promiseCtor: makePromise,
        setCtor: primNativeSet,
        weakMapCtor: makeWeakMap,
        objectDefineProperty: defineProperty,
        objectGetOwnPropertyDescriptor: primGetOwnPropertyDescriptorRaw,
        // Bootstrap-captured plain-object checks for the messaging
        // facades: `Object.getPrototypeOf` reads only the receiver's
        // [[Prototype]] slot (never a trap on the prototype itself),
        // and `objectProto` is the captured `Object.prototype`.
        objectCreate: vaelObjectFacade.create,
        objectGetPrototypeOf: vaelObjectFacade.getPrototypeOf,
        objectProto: vaelObjectFacade.prototype,
        reflectOwnKeys: vaelReflectFacade.ownKeys,
        promiseThenFn: primPromiseThenRaw,
        objectHasOwnFn: primObjectHasOwnPropertyRaw,
        finalizationRegistryUnregisterFn: primFinalizationUnregisterRaw,
        finalizationRegistryRegisterFn: primFinalizationRegisterRaw,
        mapForEachFn: primMapForEachRaw,
        mapSetFn: primMapSetRaw,
        mapGetFn: primMapGetRaw,
        mapDeleteFn: primMapDeleteRaw,
        mapClearFn: primMapClearRaw,
        setAddFn: primSetAddRaw,
        setDeleteFn: primSetDeleteRaw,
        setForEachFn: primSetForEachRaw,
        setClearFn: primSetClearRaw,
        setHasFn: primSetHasRaw,
        arrayPushFn: primArrayPushRaw,
        arrayShiftFn: primArrayShiftRaw,
        arrayMapFn: primArrayMapRaw,
        objectKeysFn: primObjectKeysRaw,
        objectEntriesFn: primObjectEntriesRaw,
        stringToUpperCaseFn: primStringToUpperCaseRaw,
        promiseAllSettledFn: primPromiseAllSettledRaw,
        getOwnPropertyDescriptorFn: primGetOwnPropertyDescriptorRaw,
        get abortSignalCtor() { return vaelCaptureAbortCtor(); },
        get abortSignalAbortedGet() { return vaelCaptureAbortGet(); },
        get eventTargetAddEventListener() { return vaelCaptureEventAdd(); },
        get eventTargetRemoveEventListener() { return vaelCaptureEventRemove(); },
        markExpandLimitError,
        isExpandLimitError,
        arrayIsArray: primArrayIsArray,
        numberIsSafeInteger: primNumberIsSafeInteger,
    });

    // One-shot eager-capture hook for the messaging AbortSignal/EventTarget
    // brand checks. Rust deletes this global and invokes the function
    // right after the Web-globals stages install AbortSignal/EventTarget
    // and before any user code runs, so user mutation of
    // `globalThis.AbortSignal`, `AbortSignal.prototype.aborted`, or
    // `EventTarget.prototype.addEventListener` before a later dynamic
    // `import("vael:redis")` can never be captured by messaging facades.
    // No public global is left behind.
    defineProperty(globalThis, "__vaelCaptureMessagingIntrinsics", {
        __proto__: null,
        value: () => {
            vaelCaptureAbortCtor();
            vaelCaptureAbortGet();
            vaelCaptureEventAdd();
            vaelCaptureEventRemove();
            // `vael:keepass` eagerly resolves `vael:results` `ok`/`fail`
            // at its first import so later guest poisoning cannot break
            // `try*` Result construction. Build the results module here —
            // inside this one-shot hook, which Rust invokes unconditionally
            // right after the Web globals install AbortSignal/EventTarget
            // and strictly before any user code (and before the builtin
            // registry hooks are removed) — never at top-level shim
            // evaluation. `ensureLazyGroup` destructures the messaging
            // capture getters from the intrinsics bag, so running it
            // before this hook would permanently latch those captures to
            // null (AbortSignal/EventTarget do not exist yet during shim
            // evaluation). Only when both groups are compiled in (both
            // were registered by the time this hook runs); failure is
            // ignored and lazy resolution can retry on first import.
            if (
                mapGet(lazyBuilders, "vael:results") !== undefined &&
                mapGet(lazyBuilders, "vael:keepass") !== undefined
            ) {
                try {
                    ensureLazyGroup("results");
                } catch {
                    // Lazy resolution on first `vael:keepass`/`vael:results` use retries.
                }
            }
        },
        writable: false,
        enumerable: false,
        configurable: true,
    });

    function ensureLazyGroup(group) {
        if (mapGet(builtLazyGroups, group)) {
            return;
        }
        const factory = opVaelLoadFactory(group);
        const built = factory(vaelEnv);
        if (built && typeof built === "object") {
            let modBag = built;
            if (vaelHasOwn(built, "modules") && built.modules && typeof built.modules === "object") {
                modBag = built.modules;
                if (
                    typeof built.ensureHandler === "function" &&
                    !testOverridden &&
                    mapGet(lazyBuilders, "vael:test") !== undefined &&
                    mapGet(modules, "vael:test") === null
                ) {
                    testEnsureHandler = built.ensureHandler;
                }
            }
            const keys = vaelObjectKeys(modBag);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                if (
                    mapGet(lazyMemberGroups, k) === group &&
                    mapGet(lazyBuilders, k) !== undefined &&
                    mapGet(modules, k) === null
                ) {
                    mapSet(modules, k, modBag[k]);
                    mapDelete(lazyBuilders, k);
                    mapDelete(lazyMemberGroups, k);
                }
            }
        }
        mapSet(builtLazyGroups, group, true);
    }

    function registerLazy(group, specifiers) {
        const run = () => ensureLazyGroup(group);
        for (let i = 0; i < specifiers.length; i++) {
            const spec = specifiers[i];
            mapSet(lazyBuilders, spec, run);
            mapSet(lazyMemberGroups, spec, group);
        }
    }

    registerLazy("assert", ["vael:assert"]);
    registerLazy("path", ["vael:path"]);
    registerLazy("test", ["vael:test"]);
    registerLazy("fs_acl", ["vael:fs/acl"]);
    if (typeof registerEnabledLazyGroups === "function") {
        registerEnabledLazyGroups(registerLazy);
    }

    // One canonical specifier per built-in, in the registry's insertion
    // order. Building this from `modules` keeps the public list aligned with
    // what `getBuiltInModule` and the loader actually implement, including the
    // `vael:uuid/v4` and `vael:uuid/v7` subpaths.
    let builtInModuleList = [];
    const rebuildBuiltInList = () => {
        const list = [];
        mapForEachEntry(modules, (_module, specifier) => {
            list.push(specifier);
        });
        builtInModuleList = freeze(list);
    };
    rebuildBuiltInList();

    let testOverridden = false;
    const nodeEntry = {};
    let getNodeBuiltin;

    /**
     * Return a built-in module by its canonical `vael:` or `node:` specifier, or
     * `undefined` when the specifier is not implemented. The same module
     * object is returned for every lookup. A bare registry name such as
     * `"age"` is not a key and returns `undefined`.
     *
     * @throws {TypeError} when the name is not a string.
     */
    function getBuiltInModule(name) {
        if (typeof name !== "string") {
            throw new makeTypeError("module name must be a string");
        }
        const existing = mapGet(modules, name);
        if (existing === nodeEntry) return getNodeBuiltin(name);
        if (existing === undefined) {
            return undefined;
        }
        if (existing === null) {
            const builder = mapGet(lazyBuilders, name);
            if (builder === undefined) {
                return undefined;
            }
            builder();
        }
        if (name === "vael:test" && !testOverridden && testEnsureHandler !== null) {
            testEnsureHandler();
        }
        return mapGet(modules, name);
    }

    /**
     * Return every implemented built-in module specifier as one frozen array.
     *
     * Entries are in registration order and never include bare names.
     * The same frozen array is returned for every call after bootstrap.
     */
    function getBuiltInModulesList() {
        return builtInModuleList;
    }

    defineProperty(globalThis, "__vaelRegisterNodeBuiltIns", {
        value(specifiers, lookup) {
            getNodeBuiltin = lookup;
            for (let i = 0; i < specifiers.length; i++) mapSet(modules, specifiers[i], nodeEntry);
            rebuildBuiltInList();
        },
        configurable: true,
    });

    // One-shot host-module registration hook consumed and deleted by Rust
    // during `Runtime::assemble` before user code runs.
    defineProperty(globalThis, "__vaelRegisterHostModule", {
        value(specifier, namespace) {
            if (specifier === "vael:test") {
                testOverridden = true;
                testEnsureHandler = null;
            }
            mapDelete(lazyBuilders, specifier);
            mapDelete(lazyMemberGroups, specifier);
            mapSet(modules, specifier, freeze({ ...namespace }));
            rebuildBuiltInList();
        },
        writable: false,
        enumerable: false,
        configurable: true,
    });
    defineProperty(globalThis, "__vaelDisableBuiltIn", {
        value(specifier) {
            mapDelete(lazyBuilders, specifier);
            mapDelete(lazyMemberGroups, specifier);
            if (mapDelete(modules, specifier)) {
                rebuildBuiltInList();
            }
        },
        writable: false,
        enumerable: false,
        configurable: true,
    });

    // Frozen `Vael.permissions` facade. Descriptor validation and every
    // engine decision happen in the Rust host ops; this layer only turns
    // their JSON envelopes into deeply frozen snapshots and coded throws,
    // using bootstrap-captured intrinsics. Guest runtimes start locked, so
    // `on`/`once` always refuse with `VAEL_PERMISSIONS_LOCKED`.
    function makePermissionError(kind, code, message) {
        const error = kind === "TypeError" ? new makeTypeError(message) : new makeError(message);
        defineProperty(error, "code", {
            value: code,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        return error;
    }
    function permissionCall(action, descriptor) {
        const envelope = vaelJsonFacade.parse(opVaelPermissionsCall(descriptor, action));
        if (!envelope.ok) {
            throw makePermissionError(envelope.kind, envelope.code, envelope.message);
        }
        // Rebuild the snapshot with null prototypes (JSON.parse results
        // carry Object.prototype), matching the Lite surface exactly.
        const rawStatus = envelope.status;
        const rawDescriptor = rawStatus.descriptor;
        const descriptorOut = objectCreate(null);
        descriptorOut.domain = rawDescriptor.domain;
        if (rawDescriptor.verb !== undefined) descriptorOut.verb = rawDescriptor.verb;
        if (rawDescriptor.target !== undefined) descriptorOut.target = rawDescriptor.target;
        const status = objectCreate(null);
        status.descriptor = descriptorOut;
        status.state = rawStatus.state;
        status.locked = rawStatus.locked;
        status.sealed = rawStatus.sealed;
        status.revision = rawStatus.revision;
        freeze(descriptorOut);
        return freeze(status);
    }
    function permissionsQuerySync(descriptor) {
        return permissionCall(0, descriptor);
    }
    function permissionsRevokeSync(descriptor) {
        return permissionCall(1, descriptor);
    }
    function permissionsQuery(descriptor) {
        return new makePromise((resolve, reject) => {
            try {
                resolve(permissionsQuerySync(descriptor));
            } catch (error) {
                reject(error);
            }
        });
    }
    function permissionsRevoke(descriptor) {
        // Revocation applies synchronously before the promise settles.
        let status;
        try {
            status = permissionsRevokeSync(descriptor);
        } catch (error) {
            return new makePromise((_resolve, reject) => {
                reject(error);
            });
        }
        return new makePromise((resolve) => {
            resolve(status);
        });
    }
    function permissionsLockedThrow() {
        throw makePermissionError(
            "Error",
            "VAEL_PERMISSIONS_LOCKED",
            "permission listeners are locked",
        );
    }
    const vaelPermissions = freeze({
        __proto__: null,
        query: permissionsQuery,
        querySync: permissionsQuerySync,
        status: permissionsQuerySync,
        revoke: permissionsRevoke,
        revokeSync: permissionsRevokeSync,
        on: permissionsLockedThrow,
        once: permissionsLockedThrow,
        lock() {
            opVaelPermissionsLock();
        },
        seal() {
            opVaelPermissionsSeal();
        },
        isLocked() {
            return opVaelPermissionsIsLocked() === "true";
        },
        isSealed() {
            return opVaelPermissionsIsSealed() === "true";
        },
    });

    Object.defineProperty(globalThis, "Vael", {
        value: Object.freeze({ engine, getBuiltInModule, getBuiltInModulesList, permissions: vaelPermissions }),
        writable: false,
        enumerable: false,
        configurable: false,
    });
})();
