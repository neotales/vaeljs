import test from "vael:test";
import * as fs from "vael:fs";
import { platform } from "vael:os";
import {
  Database,
  KeePassError,
  create,
  open,
  openFileSync,
  openSync,
} from "vael:keepass";
import { Fail, Ok, isFail, isOk, isResult } from "vael:results";

const sep = platform === "windows" ? "\\" : "/";
function join(dir, name) {
  return `${dir}${sep}${name}`;
}
async function withTempDir(fn) {
  const dir = fs.mkdtempSync();
  try {
    return await fn(dir);
  } finally {
    try {
      fs.rmSync(dir, { recursive: true });
    } catch {
      // Best-effort cleanup of the OS temp directory.
    }
  }
}
function assert(condition, message) {
  if (!condition) throw new Error(message);
}
function assertCode(error, code, message) {
  assert(
    error instanceof KeePassError && error.code === code,
    `${message}: expected KeePassError ${code}, got ${error && error.code} ${error && error.message}`,
  );
}
function assertResultOk(result, message) {
  assert(isResult(result), `${message}: not a genuine Result`);
  assert(isOk(result), `${message}: expected Ok`);
  assert(result instanceof Ok, `${message}: not an Ok instance`);
  assert(result.ok === true && result.failed === false, `${message}: ok/failed flags`);
  assert(!("then" in result) || result.then === undefined, `${message}: then must be absent`);
  assert(result.then === undefined, `${message}: then must read undefined`);
}
function assertResultFail(result, code, message) {
  assert(isResult(result), `${message}: not a genuine Result`);
  assert(isFail(result), `${message}: expected Fail`);
  assert(result instanceof Fail, `${message}: not a Fail instance`);
  assert(result.ok === false && result.failed === true, `${message}: ok/failed flags`);
  assert(result.then === undefined, `${message}: then must read undefined`);
  assertCode(result.error, code, message);
}
function seedBytes(password, title) {
  const db = create({ name: "seed" });
  db.createEntry(db.rootGroup().uuid, { title, password: "entry-pw" });
  const bytes = db.toBytesSync({ password });
  db.close();
  return bytes;
}

test("new Database() and new Database(createOptions) are immediately open", () => {
  const empty = new Database();
  assert(empty.opened === true && empty.closed === false, "empty opened");
  assert(empty.meta().name === "", "empty name");
  empty.close();
  const named = new Database({ name: "vault" });
  assert(named.opened === true && named.meta().name === "vault", "named opened");
  named.close();
  assert(named.closed === true && named.opened === false, "closed after close");
});

test("pending bytes handle rejects vault methods until opened", async () => {
  const bytes = seedBytes("pw-pending", "mail");
  const db = new Database(bytes, { password: "pw-pending" });
  assert(db.opened === false && db.closed === false, "pending state");
  for (const [label, fn] of [
    ["meta", () => db.meta()],
    ["listEntries", () => db.listEntries()],
    ["createEntry", () => db.createEntry(db.rootGroup().uuid, { title: "x" })],
  ]) {
    let error;
    try {
      fn();
    } catch (err) {
      error = err;
    }
    assertCode(error, "VAEL_KEEPASS_INVALID", label);
    assert(error.message === "KDBX database is not open; call open() or openSync() first", `${label} message`);
  }
  let saveError;
  try {
    db.saveSync();
  } catch (err) {
    saveError = err;
  }
  assertCode(saveError, "VAEL_KEEPASS_INVALID", "saveSync pending");
  let bytesError;
  try {
    await db.toBytes();
  } catch (err) {
    bytesError = err;
  }
  assertCode(bytesError, "VAEL_KEEPASS_INVALID", "toBytes pending");
  db.openSync();
  assert(db.opened === true, "opened after openSync");
  let again;
  try {
    db.openSync();
  } catch (err) {
    again = err;
  }
  assertCode(again, "VAEL_KEEPASS_INVALID", "second openSync");
  assert(db.findEntryByPath("mail") !== null, "entry readable after open");
  db.close();
});

