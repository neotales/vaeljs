import test from "vael:test";
import assert from "vael:assert";
import * as errorNs from "vael:error";
import {
  CancelledError,
  Panic,
  TaggedError,
  TimeoutError,
  UnhandledError,
  VaelError,
  causeChain,
  findCause,
  formatError,
  hasCode,
  isPanic,
  isTaggedError,
  matchError,
  matchErrorPartial,
  panic,
  type VaelErrorOptions,
} from "vael:error";

const EXPECTED_EXPORTS = [
  "CancelledError",
  "Panic",
  "TaggedError",
  "TimeoutError",
  "UnhandledError",
  "VaelError",
  "causeChain",
  "findCause",
  "formatError",
  "hasCode",
  "isPanic",
  "isTaggedError",
  "matchError",
  "matchErrorPartial",
  "panic",
] as const;

test("vael:error exports all 15 symbols and matches frozen built-in registry", () => {
  const nsKeys = Object.keys(errorNs).sort();
  assert.equals(nsKeys, [...EXPECTED_EXPORTS].sort());
  assert.strictEquals(nsKeys.length, 15);
  assert.strictEquals("default" in errorNs, false);

  const registry = Vael.getBuiltInModule("vael:error");
  assert.strictEquals(Object.isFrozen(registry), true);
  assert.equals(Object.keys(registry).sort(), [...EXPECTED_EXPORTS].sort());

  assert.strictEquals(CancelledError, registry.CancelledError);
  assert.strictEquals(Panic, registry.Panic);
  assert.strictEquals(TaggedError, registry.TaggedError);
  assert.strictEquals(TimeoutError, registry.TimeoutError);
  assert.strictEquals(UnhandledError, registry.UnhandledError);
  assert.strictEquals(VaelError, registry.VaelError);
  assert.strictEquals(causeChain, registry.causeChain);
  assert.strictEquals(findCause, registry.findCause);
  assert.strictEquals(formatError, registry.formatError);
  assert.strictEquals(hasCode, registry.hasCode);
  assert.strictEquals(isPanic, registry.isPanic);
  assert.strictEquals(isTaggedError, registry.isTaggedError);
  assert.strictEquals(matchError, registry.matchError);
  assert.strictEquals(matchErrorPartial, registry.matchErrorPartial);
  assert.strictEquals(panic, registry.panic);

  assert.throws(() => {
    (registry as unknown as Record<string, unknown>).VaelError = null;
  }, TypeError);
});

test("VaelError handles defaults, custom metadata, descriptors, toString, and cycle-safe bounded toJSON", () => {
  const bare = new VaelError();
  assert.strictEquals(bare instanceof Error, true);
  assert.strictEquals(bare instanceof VaelError, true);
  assert.strictEquals(bare.message, "");
  assert.strictEquals(bare.name, "VaelError");
  assert.strictEquals(bare.code, "VAEL_ERROR");
  assert.strictEquals(bare.helpUrl, undefined);
  assert.strictEquals(bare.toString(), "VaelError [VAEL_ERROR]");

  const nameDesc = Object.getOwnPropertyDescriptor(bare, "name");
  assert.strictEquals(nameDesc?.enumerable, false);
  assert.strictEquals(nameDesc?.writable, false);

  const codeDesc = Object.getOwnPropertyDescriptor(bare, "code");
  assert.strictEquals(codeDesc?.enumerable, true);
  assert.strictEquals(codeDesc?.writable, false);

  const sameCode = new VaelError("plain", { code: "VaelError" });
  assert.strictEquals(sameCode.toString(), "VaelError: plain");

  const root = new Error("disk full");
  const detailed = new VaelError("write failed", {
    code: "E_WRITE",
    helpUrl: "https://example.test/e-write",
    cause: root,
  });
  assert.strictEquals(detailed.message, "write failed");
  assert.strictEquals(detailed.code, "E_WRITE");
  assert.strictEquals(detailed.helpUrl, "https://example.test/e-write");
  assert.strictEquals(detailed.cause, root);
  assert.strictEquals(detailed.toString(), "VaelError [E_WRITE]: write failed");
  assert.ok((detailed.stack ?? "").includes("Caused by: "));

  const json = detailed.toJSON();
  assert.strictEquals(json.name, "VaelError");
  assert.strictEquals(json.code, "E_WRITE");
  assert.strictEquals(json.message, "write failed");
  assert.strictEquals(json.helpUrl, "https://example.test/e-write");
  assert.equals(json.cause, { name: "Error", message: "disk full" });

  // Self and mutual cycles in cause / custom properties terminate cleanly.
  const cycA: Record<string, unknown> = { label: "a" };
  const cycB: Record<string, unknown> = { label: "b", peer: cycA };
  cycA.peer = cycB;
  const cyclicErr = new VaelError("loop", { cause: cycA });
  const cyclicJson = cyclicErr.toJSON();
  const causeObj = cyclicJson.cause as Record<string, unknown>;
  const peerObj = causeObj.peer as Record<string, unknown>;
  assert.strictEquals(peerObj.peer, "[Circular]");

  const selfErr = new VaelError("self");
  Object.defineProperty(selfErr, "cause", { value: selfErr, enumerable: true, configurable: true });
  assert.strictEquals(selfErr.toJSON().cause, "[Circular]");

  // Depth-bounded at MAX_SERIALIZE_DEPTH = 8.
  let deep: Record<string, unknown> = { leaf: true };
  for (let i = 0; i < 12; i++) {
    deep = { nested: deep };
  }
  const deepErr = new VaelError("deep", { cause: deep });
  let cursor = deepErr.toJSON().cause as unknown;
  for (let i = 0; i < 7; i++) {
    cursor = (cursor as Record<string, unknown>).nested;
  }
  assert.strictEquals(cursor, "[MaxDepth]");

  assert.throws(() => new VaelError("bad", "nope" as unknown as VaelErrorOptions), TypeError);
});

