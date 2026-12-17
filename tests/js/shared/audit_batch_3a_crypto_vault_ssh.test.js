import { test } from "vael:test";
import {
  createEncryptor,
  createHash,
  createHmac,
  decrypt,
  encrypt,
  generateEnvelopeKey,
  hmacVerify,
  randomInt,
  scrypt,
  scryptAsync,
  timingSafeEqual,
} from "vael:crypto";

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

test("encrypt rejects SharedArrayBuffer views", () => {
  const key = generateEnvelopeKey();
  const shared = new Uint8Array(new SharedArrayBuffer(4));
  shared.set([1, 2, 3, 4]);
  try {
    encrypt(key, shared);
    throw new Error("shared encrypt accepted");
  } catch (error) {
    assert(error.code === "VAEL_CRYPTO_SHARED", "shared encrypt code");
  }
});

test("envelope roundtrip still authenticates a private buffer", () => {
  const key = generateEnvelopeKey();
  const plain = new Uint8Array([9, 8, 7, 6]);
  const out = decrypt(key, encrypt(key, plain));
  assert(out.length === 4 && out[0] === 9 && out[3] === 6, "roundtrip");
});

test("createHmac accepts sha1 and rejects a shared key", () => {
  const mac = createHmac("sha1", "key");
  mac.update("data");
  const digest = mac.digest("hex");
  assert(typeof digest === "string" && digest.length === 40, "sha1 hmac");
  const shared = new Uint8Array(new SharedArrayBuffer(3));
  try {
    createHmac("sha256", shared);
    throw new Error("shared hmac key accepted");
  } catch (error) {
    assert(error.code === "VAEL_CRYPTO_SHARED", "shared hmac code");
  }
});

test("createHash rejects a shared update", () => {
  const hash = createHash("sha256");
  const shared = new Uint8Array(new SharedArrayBuffer(2));
  try {
    hash.update(shared);
    throw new Error("shared hash update accepted");
  } catch (error) {
    assert(error.code === "VAEL_CRYPTO_SHARED", "shared hash code");
  } finally {
    hash.close();
  }
});

test("timingSafeEqual, randomInt, hmacVerify, and scrypt are exported", () => {
  assert(timingSafeEqual(new Uint8Array([1, 2]), new Uint8Array([1, 2])) === true, "equal");
  assert(timingSafeEqual(new Uint8Array([1]), new Uint8Array([2])) === false, "unequal");
  const n = randomInt(1, 4);
  assert(n >= 1 && n < 4, "randomInt range");
  assert(hmacVerify("sha256", "k", "d", new Uint8Array(32)) === false, "hmacVerify");
  const key = scrypt("password", "salt", 16, { N: 2, r: 1, p: 1 });
  assert(key.byteLength === 16, "scrypt length");
});

test("Cipher.update returns this", () => {
  const key = new Uint8Array(32);
  const iv = new Uint8Array(16);
  const cipher = createEncryptor("aes-256-cbc", key, iv);
  try {
    assert(cipher.update(new Uint8Array([1, 2, 3])) === cipher, "update returns this");
  } finally {
    cipher.close();
  }
});

test("hostKey string that is not a public key is rejected before dial", async () => {
  const ssh = await import("vael:ssh");
  try {
    ssh.connectSync({
      host: "127.0.0.1",
      port: 1,
      username: "fixture",
      password: "fixture",
      hostKey: "not-a-key",
    });
    throw new Error("bad hostKey string accepted");
  } catch (error) {
    assert(error.name === "SshError", "hostKey string error type");
    assert(
      error.code === "VAEL_SSH_ARGUMENT" || error.code === "VAEL_SSH_HOST_KEY",
      "hostKey string code",
    );
  }
});