test("tryOpen/tryOpenSync return genuine Results for wrong password and bad file", async () => {
  const bytes = seedBytes("right-pw", "mail");
  const db = new Database(bytes, { password: "wrong-pw" });
  const syncFail = db.tryOpenSync();
  assertResultFail(syncFail, "VAEL_KEEPASS_AUTH", "tryOpenSync wrong password");
  assert(db.opened === false && db.closed === false, "still pending after Fail");
  const asyncFail = await db.tryOpen();
  assertResultFail(asyncFail, "VAEL_KEEPASS_AUTH", "tryOpen wrong password");
  let thrown;
  try {
    db.openSync();
  } catch (err) {
    thrown = err;
  }
  assertCode(thrown, "VAEL_KEEPASS_AUTH", "openSync wrong password");
  db.close();
  const closedFail = db.tryOpenSync();
  assertResultFail(closedFail, "VAEL_KEEPASS_CLOSED", "tryOpenSync closed");

  const good = new Database(bytes, { password: "right-pw" });
  assertResultOk(good.tryOpenSync(), "tryOpenSync success");
  assert(good.opened === true, "good opened");
  good.close();
  const goodAsync = new Database(bytes, { password: "right-pw" });
  assertResultOk(await goodAsync.tryOpen(), "tryOpen success");
  goodAsync.close();

  const missing = new Database("/nonexistent-dir-keepass/vault.kdbx", { password: "pw" });
  const missingFail = await missing.tryOpen();
  assert(missingFail.failed === true, "missing file fails");
  assert(
    missingFail.error.code === "VAEL_KEEPASS_IO" || missingFail.error.code === "VAEL_KEEPASS_INVALID",
    `missing file code, got ${missingFail.error.code}`,
  );
  missing.close();
});

test("pending file handle opens and zero-arg save roundtrips via retained credentials", async () => {
  await withTempDir(async (dir) => {
    const vault = join(dir, "vault.kdbx");
    const created = new Database();
    created.saveAsSync(vault, { password: "pw-file" });
    created.close();
    const db = new Database(vault, { password: "pw-file" });
    assert(db.opened === false, "file pending");
    await db.open();
    db.createEntry(db.rootGroup().uuid, { title: "roundtrip-entry" });
    await db.save();
    db.close();
    const reopened = openFileSync(vault, { password: "pw-file" });
    assert(reopened.findEntryByPath("roundtrip-entry") !== null, "zero-arg save persisted");
    reopened.createEntry(reopened.rootGroup().uuid, { title: "second-entry" });
    reopened.saveSync();
    reopened.close();
    const again = new Database(vault, { password: "pw-file" });
    again.openSync();
    assert(again.findEntryByPath("second-entry") !== null, "openFileSync retained save persisted");
    const tryResult = again.trySaveSync();
    assertResultOk(tryResult, "trySaveSync retained");
    again.close();
  });
});

test("saveAs rebinds the bound path for subsequent zero-arg save", async () => {
  await withTempDir(async (dir) => {
    const first = join(dir, "first.kdbx");
    const second = join(dir, "second.kdbx");
    const db = new Database();
    await db.saveAs(first, { password: "pw-bind" });
    db.createEntry(db.rootGroup().uuid, { title: "in-first" });
    await db.save();
    await db.saveAs(second);
    db.createEntry(db.rootGroup().uuid, { title: "in-second" });
    const tryResult = db.trySaveSync();
    assertResultOk(tryResult, "trySaveSync after rebind");
    db.close();
    const firstDb = new Database(first, { password: "pw-bind" });
    firstDb.openSync();
    assert(firstDb.findEntryByPath("in-first") !== null, "first path has first entry");
    assert(firstDb.findEntryByPath("in-second") === null, "first path must not gain second entry");
    firstDb.close();
    const secondDb = new Database(second, { password: "pw-bind" });
    secondDb.openSync();
    assert(secondDb.findEntryByPath("in-second") !== null, "second path has second entry");
    secondDb.close();
  });
});