test("TaggedError supports typed subclass props, reserved-key immutability, and unforgeable branding", () => {
  class ParseErr extends TaggedError("ParseErr", {
    code: "E_PARSE",
    helpUrl: "https://example.test/parse",
  })<{ readonly line: number }> {}

  class OtherParseErr extends TaggedError("ParseErr")<{ readonly line: number }> {}

  assert.strictEquals(ParseErr.tag, "ParseErr");
  const err = new ParseErr({ line: 42, message: "unexpected token" });
  assert.strictEquals(err instanceof Error, true);
  assert.strictEquals(err instanceof VaelError, true);
  assert.strictEquals(err instanceof ParseErr, true);
  assert.strictEquals(err._tag, "ParseErr");
  assert.strictEquals(err.name, "ParseErr");
  assert.strictEquals(err.code, "E_PARSE");
  assert.strictEquals(err.helpUrl, "https://example.test/parse");
  assert.strictEquals(err.line, 42);
  assert.strictEquals(err.message, "unexpected token");

  const defaultMsgErr = new ParseErr({ line: 1 });
  assert.strictEquals(defaultMsgErr.message, "ParseErr");

  // Unforgeable brand checks reject plain spoof objects, Object.create, and sibling classes.
  assert.strictEquals(ParseErr.is(err), true);
  assert.strictEquals(isTaggedError(err), true);
  assert.strictEquals(isTaggedError(err, "ParseErr"), true);
  assert.strictEquals(isTaggedError(err, "Other"), false);

  const spoofPlain = { _tag: "ParseErr", name: "ParseErr", code: "E_PARSE", line: 1 };
  assert.strictEquals(ParseErr.is(spoofPlain), false);
  assert.strictEquals(isTaggedError(spoofPlain), false);
  assert.strictEquals(isTaggedError(spoofPlain, "ParseErr"), false);

  const spoofProto = Object.create(ParseErr.prototype) as unknown;
  assert.strictEquals(ParseErr.is(spoofProto), false);
  assert.strictEquals(isTaggedError(spoofProto), false);

  const sibling = new OtherParseErr({ line: 7 });
  assert.strictEquals(ParseErr.is(sibling), false);
  assert.strictEquals(OtherParseErr.is(sibling), true);
  assert.strictEquals(isTaggedError(sibling, "ParseErr"), true);

  // Reserved keys cannot overwrite _tag, name, code descriptor mutability, or prototype.
  const injectedProps = JSON.parse(
    '{"line":9,"__proto__":{"polluted":true},"_tag":"Spoof","name":"Spoof","code":"E_CUSTOM"}',
  ) as { readonly line: number };
  const guarded = new ParseErr(injectedProps);
  assert.strictEquals(guarded._tag, "ParseErr");
  assert.strictEquals(guarded.name, "ParseErr");
  assert.strictEquals(guarded.code, "E_CUSTOM");
  assert.strictEquals(guarded.line, 9);
  assert.strictEquals("polluted" in guarded, false);
  assert.strictEquals(Object.getPrototypeOf(guarded), ParseErr.prototype);

  assert.throws(() => {
    (guarded as unknown as Record<string, unknown>)._tag = "Mutated";
  }, TypeError);
  assert.throws(() => {
    (guarded as unknown as Record<string, unknown>).name = "Mutated";
  }, TypeError);
  assert.throws(() => {
    (guarded as unknown as Record<string, unknown>).code = "Mutated";
  }, TypeError);

  assert.throws(() => TaggedError(""), TypeError);
  assert.throws(() => TaggedError(123 as unknown as string), TypeError);
});