test("scrypt rejects re-prototyped array and string iterators", async () => {
  const call = Function.prototype.call;
  const arrayNext = call.bind(Object.getPrototypeOf([][Symbol.iterator]()).next);
  const stringNext = call.bind(Object.getPrototypeOf(""[Symbol.iterator]()).next);
  const regexpNext = call.bind(Object.getPrototypeOf("".matchAll(/a/g)).next);

  async function rejectIterator(exotic) {
    try {
      scrypt("password", "salt", 16, exotic);
      throw new Error("re-prototyped iterator accepted as scrypt options");
    } catch (error) {
      assert(
        error.name === "TypeError" || error.code === "VAEL_CRYPTO_TYPE",
        "re-prototyped iterator type",
      );
    }
    try {
      await scryptAsync("password", "salt", 16, exotic);
      throw new Error("re-prototyped iterator accepted as scryptAsync options");
    } catch (error) {
      assert(
        error.name === "TypeError" || error.code === "VAEL_CRYPTO_TYPE",
        "re-prototyped iterator async type",
      );
    }
  }

  for (const proto of [Object.prototype, null]) {
    await rejectIterator(Object.setPrototypeOf([][Symbol.iterator](), proto));
    await rejectIterator(Object.setPrototypeOf(""[Symbol.iterator](), proto));
    await rejectIterator(Object.setPrototypeOf("".matchAll(/a/g), proto));

    // `next` on an array iterator reads `length` on the iterated object.
    // Rejection must not run that getter or consume the first value.
    const lengthGets = { n: 0 };
    const arrayBacking = {
      0: "a",
      1: "b",
      get length() {
        lengthGets.n += 1;
        return 2;
      },
    };
    const arrayIter = Object.setPrototypeOf(
      Array.prototype[Symbol.iterator].call(arrayBacking),
      proto,
    );
    const lengthBefore = lengthGets.n;
    await rejectIterator(arrayIter);
    assert(lengthGets.n === lengthBefore, "array length getter not invoked");
    const arrayFirst = arrayNext(arrayIter);
    assert(arrayFirst.done === false && arrayFirst.value === "a", "array iterator not advanced");
    assert(lengthGets.n === lengthBefore + 1, "array length getter is observable");

    // String `length` and indices are non-configurable, so a string iterator
    // cannot host a length getter. `next` would still consume the first
    // character; rejection must leave that character in place.
    const stringIter = Object.setPrototypeOf(new String("ab")[Symbol.iterator](), proto);
    await rejectIterator(stringIter);
    const stringFirst = stringNext(stringIter);
    assert(
      stringFirst.done === false && stringFirst.value === "a",
      "string iterator not advanced",
    );

    const execCalls = { n: 0 };
    class SpyRegExp extends RegExp {
      exec(string) {
        execCalls.n += 1;
        return super.exec(string);
      }
    }
    const regexpIter = Object.setPrototypeOf("ab".matchAll(new SpyRegExp("a", "g")), proto);
    const execBefore = execCalls.n;
    await rejectIterator(regexpIter);
    assert(execCalls.n === execBefore, "regexp exec not invoked");
    const regexpFirst = regexpNext(regexpIter);
    assert(
      regexpFirst.done === false && regexpFirst.value[0] === "a",
      "regexp iterator not advanced",
    );
    assert(execCalls.n === execBefore + 1, "regexp exec is observable");
  }

  const nullProto = Object.create(null);
  nullProto.N = 2;
  nullProto.r = 1;
  nullProto.p = 1;
  const plain = scrypt("password", "salt", 16, nullProto);
  assert(plain.byteLength === 16, "null-prototype options stay plain");
});

test("scrypt rejects a WeakMap re-prototyped onto Object.prototype", () => {
  const exotic = new WeakMap();
  Object.setPrototypeOf(exotic, Object.prototype);
  try {
    scrypt("password", "salt", 16, exotic);
    throw new Error("re-prototyped WeakMap accepted as scrypt options");
  } catch (error) {
    assert(
      error.name === "TypeError" || error.code === "VAEL_CRYPTO_TYPE",
      "re-prototyped WeakMap type",
    );
  }
});

test("scrypt rejects an unknown option even when its value is undefined", () => {
  const crypto = globalThis.crypto ?? null;
  void crypto;
  try {
    scrypt("password", "salt", 16, { bogus: undefined, N: 2, r: 1, p: 1 });
    throw new Error("unknown scrypt option accepted");
  } catch (error) {
    assert(error.name === "TypeError" || error.code === "VAEL_CRYPTO_TYPE", "unknown option type");
  }
});

test("empty resizable view at offset 0 is accepted and a shrunk view is rejected", () => {
  const key = generateEnvelopeKey();
  const buffer = new ArrayBuffer(4, { maxByteLength: 8 });
  const empty = new Uint8Array(buffer, 0, 0);
  const out = decrypt(key, encrypt(key, empty));
  assert(out.length === 0, "empty resizable view");
  const fixed = new Uint8Array(buffer, 2, 2);
  buffer.resize(0);
  try {
    encrypt(key, fixed);
    throw new Error("out-of-bounds resizable view accepted");
  } catch (error) {
    assert(
      error.code === "VAEL_CRYPTO_DETACHED" || error.name === "TypeError",
      "shrunk view rejected",
    );
  }
});

test("hostKey rejects a line break before decode", async () => {
  const ssh = await import("vael:ssh");
  try {
    ssh.connectSync({
      host: "127.0.0.1",
      port: 1,
      username: "fixture",
      password: "fixture",
      hostKey: "ssh-ed25519 AAAA\nAAAA",
    });
    throw new Error("multiline hostKey accepted");
  } catch (error) {
    assert(error.name === "SshError", "multiline hostKey type");
  }
});

test("KeePass Database supports using disposal", async () => {
  const { create } = await import("vael:keepass");
  let db;
  {
    using inner = create();
    db = inner;
    assert(typeof inner[Symbol.dispose] === "function", "dispose method");
    assert(inner.closed === false, "open before dispose");
  }
  assert(db.closed === true, "using calls close");
});