test("unbound databases require saveAs or toBytes, and trySave fails cleanly", async () => {
  const db = new Database();
  let error;
  try {
    db.saveSync();
  } catch (err) {
    error = err;
  }
  assertCode(error, "VAEL_KEEPASS_INVALID", "unbound saveSync");
  assert(
    error.message === "database has no bound file path; use saveAs() or toBytes()",
    "unbound message",
  );
  assertResultFail(db.trySaveSync(), "VAEL_KEEPASS_INVALID", "trySaveSync unbound");
  assertResultFail(await db.trySave(), "VAEL_KEEPASS_INVALID", "trySave unbound");
  let noCreds;
  try {
    db.toBytesSync();
  } catch (err) {
    noCreds = err;
  }
  assertCode(noCreds, "VAEL_KEEPASS_INVALID", "toBytesSync without credentials");
  assertResultFail(db.tryToBytesSync(), "VAEL_KEEPASS_INVALID", "tryToBytesSync without credentials");
  assertResultFail(await db.tryToBytes(), "VAEL_KEEPASS_INVALID", "tryToBytes without credentials");
  const bytes = db.toBytesSync({ password: "pw-unbound" });
  assert(bytes.length > 0, "explicit toBytesSync");
  const retained = await db.toBytes();
  assert(retained.length > 0, "explicit credentials became retained");
  assertResultOk(db.tryToBytesSync(), "tryToBytesSync retained");
  db.close();
});

test("toBytes/tryToBytes async and sync, plus explicit credential replacement", async () => {
  const bytes = seedBytes("old-pw", "mail");
  const db = openSync(bytes, { password: "old-pw" });
  const asyncBytes = await db.toBytes();
  assert(asyncBytes instanceof Uint8Array && asyncBytes.length > 0, "retained async toBytes");
  const tryAsync = await db.tryToBytes();
  assertResultOk(tryAsync, "tryToBytes retained");
  assert(tryAsync.value instanceof Uint8Array, "tryToBytes value bytes");
  const changed = db.toBytesSync({ password: "new-pw" });
  const reopened = openSync(changed, { password: "new-pw" });
  reopened.close();
  // The explicit password became the retained one after the successful save.
  const retainedBytes = db.toBytesSync();
  const reopened2 = openSync(retainedBytes, { password: "new-pw" });
  reopened2.close();
  db.close();
  const asyncOpened = await open(bytes, { password: "old-pw" });
  assert((await asyncOpened.toBytes()).length > 0, "open() retains credentials");
  asyncOpened.close();
});

test("explicit bad credentials are TypeErrors even in try* forms", async () => {
  const db = new Database();
  let syncError;
  try {
    db.tryToBytesSync({ password: 123 });
  } catch (err) {
    syncError = err;
  }
  assert(syncError instanceof TypeError, "tryToBytesSync TypeError");
  let asyncError;
  try {
    await db.tryToBytes({ unknown: true });
  } catch (err) {
    asyncError = err;
  }
  assert(asyncError instanceof TypeError, "tryToBytes TypeError");
  db.close();
});

test("using, await using, Symbol.dispose and Symbol.asyncDispose close and wipe", async () => {
  const bytes = seedBytes("pw-dispose", "mail");
  let pendingRef;
  {
    using db = new Database(bytes, { password: "pw-dispose" });
    pendingRef = db;
    assert(db.opened === false && db.closed === false, "using pending");
  }
  assert(pendingRef.closed === true && pendingRef.opened === false, "using closed pending");
  assertResultFail(pendingRef.tryOpenSync(), "VAEL_KEEPASS_CLOSED", "disposed pending cannot open");
  let openedRef;
  {
    await using db = new Database(bytes, { password: "pw-dispose" });
    openedRef = db;
    await db.open();
    assert(db.opened === true, "await using opened");
  }
  assert(openedRef.closed === true && openedRef.opened === false, "await using closed opened");
  const manual = new Database(bytes, { password: "pw-dispose" });
  manual.openSync();
  const disposePromise = manual[Symbol.asyncDispose]();
  assert(typeof disposePromise.then === "function", "asyncDispose returns a promise");
  const settled = await disposePromise;
  assert(settled === undefined, "asyncDispose resolves undefined");
  assert(manual.closed === true, "asyncDispose closed");
  const syncDisposed = new Database();
  syncDisposed[Symbol.dispose]();
  assert(syncDisposed.closed === true, "Symbol.dispose closed");
});