test("Panic, panic(), and isPanic() maintain unforgeable defect semantics", () => {
  const cause = new Error("root invariant");
  const suppressed = new Error("cleanup failed");
  const p = new Panic("broken invariant", { cause, suppressed });

  assert.strictEquals(p instanceof Error, true);
  assert.strictEquals(p instanceof Panic, true);
  assert.strictEquals(p instanceof VaelError, false);
  assert.strictEquals(p.name, "Panic");
  assert.strictEquals(p._tag, "Panic");
  assert.strictEquals(p.code, "VAEL_ERROR_PANIC");
  assert.strictEquals(p.message, "broken invariant");
  assert.strictEquals(p.cause, cause);
  assert.strictEquals(p.suppressed, suppressed);
  assert.strictEquals(p.toString(), "Panic [VAEL_ERROR_PANIC]: broken invariant");

  assert.strictEquals(Panic.is(p), true);
  assert.strictEquals(isPanic(p), true);
  assert.strictEquals(isTaggedError(p), false);
  assert.strictEquals(isTaggedError(p, "Panic"), false);

  const spoof = { _tag: "Panic", name: "Panic", code: "VAEL_ERROR_PANIC" };
  assert.strictEquals(Panic.is(spoof), false);
  assert.strictEquals(isPanic(spoof), false);
  assert.strictEquals(Panic.is(Object.create(Panic.prototype)), false);

  const json = p.toJSON();
  assert.strictEquals(json.name, "Panic");
  assert.strictEquals(json._tag, "Panic");
  assert.strictEquals(json.code, "VAEL_ERROR_PANIC");
  assert.strictEquals(json.message, "broken invariant");
  assert.equals(json.suppressed, { name: "Error", message: "cleanup failed" });
  assert.equals(json.cause, { name: "Error", message: "root invariant" });

  const thrown = assert.throws(() => panic("boom", cause), Panic);
  assert.strictEquals(thrown.message, "boom");
  assert.strictEquals(thrown.cause, cause);
  assert.strictEquals(isPanic(thrown), true);
});

