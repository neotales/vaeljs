// The `crypto` built-in module as seen by
// `import ... from "vael:crypto"`.
//
// The implementations live in `vael.js`, which the runtime evaluates once per
// realm, and call private host ops registered by `vaeljs-core/src/crypto.rs`,
// `vaeljs-core/src/crypto_cipher.rs`, `vaeljs-core/src/crypto_hash.rs`, and
// `vaeljs-core/src/crypto_shamir.rs`. This file only re-exports them, so every
// named export is the same function
// object as the matching property of `Vael.getBuiltInModule("vael:crypto")`. Nothing
// here reaches the private module registry: it reads the public module object
// and binds its properties.
//
// The exported list must match the properties of the `crypto` object in
// `vael.js`. `vaeljs-core/tests/crypto.rs` and
// `vaeljs-core/tests/crypto_hash.rs` assert that the two lists are identical and
// that each export is identity-equal to the registry property.
//
// This is the synchronous envelope-and-randomness slice, bounded stateful
// AES-256-CBC/AES-256-GCM ciphers, SHA-2 hashing, HMAC, PBKDF2, bcrypt, and
// GF(256) Shamir secret sharing. `shamirSplit`/`shamirCombine` are synchronous;
// `shamirSplitAsync`/`shamirCombineAsync` return a Promise resolved by the
// bounded worker pool. Shares are not authenticated.
// `createEncryptor`/`createDecryptor` are stateful and synchronous: `update`
// buffers and `final` performs the operation. They are Node-inspired, not Node
// compatible, and have no Promise form. Incremental `createHash`/`createHmac`,
// `pbkdf2`, `bcryptHash`, and `bcryptVerify` are synchronous; `hashAsync`,
// `hmacAsync`, `pbkdf2Async`, `bcryptHashAsync`, and `bcryptVerifyAsync` return
// a Promise resolved by a bounded worker pool. WebCrypto's `subtle`, other
// KDFs, and PLAB-compatible surfaces are separate, additive work; they are not
// exported here and must not be inferred from this list.
//
// The module namespace object is immutable by the language, and the module
// object behind it is frozen, so neither path can replace a function. Adding a
// property to an exported function object is visible through both paths
// because they share the same function.
const crypto = Vael.getBuiltInModule("vael:crypto");

export const bcryptHash = crypto.bcryptHash;
export const bcryptHashAsync = crypto.bcryptHashAsync;
export const bcryptVerify = crypto.bcryptVerify;
export const bcryptVerifyAsync = crypto.bcryptVerifyAsync;
export const blake2b = crypto.blake2b;
export const blake2s = crypto.blake2s;
export const blake3 = crypto.blake3;
export const blake3DeriveKey = crypto.blake3DeriveKey;
export const blake3Keyed = crypto.blake3Keyed;
export const createDecryptor = crypto.createDecryptor;
export const createEncryptor = crypto.createEncryptor;
export const createHash = crypto.createHash;
export const createHmac = crypto.createHmac;
export const decrypt = crypto.decrypt;
export const encrypt = crypto.encrypt;
export const generateEnvelopeKey = crypto.generateEnvelopeKey;
export const hashAsync = crypto.hashAsync;
export const hmacAsync = crypto.hmacAsync;
export const hmacVerify = crypto.hmacVerify;
export const hmacVerifyAsync = crypto.hmacVerifyAsync;
export const pbkdf2 = crypto.pbkdf2;
export const pbkdf2Async = crypto.pbkdf2Async;
export const randomBytes = crypto.randomBytes;
export const randomInt = crypto.randomInt;
export const scrypt = crypto.scrypt;
export const scryptAsync = crypto.scryptAsync;
export const shamirCombine = crypto.shamirCombine;
export const shamirCombineAsync = crypto.shamirCombineAsync;
export const shamirSplit = crypto.shamirSplit;
export const shamirSplitAsync = crypto.shamirSplitAsync;
export const timingSafeEqual = crypto.timingSafeEqual;