test("no credential leakage on introspection and error messages", () => {
  const canary = "canary-secret-never-leak";
  const bytes = seedBytes(canary, "mail");
  const db = new Database(bytes, { password: canary });
  const surfaces = [
    JSON.stringify(db),
    String(db),
    Object.keys(db).join(","),
    Object.getOwnPropertyNames(db).join(","),
    Object.getOwnPropertySymbols(db).map(String).join(","),
  ];
  for (const surface of surfaces) {
    assert(!surface.includes(canary), "introspection leaked the password");
  }
  assert(Object.keys(db).length === 0, "no enumerable own keys");
  assert(Object.getOwnPropertyNames(db).length === 0, "no own property names");
  let error;
  try {
    const wrong = new Database(bytes, { password: "wrong-canary" });
    try {
      wrong.openSync();
    } catch (err) {
      error = err;
    }
    wrong.close();
  } catch {
    // openSync error captured above
  }
  assert(error && !String(error.message).includes("wrong-canary"), "error leaked credentials");
  assert(error && !String(error.message).includes(canary), "error leaked the real password");
  db.close();
});

test("prototype poisoning of then, password, and Promise species does not hijack results", async () => {
  const bytes = seedBytes("pw-poison", "mail");
  const db = new Database(bytes, { password: "pw-poison" });
  let poisoned = false;
  const originalThen = Object.prototype.then;
  const originalSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
  try {
    Object.prototype.then = function poisonedThen() {
      poisoned = true;
      throw new Error("poisoned then called");
    };
    Object.prototype.password = "poisoned-password";
    Object.defineProperty(Promise, Symbol.species, {
      configurable: true,
      get() {
        poisoned = true;
        return class EvilPromise extends Promise {};
      },
    });
    await db.open();
    assert(db.opened === true, "open succeeded under species poisoning");
    const syncBytes = db.toBytesSync();
    assert(syncBytes instanceof Uint8Array, "sync bytes under poisoning");
    const awaitedSync = await syncBytes;
    assert(awaitedSync === syncBytes, "awaited guarded bytes identity");
    const asyncBytes = await db.toBytes();
    assert(asyncBytes instanceof Uint8Array, "async bytes under poisoning");
    const tryResult = db.tryToBytesSync();
    assertResultOk(tryResult, "tryToBytesSync under poisoning");
    assert(tryResult.value instanceof Uint8Array, "try value bytes under poisoning");
    assert(!poisoned, "poisoned intrinsics were consulted");
  } finally {
    if (originalThen === undefined) {
      delete Object.prototype.then;
    } else {
      Object.prototype.then = originalThen;
    }
    delete Object.prototype.password;
    Object.defineProperty(Promise, Symbol.species, originalSpecies);
    db.close();
  }
});

test("trySaveAs and trySaveAsSync report IO failures as Fail, not throws", async () => {
  const db = new Database();
  const syncFail = db.trySaveAsSync(
    join("/nonexistent-dir-keepass/sub", "vault.kdbx"),
    { password: "pw-io" },
  );
  assert(syncFail.failed === true, "trySaveAsSync IO fail");
  assert(syncFail.error instanceof KeePassError, "trySaveAsSync error type");
  const asyncFail = await db.trySaveAs(
    join("/nonexistent-dir-keepass/sub", "vault.kdbx"),
    { password: "pw-io" },
  );
  assert(asyncFail.failed === true, "trySaveAs IO fail");
  db.close();
});