test("UnhandledError, TimeoutError, and CancelledError expose static tag/is and validation", () => {
  assert.strictEquals(UnhandledError.tag, "UnhandledError");
  const uStr = new UnhandledError("raw string");
  assert.strictEquals(uStr._tag, "UnhandledError");
  assert.strictEquals(uStr.name, "UnhandledError");
  assert.strictEquals(uStr.code, "VAEL_ERROR_UNHANDLED");
  assert.strictEquals(uStr.cause, "raw string");
  assert.strictEquals(uStr.message, "raw string");
  assert.strictEquals(UnhandledError.is(uStr), true);
  assert.strictEquals(isTaggedError(uStr, "UnhandledError"), true);
  assert.strictEquals(UnhandledError.is({ _tag: "UnhandledError" }), false);

  const uErr = new UnhandledError(new TypeError("bad arg"), "wrapped");
  assert.strictEquals(uErr.message, "wrapped");
  assert.strictEquals(uErr.cause instanceof TypeError, true);

  const uNull = new UnhandledError(null);
  assert.strictEquals(uNull.message, "null");
  assert.strictEquals(uNull.cause, null);

  assert.strictEquals(TimeoutError.tag, "TimeoutError");
  const t = new TimeoutError({ timeoutMs: 250 });
  assert.strictEquals(t._tag, "TimeoutError");
  assert.strictEquals(t.code, "VAEL_TIMEOUT");
  assert.strictEquals(t.timeoutMs, 250);
  assert.strictEquals(t.message, "Operation timed out after 250ms");
  assert.strictEquals(TimeoutError.is(t), true);
  assert.strictEquals(isTaggedError(t, "TimeoutError"), true);
  assert.strictEquals(TimeoutError.is({ _tag: "TimeoutError", timeoutMs: 250 }), false);

  const tZero = new TimeoutError({ timeoutMs: 0, message: "instant timeout", cause: uStr });
  assert.strictEquals(tZero.timeoutMs, 0);
  assert.strictEquals(tZero.message, "instant timeout");
  assert.strictEquals(tZero.cause, uStr);

  assert.throws(() => new TimeoutError(null as unknown as { timeoutMs: number }), TypeError);
  assert.throws(() => new TimeoutError({} as unknown as { timeoutMs: number }), TypeError);
  assert.throws(() => new TimeoutError({ timeoutMs: -1 }), RangeError);
  assert.throws(() => new TimeoutError({ timeoutMs: Number.NaN }), RangeError);
  assert.throws(() => new TimeoutError({ timeoutMs: Number.POSITIVE_INFINITY }), RangeError);

  assert.strictEquals(CancelledError.tag, "CancelledError");
  const cDefault = new CancelledError();
  assert.strictEquals(cDefault._tag, "CancelledError");
  assert.strictEquals(cDefault.code, "VAEL_CANCELLED");
  assert.strictEquals(cDefault.message, "Operation cancelled");
  assert.strictEquals(CancelledError.is(cDefault), true);
  assert.strictEquals(isTaggedError(cDefault, "CancelledError"), true);

  const cStr = new CancelledError({ reason: "user aborted" });
  assert.strictEquals(cStr.reason, "user aborted");
  assert.strictEquals(cStr.message, "user aborted");

  const reasonErr = new Error("shutdown");
  const cErr = new CancelledError({ reason: reasonErr, cause: uStr });
  assert.strictEquals(cErr.reason, reasonErr);
  assert.strictEquals(cErr.message, "shutdown");
  assert.strictEquals(cErr.cause, uStr);
  assert.strictEquals(CancelledError.is({ _tag: "CancelledError" }), false);
});

test("hasCode checks object code string presence and exact matches", () => {
  const ve = new VaelError("x", { code: "E_CUSTOM" });
  assert.strictEquals(hasCode(ve), true);
  assert.strictEquals(hasCode(ve, "E_CUSTOM"), true);
  assert.strictEquals(hasCode(ve, "E_OTHER"), false);

  assert.strictEquals(hasCode({ code: "ENOENT" }), true);
  assert.strictEquals(hasCode({ code: "ENOENT" }, "ENOENT"), true);
  assert.strictEquals(hasCode({ code: 404 }), false);
  assert.strictEquals(hasCode(null), false);
  assert.strictEquals(hasCode("E_STR"), false);
  assert.throws(() => hasCode(ve, 123 as unknown as string), TypeError);
});

test("matchError and matchErrorPartial dispatch branded errors and reject unbranded ones", () => {
  class NotFound extends TaggedError("NotFound", { code: "E_404" })<{ readonly id: string }> {}
  class Denied extends TaggedError("Denied", { code: "E_403" })<{ readonly role: string }> {}
  type AppErr = NotFound | Denied;

  const handleExhaustive = (err: AppErr): string =>
    matchError(err, {
      NotFound: (e) => `nf:${e.id}`,
      Denied: (e) => `denied:${e.role}`,
    });

  const nf = new NotFound({ id: "u1" });
  const denied = new Denied({ role: "admin" });
  assert.strictEquals(handleExhaustive(nf), "nf:u1");
  assert.strictEquals(handleExhaustive(denied), "denied:admin");

  assert.throws(
    () =>
      matchError(
        { _tag: "NotFound", id: "fake" } as unknown as AppErr,
        { NotFound: () => "ok", Denied: () => "no" },
      ),
    Panic,
  );
  assert.throws(
    () =>
      matchError(
        new Panic("defect") as unknown as AppErr,
        { NotFound: () => "ok", Denied: () => "no" },
      ),
    Panic,
  );
  assert.throws(
    () =>
      matchError(
        denied,
        { NotFound: () => "ok" } as unknown as {
          readonly NotFound: (e: NotFound) => string;
          readonly Denied: (e: Denied) => string;
        },
      ),
    Panic,
  );

  // matchErrorPartial: explicit undefined handler must fall through to onFallback.
  const handlePartial = (err: AppErr): string =>
    matchErrorPartial(
      err,
      {
        NotFound: undefined,
        Denied: (e: Denied) => `d:${e.role}`,
      },
      (e) => `fallback:${e._tag}`,
    );
  assert.strictEquals(handlePartial(nf), "fallback:NotFound");
  assert.strictEquals(handlePartial(denied), "d:admin");

  assert.throws(
    () => matchErrorPartial({ _tag: "NotFound" } as unknown as AppErr, {}, () => "fb"),
    Panic,
  );
});

test("causeChain traverses linear, cyclic, AggregateError, and SuppressedError graphs with bounded depth", () => {
  assert.equals(causeChain(null), []);
  assert.equals(causeChain(undefined), []);

  const root = new RangeError("root");
  const mid = new VaelError("mid", { cause: root });
  const top = new VaelError("top", { cause: mid });
  assert.equals(causeChain(top), [top, mid, root]);

  // Self-cycle and mutual cycle terminate without duplication.
  const self: Error & { cause?: unknown } = new Error("self");
  self.cause = self;
  assert.equals(causeChain(self), [self]);

  const cyc1: Error & { cause?: unknown } = new Error("cyc1");
  const cyc2: Error & { cause?: unknown } = new Error("cyc2");
  cyc1.cause = cyc2;
  cyc2.cause = cyc1;
  assert.equals(causeChain(cyc1), [cyc1, cyc2]);

  // AggregateError and SuppressedError in BFS order.
  const aggA = new Error("aggA");
  const aggB = new Error("aggB");
  const agg = new AggregateError([aggA, aggB], "many");
  const supPrimary = new Error("supPrimary");
  const supSecondary = new Error("supSecondary");
  const SuppressedErrCtor = (
    globalThis as unknown as {
      SuppressedError: new (
        error: unknown,
        suppressed: unknown,
        message?: string,
      ) => Error & { error: unknown; suppressed: unknown };
    }
  ).SuppressedError;
  const sup = new SuppressedErrCtor(supPrimary, supSecondary, "sup");
  const wrapper = new VaelError("wrapper", {
    cause: new AggregateError([agg, sup], "outer"),
  });
  const chain = causeChain(wrapper);
  assert.strictEquals(chain[0], wrapper);
  assert.strictEquals(chain.includes(agg), true);
  assert.strictEquals(chain.includes(aggA), true);
  assert.strictEquals(chain.includes(aggB), true);
  assert.strictEquals(chain.includes(sup), true);
  assert.strictEquals(chain.includes(supPrimary), true);
  assert.strictEquals(chain.includes(supSecondary), true);

  // maxDepth bounds and validation.
  assert.equals(causeChain(top, 0), [top]);
  assert.equals(causeChain(top, 1), [top, mid]);
  assert.throws(() => causeChain(top, "1" as unknown as number), TypeError);
  assert.throws(() => causeChain(top, Number.NaN), TypeError);
  assert.throws(() => causeChain(top, -1), RangeError);
  assert.throws(() => causeChain(top, 1.5), RangeError);

  // Hard 256-node cap.
  let deepHead = new Error("leaf");
  for (let i = 0; i < 300; i++) {
    deepHead = new Error(`n${i}`, { cause: deepHead });
  }
  const capped = causeChain(deepHead, 500);
  assert.strictEquals(capped.length, 256);
});

test("findCause matches constructors (unforgeably), type guards, and boolean predicates", () => {
  class DbErr extends TaggedError("DbErr", { code: "E_DB" })<{ readonly sql: string }> {}
  class SubDbErr extends DbErr {}

  const sub = new SubDbErr({ sql: "SELECT 1" });
  const spoofCause = { _tag: "DbErr", sql: "FAKE" };
  const range = new RangeError("bad range");
  const outer = new VaelError("outer", {
    cause: new AggregateError([spoofCause, range, sub], "combo"),
  });

  // Constructor matcher uses unforgeable .is() for TaggedError and skips spoofCause.
  const foundDb = findCause(outer, DbErr);
  assert.strictEquals(foundDb, sub);
  assert.strictEquals(findCause(new VaelError("fake", { cause: spoofCause }), DbErr), undefined);

  const foundSub = findCause(outer, SubDbErr);
  assert.strictEquals(foundSub, sub);

  const foundRange = findCause(outer, RangeError);
  assert.strictEquals(foundRange, range);

  // Type-guard predicate.
  const isRange = (err: unknown): err is RangeError => err instanceof RangeError;
  const guarded = findCause(outer, isRange);
  assert.strictEquals(guarded, range);

  // Boolean predicate.
  const byCode = findCause(outer, (err: unknown) => hasCode(err, "E_DB"));
  assert.strictEquals(byCode, sub);

  assert.strictEquals(findCause(outer, TypeError), undefined);
  assert.throws(() => findCause(outer, "bad" as unknown as (e: unknown) => boolean), TypeError);
});