test("Object.prototype envelope field poisoning cannot forge errors or values", async () => {
  const bytes = seedBytes("pw-env", "mail");
  const hasOwn = Object.prototype.hasOwnProperty;
  try {
    Object.prototype.name = "TypeError";
    Object.prototype.value = "poisoned-value";
    Object.prototype.limit = { parameter: "argon2Memory", actual: 1, maximum: 2 };
    Object.prototype.reason = "poisoned-reason";
    Object.prototype.code = "VAEL_KEEPASS_AUTH";
    const wrong = new Database(bytes, { password: "wrong-env" });
    assert(wrong.opened === false, "pending opened must ignore poisoned value");
    const fail = wrong.tryOpenSync();
    assertResultFail(fail, "VAEL_KEEPASS_AUTH", "tryOpenSync under envelope poisoning");
    assert(!hasOwn.call(fail.error, "limit"), "limit must not be forged from Object.prototype");
    assert(!hasOwn.call(fail.error, "reason"), "reason must not be forged from Object.prototype");
    assert(fail.error.name === "KeePassError", "error name must ignore poisoned TypeError name");
    let thrown;
    try {
      wrong.openSync();
    } catch (err) {
      thrown = err;
    }
    assertCode(thrown, "VAEL_KEEPASS_AUTH", "openSync under envelope poisoning");
    assert(!(thrown instanceof TypeError), "poisoned name must not turn the error into a TypeError");
    wrong.close();
    const db = new Database(bytes, { password: "pw-env" });
    db.openSync();
    assert(db.opened === true, "opened true under poisoning");
    const syncBytes = db.toBytesSync();
    assert(syncBytes instanceof Uint8Array && syncBytes.length > 0, "sync bytes under poisoning");
    const reopened = openSync(syncBytes, { password: "pw-env" });
    assert(reopened.findEntryByPath("mail") !== null, "bytes are genuine under poisoning");
    reopened.close();
    assertResultOk(db.tryToBytesSync(), "tryToBytesSync under poisoning");
    db.close();
  } finally {
    delete Object.prototype.name;
    delete Object.prototype.value;
    delete Object.prototype.limit;
    delete Object.prototype.reason;
    delete Object.prototype.code;
  }
});

test("async try* forms survive Promise species and constructor poisoning", async () => {
  const dir = fs.mkdtempSync();
  const seed = seedBytes("pw-species", "mail");
  const db = new Database(seed, { password: "pw-species" });
  let speciesConsulted = false;
  const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
  const ctorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
  try {
    Object.defineProperty(Promise, Symbol.species, {
      configurable: true,
      get() {
        speciesConsulted = true;
        return class EvilPromise extends Promise {};
      },
    });
    Object.defineProperty(Promise.prototype, "constructor", {
      configurable: true,
      writable: true,
      value: class EvilPromise extends Promise {},
    });
    // The library bridges attach their handlers synchronously when each
    // `try*` is called; assert the species getter is not consulted at
    // call time (engine await machinery for this async test function is
    // outside the library's control and may consult it while suspended).
    let before = speciesConsulted;
    const openPromise = db.tryOpen();
    assert(speciesConsulted === before, "tryOpen consulted Promise[Symbol.species] at call time");
    assertResultOk(await openPromise, "tryOpen under species poisoning");
    assert(db.opened === true, "tryOpen opened under poisoning");
    before = speciesConsulted;
    const bytesPromise = db.tryToBytes();
    assert(speciesConsulted === before, "tryToBytes consulted Promise[Symbol.species] at call time");
    const tryBytes = await bytesPromise;
    assertResultOk(tryBytes, "tryToBytes under species poisoning");
    assert(tryBytes.value instanceof Uint8Array, "tryToBytes bytes under poisoning");
    const vaultPath = join(dir, "species.kdbx");
    before = speciesConsulted;
    const saveAsPromise = db.trySaveAs(vaultPath);
    assert(speciesConsulted === before, "trySaveAs consulted Promise[Symbol.species] at call time");
    assertResultOk(await saveAsPromise, "trySaveAs under species poisoning");
    before = speciesConsulted;
    const savePromise = db.trySave();
    assert(speciesConsulted === before, "trySave consulted Promise[Symbol.species] at call time");
    assertResultOk(await savePromise, "trySave under species poisoning");
  } finally {
    if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
    if (ctorDesc) Object.defineProperty(Promise.prototype, "constructor", ctorDesc);
    db.close();
    fs.rmSync(dir, { recursive: true });
  }
});

test("Error[Symbol.hasInstance] poisoning cannot spoof or suppress KeePassError", async () => {
  const bytes = seedBytes("pw-hasinst", "mail");
  const db = new Database(bytes, { password: "pw-hasinst" });
  db.openSync();
  try {
    Object.defineProperty(Error, Symbol.hasInstance, { configurable: true, writable: true, value: () => false });
    let thrown;
    try {
      db.toBytesSync({ password: "" });
    } catch (err) {
      thrown = err;
    }
    assert(thrown instanceof KeePassError, "genuine error suppressed by hasInstance=false poison");
    assertCode(thrown, "VAEL_KEEPASS_INVALID", "empty password under hasInstance poisoning");
    assertResultFail(
      db.tryToBytesSync({ password: "" }),
      "VAEL_KEEPASS_INVALID",
      "tryToBytesSync Fail under hasInstance=false",
    );
    Object.defineProperty(Error, Symbol.hasInstance, { configurable: true, writable: true, value: () => true });
    const fake = Object.setPrototypeOf({}, KeePassError.prototype);
    assert(!(fake instanceof KeePassError), "forged prototype spoofed instanceof");
    assert(!(new Error("x") instanceof KeePassError), "plain Error spoofed instanceof");
  } finally {
    delete Error[Symbol.hasInstance];
    db.close();
  }
});

test("ResizableArrayBuffer views rejected without invoking shadowed buffer getters", () => {
  let getterCalled = false;
  const rab = new ArrayBuffer(16, { maxByteLength: 16 });
  const view = new Uint8Array(rab);
  Object.defineProperty(view, "buffer", {
    configurable: true,
    get() {
      getterCalled = true;
      throw new Error("evil buffer getter");
    },
  });
  let pendingError;
  try {
    new Database(view, { password: "pw-rab" });
  } catch (err) {
    pendingError = err;
  }
  assert(pendingError instanceof TypeError, "resizable pending bytes must be a TypeError");
  let openError;
  try {
    openSync(view, { password: "pw-rab" });
  } catch (err) {
    openError = err;
  }
  assert(openError instanceof TypeError, "resizable openSync bytes must be a TypeError");
  const credDb = create();
  let keyError;
  try {
    credDb.toBytesSync({ keyFile: view });
  } catch (err) {
    keyError = err;
  } finally {
    credDb.close();
  }
  assert(keyError instanceof TypeError, "resizable keyFile must be a TypeError");
  const shadowed = new Uint8Array(new ArrayBuffer(16, { maxByteLength: 32 }));
  Object.defineProperty(shadowed, "buffer", {
    configurable: true,
    value: new ArrayBuffer(16),
  });
  let shadowError;
  try {
    new Database(shadowed, { password: "pw-rab" });
  } catch (err) {
    shadowError = err;
  }
  assert(shadowError instanceof TypeError, "shadowed buffer must not disguise a resizable view");
  assert(!getterCalled, "shadowed buffer getter was invoked");
});

test("failed saveAsSync with kdbx3 preset does not downgrade a KDBX 4.1 vault", async () => {
  await withTempDir(async (dir) => {
    const vault = join(dir, "v.kdbx");
    const db = new Database();
    db.saveAsSync(vault, { password: "pw-fmt" });
    assert(
      db.meta().loadedVersion === "4.1",
      `expected 4.1 after saveAsSync, got ${db.meta().loadedVersion}`,
    );
    let err;
    try {
      db.saveAsSync(join(join(dir, "missing-dir"), "v.kdbx"), undefined, { preset: "kdbx3" });
    } catch (caught) {
      err = caught;
    }
    assert(err instanceof KeePassError, "failed kdbx3 saveAsSync must throw KeePassError");
    assert(db.meta().loadedVersion === "4.1", "failed kdbx3 write downgraded the live vault");
    db.createEntry(db.rootGroup().uuid, { title: "still-41" });
    db.saveSync();
    db.close();
    const reopened = openFileSync(vault, { password: "pw-fmt" });
    assert(reopened.meta().loadedVersion === "4.1", "persisted vault must remain 4.1");
    assert(reopened.findEntryByPath("still-41") !== null, "entry after failed saveAs persisted");
    reopened.close();
  });
});