test("formatError formats default, stack-included, depth-bounded, and cyclic errors", () => {
  class IoErr extends TaggedError("IoErr", { code: "E_IO" }) {}
  const root = new IoErr({ message: "read timeout" });
  const top = new VaelError("request failed", { code: "E_REQ", cause: root });

  const plain = formatError(top);
  assert.ok(plain.includes("[E_REQ] VaelError: request failed"));
  assert.ok(plain.includes("  Caused by: [E_IO] IoErr: read timeout"));
  assert.strictEquals(plain.includes("error.test.ts"), false);

  const withStack = formatError(top, { includeStack: true, maxDepth: 1 });
  assert.ok(withStack.includes("[E_REQ] VaelError: request failed"));
  assert.ok(withStack.includes("  Caused by: [E_IO] IoErr: read timeout"));
  assert.ok(withStack.includes("error.test.ts"));

  const shallow = formatError(top, { maxDepth: 0 });
  assert.strictEquals(shallow, "[E_REQ] VaelError: request failed");

  const cyc: Error & { cause?: unknown } = new Error("cycle root");
  cyc.cause = cyc;
  const cycFormatted = formatError(cyc);
  assert.strictEquals(cycFormatted, "Error: cycle root");

  assert.strictEquals(formatError("plain string"), "plain string");
  assert.strictEquals(formatError(null), "null");
  assert.throws(() => formatError(top, { maxDepth: -1 }), RangeError);
});