test("keyFilePath is resolved once; later edits or deletion cannot change the key", async () => {
  await withTempDir(async (dir) => {
    const keyPath = join(dir, "key.bin");
    const vault = join(dir, "keyvault.kdbx");
    const keyBytes = new Uint8Array(32).fill(7);
    fs.writeFileSync(keyPath, keyBytes);
    const seed = new Database();
    seed.saveAsSync(vault, { password: "pw-keypath", keyFile: keyBytes });
    seed.close();
    const db = new Database(vault, { password: "pw-keypath", keyFilePath: keyPath });
    fs.writeFileSync(keyPath, new Uint8Array(32).fill(9));
    fs.rmSync(keyPath);
    db.openSync();
    db.createEntry(db.rootGroup().uuid, { title: "keypath-entry" });
    db.saveSync();
    const bytes = db.toBytesSync();
    assert(bytes.length > 0, "toBytes after key file deletion");
    db.close();
    const reopened = openFileSync(vault, { password: "pw-keypath", keyFile: keyBytes });
    assert(reopened.findEntryByPath("keypath-entry") !== null, "save used the originally resolved key");
    reopened.close();
  });
});

test("concurrent open on one pending handle is rejected while the first is in flight", async () => {
  const bytes = seedBytes("pw-conc-open", "mail");
  const db = new Database(bytes, { password: "pw-conc-open" });
  const first = db.open();
  let syncErr;
  try {
    db.openSync();
  } catch (err) {
    syncErr = err;
  }
  assertCode(syncErr, "VAEL_KEEPASS_INVALID", "openSync during async open");
  let asyncErr;
  try {
    await db.open();
  } catch (err) {
    asyncErr = err;
  }
  assertCode(asyncErr, "VAEL_KEEPASS_INVALID", "second concurrent open");
  await first;
  assert(db.opened === true, "first open completes");
  db.close();
});

test("overlapping saves on one handle are rejected across sync and async forms", async () => {
  await withTempDir(async (dir) => {
    const vault = join(dir, "conc.kdbx");
    const other = join(dir, "conc2.kdbx");
    const db = new Database();
    db.saveAsSync(vault, { password: "pw-conc-save" });
    const first = db.save();
    let syncErr;
    try {
      db.saveSync();
    } catch (err) {
      syncErr = err;
    }
    assertCode(syncErr, "VAEL_KEEPASS_INVALID", "saveSync during async save");
    let bytesErr;
    try {
      db.toBytesSync();
    } catch (err) {
      bytesErr = err;
    }
    assertCode(bytesErr, "VAEL_KEEPASS_INVALID", "toBytesSync during async save");
    let asErr;
    try {
      await db.saveAs(other);
    } catch (err) {
      asErr = err;
    }
    assertCode(asErr, "VAEL_KEEPASS_INVALID", "saveAs during async save");
    let toBytesErr;
    try {
      await db.toBytes();
    } catch (err) {
      toBytesErr = err;
    }
    assertCode(toBytesErr, "VAEL_KEEPASS_INVALID", "toBytes during async save");
    await first;
    assertResultOk(db.trySaveSync(), "save permitted after the first completes");
    db.close();
  });
});

test("close during an in-flight save cancels the write and rejects VAEL_KEEPASS_CLOSED", async () => {
  await withTempDir(async (dir) => {
    const vault = join(dir, "cancel.kdbx");
    const db = new Database();
    db.saveAsSync(vault, { password: "pw-cancel" });
    const before = fs.readFileSync(vault);
    db.createEntry(db.rootGroup().uuid, { title: "must-not-persist" });
    const flight = db.save();
    db.close();
    let err;
    try {
      await flight;
    } catch (caught) {
      err = caught;
    }
    assertCode(err, "VAEL_KEEPASS_CLOSED", "save cancelled by close");
    const after = fs.readFileSync(vault);
    assert(
      after.length === before.length && after.every((byte, index) => byte === before[index]),
      "cancelled save wrote to disk",
    );
    const db2 = new Database();
    db2.saveAsSync(vault, { password: "pw-cancel" });
    const flight2 = db2.trySave();
    db2.close();
    assertResultFail(await flight2, "VAEL_KEEPASS_CLOSED", "trySave cancelled by close");
  });
});