test("Wave 6 regressions: DAG/sparse-array DoS bounds, cross-class prototype forgery, __proto__, static descriptors, findCause poisoning, and subclass .stack line 1", () => {
  // 1. DAG blowup in toJSON() is bounded by MAX_SERIALIZE_NODES = 1024.
  let dag: Record<string, unknown> = { a: 1, b: 2, c: 3, d: 4 };
  for (let i = 0; i < 8; i++) {
    dag = { n1: dag, n2: dag, n3: dag, n4: dag };
  }
  const dagErr = new VaelError("dag", { cause: dag });
  const dagJson = JSON.stringify(dagErr.toJSON());
  assert.ok(dagJson.includes("[MaxNodes]"), "expected [MaxNodes] truncation in DAG toJSON()");

  // 2. Sparse array in toJSON() and AggregateError.errors in causeChain() does not hang.
  const sparse: unknown[] = [];
  sparse[1e8] = "sparse-tail";
  const sparseErr = new VaelError("sparse", { cause: sparse });
  const sparseJson = sparseErr.toJSON();
  assert.equals(sparseJson.cause, ["sparse-tail"]);

  const sparseAggErrs: Error[] = [];
  const hiddenCause = new RangeError("sparse-agg-cause");
  sparseAggErrs[1e8] = hiddenCause;
  const sparseAgg = new AggregateError([], "sparse agg");
  Object.defineProperty(sparseAgg, "errors", { value: sparseAggErrs });
  const chain = causeChain(sparseAgg);
  assert.strictEquals(chain.includes(hiddenCause), true);

  // 3. Cross-class prototype forgery and same-base sibling subclass forgery are rejected by .is().
  class ErrA extends TaggedError("SameTag")<{ readonly x: number }> {}
  class ErrB extends TaggedError("SameTag")<{ readonly x: number }> {}
  class SubA1 extends ErrA {}
  class SubA2 extends ErrA {}

  const errA = new ErrA({ x: 1 });
  Object.setPrototypeOf(errA, ErrB.prototype);
  assert.strictEquals(ErrB.is(errA), false);
  assert.strictEquals(ErrA.is(errA), true);

  const sub1 = new SubA1({ x: 2 });
  Object.setPrototypeOf(sub1, SubA2.prototype);
  assert.strictEquals(SubA2.is(sub1), false);
  assert.strictEquals(SubA1.is(sub1), true);
  assert.strictEquals(ErrA.is(sub1), true);

  // Built-in classes also reject cross-class prototype forgery and expose non-writable/non-configurable .is/.tag.
  const u = new UnhandledError("x");
  Object.setPrototypeOf(u, TimeoutError.prototype);
  assert.strictEquals(TimeoutError.is(u), false);
  assert.strictEquals(UnhandledError.is(u), true);

  const BaseErrA = TaggedError("BaseTagA");
  const isDesc = Object.getOwnPropertyDescriptor(BaseErrA, "is");
  assert.strictEquals(isDesc?.writable, false);
  assert.strictEquals(isDesc?.configurable, false);
  const tagDesc = Object.getOwnPropertyDescriptor(BaseErrA, "tag");
  assert.strictEquals(tagDesc?.writable, false);
  assert.strictEquals(tagDesc?.configurable, false);

  const timeoutIsDesc = Object.getOwnPropertyDescriptor(TimeoutError, "is");
  assert.strictEquals(timeoutIsDesc?.writable, false);
  assert.strictEquals(timeoutIsDesc?.configurable, false);

  // 4. __proto__ property in TaggedError props is ignored (via Object.create(null) RESERVED_TAGGED_KEYS).
  const protoPayload = JSON.parse('{"__proto__":{"evil":true},"x":42}') as { readonly x: number };
  const safeErr = new ErrA(protoPayload);
  assert.strictEquals("evil" in safeErr, false);
  assert.strictEquals(Object.prototype.hasOwnProperty.call(safeErr, "__proto__"), false);
  assert.strictEquals(safeErr.x, 42);

  // 5. Poisoning Function.prototype.is / Object.prototype.is does not hijack findCause.
  const origFnIs = (Function.prototype as unknown as { is?: unknown }).is;
  const origObjIs = (Object.prototype as unknown as { is?: unknown }).is;
  try {
    (Function.prototype as unknown as { is: () => boolean }).is = () => false;
    (Object.prototype as unknown as { is: () => boolean }).is = () => false;
    const rootRange = new RangeError("inner-range");
    const wrapped = new ErrA({ x: 3, cause: rootRange });
    assert.strictEquals(
      findCause(wrapped, (e: unknown) => e instanceof RangeError),
      rootRange,
    );
    assert.strictEquals(findCause(wrapped, ErrA), wrapped);
    assert.strictEquals(findCause(wrapped, RangeError), rootRange);
  } finally {
    if (origFnIs === undefined) {
      delete (Function.prototype as unknown as { is?: unknown }).is;
    } else {
      (Function.prototype as unknown as { is?: unknown }).is = origFnIs;
    }
    if (origObjIs === undefined) {
      delete (Object.prototype as unknown as { is?: unknown }).is;
    } else {
      (Object.prototype as unknown as { is?: unknown }).is = origObjIs;
    }
  }

  // 6. VaelError subclass .stack line 1 starts with subclass tag/name even when cause is passed.
  class StackTagErr extends TaggedError("StackTagErr") {}
  const cause = new Error("root-cause");
  const taggedWithCause = new StackTagErr({ message: "boom", cause });
  const timeoutWithCause = new TimeoutError({ timeoutMs: 10, cause });
  const cancelledWithCause = new CancelledError({ message: "abort", cause });
  assert.strictEquals((taggedWithCause.stack ?? "").startsWith("VaelError:"), false);
  assert.strictEquals((timeoutWithCause.stack ?? "").startsWith("VaelError:"), false);
  assert.strictEquals((cancelledWithCause.stack ?? "").startsWith("VaelError:"), false);
  if ((Vael.engine as string) !== "vael-lite") {
    assert.ok(
      (taggedWithCause.stack ?? "").startsWith("StackTagErr: boom"),
      `unexpected stack: ${taggedWithCause.stack}`,
    );
    assert.ok(
      (timeoutWithCause.stack ?? "").startsWith("TimeoutError: "),
      `unexpected stack: ${timeoutWithCause.stack}`,
    );
    assert.ok(
      (cancelledWithCause.stack ?? "").startsWith("CancelledError: abort"),
      `unexpected stack: ${cancelledWithCause.stack}`,
    );
  }
});