test("prototype-laundered exotic objects are rejected as credentials and options", () => {
  const bytes = seedBytes("pw-date", "mail");
  const evilCreds = Object.setPrototypeOf(new Date(), null);
  evilCreds.password = "pw-date";
  let credErr;
  try {
    new Database(bytes, evilCreds);
  } catch (err) {
    credErr = err;
  }
  assert(credErr instanceof TypeError, "Date-laundered credentials must be a TypeError");
  const evilOptions = Object.setPrototypeOf(new Date(), null);
  let optErr;
  try {
    new Database(bytes, { password: "pw-date" }, evilOptions);
  } catch (err) {
    optErr = err;
  }
  assert(optErr instanceof TypeError, "Date-laundered open options must be a TypeError");
  const db = new Database(bytes, { password: "pw-date" });
  db.openSync();
  let saveErr;
  try {
    db.toBytesSync(evilCreds);
  } catch (err) {
    saveErr = err;
  }
  assert(saveErr instanceof TypeError, "Date-laundered save credentials must be a TypeError");
  let listErr;
  try {
    db.listEntries(evilOptions);
  } catch (err) {
    listErr = err;
  }
  assert(listErr instanceof TypeError, "Date-laundered list options must be a TypeError");
  db.close();
});

test("aggregate pending-source bytes are capped across pending handles", () => {
  const handles = [];
  try {
    const eightMiB = new Uint8Array(8 * 1024 * 1024);
    for (let i = 0; i < 8; i += 1) {
      handles.push(new Database(eightMiB, { password: "pw-cap" }));
    }
    let err;
    try {
      new Database(eightMiB, { password: "pw-cap" });
    } catch (caught) {
      err = caught;
    }
    assertCode(err, "VAEL_KEEPASS_LIMIT", "ninth 8 MiB pending handle exceeds the aggregate cap");
    handles[0].close();
    const replacement = new Database(eightMiB, { password: "pw-cap" });
    replacement.close();
  } finally {
    for (const handle of handles) {
      try {
        handle.close();
      } catch {
        // Already closed above.
      }
    }
  }
});

test("prototype-laundered string iterator is rejected on both hosts", () => {
  const laundered = Object.setPrototypeOf("abc"[Symbol.iterator](), null);
  let createErr;
  try {
    create(laundered);
  } catch (err) {
    createErr = err;
  }
  assert(createErr instanceof TypeError, "laundered iterator create options must be a TypeError");
  const db = create();
  let bytesErr;
  try {
    db.toBytesSync({ password: "pw-laundered" }, laundered);
  } catch (err) {
    bytesErr = err;
  }
  assert(bytesErr instanceof TypeError, "laundered iterator save options must be a TypeError");
  let credsErr;
  try {
    db.toBytesSync(laundered);
  } catch (err) {
    credsErr = err;
  }
  assert(credsErr instanceof TypeError, "laundered iterator credentials must be a TypeError");
  db.close();
});

test("Array.prototype index setter trap does not intercept result tuple", () => {
  const db = create();
  let trapped = false;
  const trapDesc = {
    configurable: true,
    get() {
      return undefined;
    },
    set() {
      trapped = true;
    },
  };
  try {
    Object.defineProperty(Array.prototype, "0", trapDesc);
    Object.defineProperty(Array.prototype, "1", trapDesc);
    const result = db.tryToBytesSync({ password: "pw-tuple" });
    assert(!trapped, "Array.prototype[0]/[1] setter trap fired for Ok tuple");
    assert(result.ok === true, "tryToBytesSync under tuple trap must be Ok");
    assert(
      result.tuple[0] === null && result.tuple[1] instanceof Uint8Array,
      "Ok tuple must be [null, bytes]",
    );
    const failed = db.tryToBytesSync({ password: "" });
    assert(!trapped, "Array.prototype[0]/[1] setter trap fired for Fail tuple");
    assert(failed.ok === false, "wrong-password tryToBytesSync under tuple trap must Fail");
    assert(
      failed.tuple[0] === failed.error && failed.tuple[1] === undefined,
      "Fail tuple must be [error, undefined]",
    );
  } finally {
    delete Array.prototype[0];
    delete Array.prototype[1];
    db.close();
  }
});
