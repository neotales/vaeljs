// Batch 4A-2 regression suite for node:querystring (NQS-01..18),
// node:url (NURL-01..20), and node:path (NPATH-01..21) audit findings.
// Runs on both V8 (`vjs`) and QuickJS-NG (`vjs-lite`) with strict parity.
import test from "vael:test";
import assert from "node:assert/strict";
import qs from "node:querystring";
import url from "node:url";
import path from "node:path";
import { posix, win32 } from "node:path";
import process from "node:process";
import { Buffer, resolveObjectURL } from "node:buffer";

const throwsCode = (fn, code, ctor = TypeError) => {
    let caught;
    try {
        fn();
    } catch (error) {
        caught = error;
    }
    assert.ok(caught instanceof ctor, `expected ${ctor.name}, got ${caught}`);
    assert.equal(caught.code, code, `expected code ${code}, got ${caught?.code}: ${caught?.message}`);
    return caught;
};

// `win32.resolve`/`relative`/`toNamespacedPath` read `process.cwd()`
// (see `validatedEncodedCwd` in node_compat.js), so pinning it makes
// the cross-dialect expectations host-independent: a POSIX-style cwd
// has no drive letter, while a Windows CI cwd (`D:\...`) roots
// device-less paths on that drive. Tests below pin both spellings.
const withCwd = (cwd, fn) => {
    const origCwd = process.cwd;
    try {
        process.cwd = () => cwd;
        return fn();
    } finally {
        process.cwd = origCwd;
    }
};

// Save/restore any pre-existing `=C:` entry (a Windows host may seed
// per-drive entries itself) instead of deleting it unconditionally.
const withDriveEnv = (value, fn) => {
    const hadC = "=C:" in process.env;
    const origC = process.env["=C:"];
    if (value === undefined) delete process.env["=C:"];
    else process.env["=C:"] = value;
    try {
        return fn();
    } finally {
        if (hadC) process.env["=C:"] = origC;
        else delete process.env["=C:"];
    }
};

// ---------------------------------------------------------------------------
// node:querystring
// ---------------------------------------------------------------------------

test("NQS-01 maxKeys coercion matches Node", () => {
    const many = Array.from({ length: 2000 }, (_, i) => `k${i}=${i}`).join("&");
    assert.equal(Object.keys(qs.parse(many)).length, 1000);
    assert.equal(Object.keys(qs.parse(many, null, null, { maxKeys: 0 })).length, 2000);
    assert.equal(Object.keys(qs.parse(many, null, null, { maxKeys: null })).length, 1000);
    assert.equal(Object.keys(qs.parse(many, null, null, { maxKeys: "2" })).length, 1000);
    assert.equal(Object.keys(qs.parse(many, null, null, { maxKeys: true })).length, 1000);
    assert.deepEqual(Object.keys(qs.parse("a=1&b=2&c=3", null, null, { maxKeys: 1.5 })), ["a", "b", "c"]);
    function callable() {}
    callable.maxKeys = 1;
    assert.deepEqual({ ...qs.parse("a=1&b=2", null, null, callable) }, { a: "1" });
});

test("NQS-02 boot intrinsics resist global/prototype tampering", () => {
    const origDecode = globalThis.decodeURIComponent;
    const origEncode = globalThis.encodeURIComponent;
    const origIndexOf = String.prototype.indexOf;
    const origJoin = Array.prototype.join;
    let parsed;
    let esc;
    let unesc;
    let str;
    try {
        globalThis.decodeURIComponent = () => "TAMPERED";
        globalThis.encodeURIComponent = () => "ENCTAMPER";
        String.prototype.indexOf = () => -1;
        Array.prototype.join = () => "TAMPERED";
        parsed = qs.parse("a=1&b=2");
        esc = qs.escape("a b");
        unesc = qs.unescape("a%20b");
        str = qs.stringify({ a: "x y", b: ["1", "2"] });
    } finally {
        globalThis.decodeURIComponent = origDecode;
        globalThis.encodeURIComponent = origEncode;
        String.prototype.indexOf = origIndexOf;
        Array.prototype.join = origJoin;
    }
    assert.deepEqual({ ...parsed }, { a: "1", b: "2" });
    assert.equal(esc, "a%20b");
    assert.equal(unesc, "a b");
    assert.equal(str, "a=x%20y&b=1&b=2");
});

test("NQS-04/11 malformed percent fallback is byte-oriented UTF-8", () => {
    assert.equal(qs.unescape("%FF"), "\uFFFD");
    assert.equal(qs.unescape("%E2%82%AC%FF"), "€\uFFFD");
    assert.equal(qs.unescape("%C3%28"), "\uFFFD(");
    assert.equal(qs.unescape("€%2"), "\uFFFD%2");
    assert.equal(qs.unescape("%FF".repeat(1000)), "\uFFFD".repeat(1000));
    assert.deepEqual({ ...qs.parse("a=%FF") }, { a: "\uFFFD" });
});

test("NQS-08/09/10 stringify falsy separators, BigInt, and escape table", () => {
    assert.equal(qs.stringify({ a: 1, b: 2 }, null, null), "a=1&b=2");
    assert.equal(qs.stringify({ a: 1, b: 2 }, "", ""), "a=1&b=2");
    assert.equal(qs.stringify({ a: 1, b: 2 }, 0, 0), "a=1&b=2");
    assert.equal(qs.stringify({ constructor: 793 }, ";", ""), "constructor=793");
    assert.equal(qs.stringify({ b: 2n }), "b=2");
    assert.equal(qs.stringify({ foo: 2n ** 1023n }).startsWith("foo="), true);
    assert.equal(qs.stringify([0n, 1n, 2n]), "0=0&1=1&2=2");
    assert.equal(qs.escape("a!b'c(d)e*f-._~"), "a!b'c(d)e*f-._~");
    assert.equal(qs.stringify({ a: "!-._~'()*" }), "a=!-._~'()*");
    assert.equal(url.format({ pathname: "/x", query: { a: "!-._~()*'" } }), "/x?a=!-._~()*'");
    assert.equal(qs.stringify({ x: 1e21 }), "x=1e%2B21");
});

test("NQS-12 custom decoder contract", () => {
    assert.deepEqual(
        { ...qs.parse("a=a", null, null, { decodeURIComponent() { throw new Error("boom"); } }) },
        { a: "a" },
    );
    assert.deepEqual(
        { ...qs.parse("a=b+c", null, null, { decodeURIComponent: (s) => s }) },
        { a: "b%20c" },
    );
    assert.deepEqual(
        { ...qs.parse("=1&a=&b=2", null, null, { decodeURIComponent: (s) => (s === "" ? "EMPTY" : s) }) },
        { "": "1", a: "", b: "2" },
    );
});

test("NQS-13/14 mutable exports and unescapeBuffer", () => {
    assert.equal(Object.isFrozen(qs), false);
    assert.deepEqual(Object.keys(qs), ["unescapeBuffer", "unescape", "escape", "stringify", "encode", "parse", "decode"]);
    const prev = qs.unescape;
    try {
        qs.unescape = (s) => s.replace(/o/g, "_");
        assert.deepEqual({ ...qs.parse("foo=bor") }, { f__: "b_r" });
    } finally {
        qs.unescape = prev;
    }
    assert.equal(qs.unescapeBuffer("a+b", true).toString(), "a b");
    assert.equal(qs.unescapeBuffer("a+b").toString(), "a+b");
    assert.equal(qs.unescapeBuffer("%FF", true)[0], 0xff);
    assert.ok(Buffer.isBuffer(qs.unescapeBuffer("x")));
});

test("NQS-15/16/17 unescape plus handling, separators, duplicate append", () => {
    assert.equal(qs.unescape("a+b"), "a+b");
    assert.deepEqual({ ...qs.parse("v=a+b") }, { v: "a b" });
    assert.deepEqual({ ...qs.parse("aab=1", "ab") }, { aab: "1" });
    assert.deepEqual({ ...qs.parse("abc", []) }, { abc: "" });
    assert.deepEqual({ ...qs.parse("a&b", { toString: () => "" }) }, { "a&b": "" });
    const decoded = qs.parse("a=x&a=y", null, null, { decodeURIComponent: () => undefined });
    assert.equal(decoded.undefined, undefined);
    assert.equal(Array.isArray(decoded.undefined), false);
});

test("NQS-18 Symbol coercion and URIError code", () => {
    assert.throws(() => qs.escape(Symbol("x")), TypeError);
    assert.throws(() => qs.unescape(Symbol("x")), TypeError);
    const err = throwsCode(() => qs.stringify({ foo: "\uDC00" }), "ERR_INVALID_URI", URIError);
    assert.equal(err.message, "URI malformed");
});

test("NQS-05/06/07 bounded parsing does not materialize all pairs", () => {
    const parsed = qs.parse("&".repeat(100000), null, null, { maxKeys: 1 });
    assert.deepEqual({ ...parsed }, {});
    const big = qs.parse(Array.from({ length: 5000 }, (_, i) => `k${i}=v${i}`).join("&"), null, null, { maxKeys: 3 });
    assert.deepEqual(Object.keys(big), ["k0", "k1", "k2"]);
});

// ---------------------------------------------------------------------------
// node:url
// ---------------------------------------------------------------------------

test("NURL-01 legacy format encodes auth and pathname delimiters", () => {
    assert.equal(
        url.format({ protocol: "http:", auth: "u:p@evil.com/", host: "good.com", pathname: "/x" }),
        "http://u:p%40evil.com%2F@good.com/x",
    );
    assert.equal(
        url.format({ protocol: "http:", host: "good.com", pathname: "/x?redirect=evil.com" }),
        "http://good.com/x%3Fredirect=evil.com",
    );
    assert.equal(
        url.format({ protocol: "http:", auth: "a b", host: "x", pathname: "/" }),
        "http://a%20b@x/",
    );
});

test("NURL-02/03/04 legacy parse host handling matches Node", () => {
    const backslash = url.parse("http://example.com\\@evil.com/");
    assert.equal(backslash.hostname, "example.com");
    assert.equal(backslash.auth, null);
    assert.equal(backslash.pathname, "/@evil.com/");
    throwsCode(() => url.parse("http://[127.0.0.1\u0000c8763]:8000/"), "ERR_INVALID_URL");
    const spaced = url.parse("http://exa mple.com/");
    assert.equal(spaced.host, "exa");
    assert.equal(spaced.pathname, "%20mple.com/");
    const percent = url.parse("http://exa%2fmple.com/");
    assert.equal(percent.hostname, "exa");
    assert.equal(percent.pathname, "%2fmple.com/");
    assert.equal(url.parse("http://BÜCHER.example/").hostname, "xn--bcher-kva.example");
    assert.throws(() => url.parse("http://%E0%A4%A@fail"), URIError);
});

test("NURL-05 fileURLToPath rejects encoded separators hidden behind invalid escapes", () => {
    throwsCode(() => url.fileURLToPath("file:///tmp/a%4%2fb"), "ERR_INVALID_FILE_URL_PATH");
    // Dialect-aware (R2): POSIX permits `%5C` (literal backslash), Windows
    // rejects both encoded separators.
    throwsCode(
        () => url.fileURLToPath("file:///tmp/a%4%5cb", { windows: true }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    // R4 strict string API: the malformed `%4%` escape rejects in POSIX
    // mode too (previously the lenient `to_file_path` decode accepted it
    // as a literal `%4` followed by `%5c`).
    throwsCode(() => url.fileURLToPath("file:///tmp/a%4%5cb"), "ERR_INVALID_FILE_URL_PATH");
    assert.equal(url.fileURLToPath("file:///tmp/a%5Cb", { windows: false }), "/tmp/a\\b");
});

test("NURL-06 urlToHttpOptions returns a null-prototype object", () => {
    Object.prototype.port = 9999;
    try {
        const opts = url.urlToHttpOptions(new URL("https://x/p"));
        assert.equal(Object.getPrototypeOf(opts), null);
        assert.equal("port" in opts, false);
        assert.equal(opts.port, undefined);
    } finally {
        delete Object.prototype.port;
    }
});

test("NURL-07 owned searchParams append stays synchronized", () => {
    const u = new URL("http://example.com/?a=1");
    u.searchParams.append("b", "2");
    assert.equal(u.search, "?a=1&b=2");
    assert.equal(u.searchParams.toString(), "a=1&b=2");
    u.searchParams.append("c", "3 4");
    assert.equal(u.search, "?a=1&b=2&c=3+4");
});

test("NURL-09 legacy resolve drops base query/fragment with a path", () => {
    assert.equal(url.resolve("http://a/b/c/d;p?q", "../../../g"), "http://a/g");
    assert.equal(url.resolve("http://a/p?q=1", "x"), "http://a/x");
    assert.equal(url.resolve("http://a/p#h", "x"), "http://a/x");
    assert.equal(url.resolve("http://a/b/c/d;p?q", "http:g"), "http://a/b/c/g");
    assert.equal(url.resolve("http://a/p#h", ""), "http://a/p");
});

test("NURL-10 legacy parse recognizes authorities for non-slashed schemes", () => {
    const foo = url.parse("foo://bar/baz");
    assert.deepEqual([foo.slashes, foo.host, foo.hostname, foo.pathname], [true, "bar", "bar", "/baz"]);
    const sc = url.parse("sc://test:12/");
    assert.deepEqual([sc.host, sc.hostname, sc.port], ["test:12", "test", "12"]);
    const bare = url.parse("foo:bar/baz");
    assert.deepEqual([bare.host, bare.hostname, bare.pathname], ["bar", "bar", "/baz"]);
});

test("NURL-11/12 pathToFileURL trailing separator and relative resolution", () => {
    const trailing = url.pathToFileURL("/tmp/dir/");
    if (process.platform !== "win32") {
        assert.equal(trailing.href, "file:///tmp/dir/");
        assert.equal(new URL("./a", trailing).href, "file:///tmp/dir/a");
    }
    assert.ok(url.pathToFileURL("rel.txt").href.endsWith("/rel.txt"));
    assert.ok(url.pathToFileURL("").href.startsWith("file:///"));
});

test("NURL-13 fileURLToPath error contract and windows option", () => {
    throwsCode(() => url.fileURLToPath("https://x/a"), "ERR_INVALID_URL_SCHEME");
    throwsCode(() => url.fileURLToPath("file://remote.host/tmp/x", { windows: false }), "ERR_INVALID_FILE_URL_HOST");
    assert.equal(url.fileURLToPath("file://remote.host/tmp/x", { windows: true }), "\\\\remote.host\\tmp\\x");
    if (process.platform !== "win32") {
        assert.equal(url.fileURLToPath("file:///C:"), "/C:");
        assert.equal(url.fileURLToPath("file:///c:rel"), "/c:rel");
    }
    assert.equal(url.fileURLToPath("file:///C:/x", { windows: true }), "C:\\x");
    assert.equal(url.fileURLToPath("file:///C:/x", { windows: false }), "/C:/x");
    throwsCode(() => url.fileURLToPath("file:///tmp/x", { windows: true }), "ERR_INVALID_FILE_URL_PATH");
});

test("NURL-14/15 createObjectURL and Symbol.toStringTag", () => {
    assert.equal(Object.prototype.toString.call(new URL("http://x/")), "[object URL]");
    assert.equal(Object.prototype.toString.call(new URLSearchParams("a=1")), "[object URLSearchParams]");
    const blob = new Blob(["hi"]);
    const objectUrl = URL.createObjectURL(blob);
    assert.match(objectUrl, /^blob:nodedata:/);
    URL.revokeObjectURL(objectUrl);
    URL.revokeObjectURL("blob:unknown");
    throwsCode(() => URL.createObjectURL("x"), "ERR_INVALID_ARG_TYPE");
    assert.throws(() => URL.revokeObjectURL(), TypeError);
});

test("NURL-16 WHATWG setter edge cases", () => {
    const switched = new URL("http://x/p");
    switched.protocol = "file";
    assert.equal(switched.href, "file://x/p");
    const cred = new URL("http://u:p@x:12/p");
    cred.protocol = "file";
    assert.equal(cred.href, "http://u:p@x:12/p");
    const u = new URL("http://x/p");
    u.search = "?";
    assert.equal(u.href, "http://x/p?");
    u.hash = "#";
    assert.equal(u.href, "http://x/p?#");
    const port = new URL("http://x/p");
    port.port = "+12";
    assert.equal(port.href, "http://x/p");
    port.port = "8080+2";
    assert.equal(port.href, "http://x:8080/p");
    const host = new URL("http://example.net/path");
    host.host = "example.com/stuff";
    assert.equal(host.href, "http://example.com/path");
});

test("NURL-17/18 oversized URL error, resolveObject, unicode format, buffer path", () => {
    throwsCode(() => new URL(`http://example.com/${"a".repeat(70000)}`), "ERR_INVALID_URL");
    assert.equal(typeof URL.canParse, "function");
    assert.equal(typeof URL.parse, "function");
    assert.equal(typeof url.resolveObject, "function");
    assert.equal(url.resolveObject("http://a/p?q=1", "x").href, "http://a/x");
    assert.equal(
        url.format(new URL("https://xn--bcher-kva.example/p"), { unicode: true }),
        "https://bücher.example/p",
    );
    assert.equal(
        url.format(new URL("https://xn--bcher-kva.example/p"), { unicode: false }),
        "https://xn--bcher-kva.example/p",
    );
    const buf = url.fileURLToPathBuffer("file:///tmp/a%20b.txt", { windows: false });
    assert.ok(Buffer.isBuffer(buf));
    assert.equal(buf.toString(), "/tmp/a b.txt");
    const winBuf = url.fileURLToPathBuffer("file:///C:/tmp/a%20b.txt", { windows: true });
    assert.ok(Buffer.isBuffer(winBuf));
    assert.equal(winBuf.toString(), "C:\\tmp\\a b.txt");
});

// ---------------------------------------------------------------------------
// node:path
// ---------------------------------------------------------------------------

test("NPATH-01 CVE-2024-36139 relative-to-absolute guard remains airtight", () => {
    assert.equal(win32.normalize("test/../C:/Windows"), ".\\C:\\Windows");
    assert.equal(win32.normalize("a\\..\\C:\\Windows\\System32"), ".\\C:\\Windows\\System32");
    assert.equal(win32.join("./upload", "/../C:/Windows"), ".\\C:\\Windows");
});

test("NPATH-02 Windows reserved device names", () => {
    assert.equal(win32.normalize("CON"), "CON");
    assert.equal(win32.normalize("CON:"), ".\\CON:.");
    assert.equal(win32.normalize("a\\con:"), ".\\a\\con:");
    assert.equal(win32.join("a", "CON:", "..", "b"), "a\\CON:\\..\\b");
    assert.equal(win32.normalize("COM1:"), ".\\COM1:.");
    assert.equal(win32.normalize("aux:\\x"), ".\\aux:x");
});

test("NPATH-04/05 cross-dialect resolve and relative do not throw", () => {
    // POSIX-style cwd (no drive letter): device-less rooted paths stay
    // device-less and `C:foo` falls back to the cwd spelling.
    withCwd("/vael-posix-cwd", () => {
        const cwdBack = "\\vael-posix-cwd";
        assert.equal(win32.resolve(), cwdBack);
        assert.equal(win32.resolve("a"), `${cwdBack}\\a`);
        assert.equal(win32.resolve("/a"), "\\a");
        assert.equal(win32.resolve("\\a"), "\\a");
        withDriveEnv(undefined, () => {
            assert.equal(win32.resolve("C:foo"), `C:${cwdBack}\\foo`);
        });
        assert.equal(win32.relative("/a", "/a"), "");
        assert.equal(win32.relative("\\a", "\\a"), "");
        assert.equal(win32.relative("C:", "C:"), "");
        assert.equal(win32.relative("a", "a"), "");
        assert.equal(win32.relative("a", "C:\\b"), "C:\\b");
        assert.equal(posix.relative("/a", "/a"), "");
        assert.equal(posix.relative("a", "a"), "");
    });
    // Windows drive cwd (as on a `win32` CI host): rooted paths take
    // the cwd drive, `C:foo` falls back to the `C:\` root (no `=C:`
    // entry is set here), and a cross-drive relative stays absolute.
    withCwd("D:\\vael-win-cwd", () => {
        assert.equal(win32.resolve(), "D:\\vael-win-cwd");
        assert.equal(win32.resolve("a"), "D:\\vael-win-cwd\\a");
        assert.equal(win32.resolve("/a"), "D:\\a");
        assert.equal(win32.resolve("\\a"), "D:\\a");
        withDriveEnv(undefined, () => {
            assert.equal(win32.resolve("C:foo"), "C:\\foo");
        });
        assert.equal(win32.relative("/a", "/a"), "");
        assert.equal(win32.relative("\\a", "\\a"), "");
        assert.equal(win32.relative("C:", "C:"), "");
        assert.equal(win32.relative("a", "a"), "");
        assert.equal(win32.relative("a", "C:\\b"), "C:\\b");
    });
});

test("NPATH-06 dirname/parse preserve repeated separators", () => {
    assert.equal(posix.dirname("/foo//bar"), "/foo/");
    assert.equal(win32.dirname("C:\\foo\\\\bar"), "C:\\foo\\");
    assert.equal(posix.parse("/foo//bar").dir, "/foo/");
    assert.equal(win32.parse("D:\\foo\\\\\\bar.baz").dir, "D:\\foo\\\\");
    assert.equal(
        posix.format(posix.parse("C:\\another\\33\\\\index".replaceAll("\\", "/"))).includes("33"),
        true,
    );
});

test("NPATH-07/20/21 matchesGlob semantics and bounds", () => {
    assert.equal(posix.matchesGlob(".env", "*"), false);
    assert.equal(posix.matchesGlob(".a/b", "**/b"), false);
    assert.equal(posix.matchesGlob("foo.js", "!(*.ts)"), true);
    assert.equal(posix.matchesGlob("foo.js", "?(foo).js"), true);
    assert.equal(posix.matchesGlob("foo.js", "+(foo|bar).js"), true);
    assert.equal(posix.matchesGlob("foobar.js", "foo@(bar).js"), true);
    assert.equal(posix.matchesGlob("a/b", "a//b"), true);
    assert.equal(posix.matchesGlob("a/b/", "a/b"), true);
    assert.equal(posix.matchesGlob("a/b", "a/b/"), false);
    assert.equal(posix.matchesGlob("", "*"), false);
    assert.equal(posix.matchesGlob("f", "{a,{b,{c,{d,{e,f}}}}}"), true);
    assert.equal(posix.matchesGlob("a", "{a,b}".repeat(9)), false);
    assert.equal(posix.matchesGlob("aaaaaaaaa", "{a,b}".repeat(9)), true);
    const bigPattern = `*\[${"b".repeat(4000)}z]`;
    assert.equal(posix.matchesGlob("a".repeat(4000), bigPattern), false);
    const amplified = `{${Array.from({ length: 250 }, () => "a").join(",")}}${"x".repeat(60000)}`;
    assert.throws(() => posix.matchesGlob("a", amplified), RangeError);
});

test("NPATH-08 device namespaces", () => {
    assert.equal(win32.normalize("\\\\?\\CON"), "\\\\?\\CON");
    assert.equal(win32.normalize("\\\\.\\CON"), "\\\\.\\CON");
    assert.equal(win32.normalize("\\\\?\\C:\\..\\..\\Windows"), "\\\\?\\Windows");
    assert.equal(win32.join("\\\\?\\COM1:"), "\\\\?\\COM1:");
    // `\\` alone is the device-less root under a POSIX cwd, but the
    // cwd drive's root under a Windows drive cwd.
    withCwd("/vael-posix-cwd", () => {
        assert.equal(win32.resolve("\\\\"), "\\");
    });
    withCwd("D:\\vael-win-cwd", () => {
        assert.equal(win32.resolve("\\\\"), "D:\\");
    });
});

test("NPATH-09 toNamespacedPath resolves like Node", () => {
    // Under a POSIX cwd the resolved relative path has no drive and
    // stays unprefixed; under a Windows drive cwd it resolves onto
    // that drive and gains the `\\?\` prefix.
    withCwd("/vael-posix-cwd", () => {
        assert.equal(win32.toNamespacedPath("a"), "\\vael-posix-cwd\\a");
    });
    withCwd("D:\\vael-win-cwd", () => {
        assert.equal(win32.toNamespacedPath("a"), "\\\\?\\D:\\vael-win-cwd\\a");
    });
    assert.equal(win32.toNamespacedPath("C:\\a\\b\\"), "\\\\?\\C:\\a\\b");
    assert.equal(win32.toNamespacedPath("\\\\?\\C:\\a\\..\\..\\b"), "\\\\?\\b");
    assert.equal(posix.toNamespacedPath(123), 123);
    assert.equal(posix.toNamespacedPath(null), null);
});

test("NPATH-10 lone surrogates round-trip losslessly on both engines (R2)", () => {
    // Node preserves lone surrogates in `node:path` lexical operations;
    // the JS boundary encodes them reversibly (no rejection, no U+FFFD).
    assert.equal(posix.normalize("a\uD800b"), "a\uD800b");
    assert.equal(posix.normalize("\uD800"), "\uD800");
    assert.equal(posix.join("x", "\uD800"), "x/\uD800");
    assert.equal(win32.basename("a\uDC00b"), "a\uDC00b");
    assert.equal(posix.basename("a\uD800b", "\uD800b"), "a");
    assert.equal(posix.dirname("/a\uD800/b"), "/a\uD800");
    assert.equal(posix.extname("a\uD800.txt"), ".txt");
    assert.deepEqual({ ...posix.parse("a\uD800.txt") }, {
        root: "", dir: "", base: "a\uD800.txt", ext: ".txt", name: "a\uD800",
    });
    assert.equal(posix.normalize("a\ud83d\ude00b"), "a\ud83d\ude00b");
    // A literal U+E000 sentinel character also round-trips.
    assert.equal(posix.normalize("a\uE0000D800b"), "a\uE0000D800b");
    assert.equal(posix.join("a\uE000", "b"), "a\uE000/b");
});

test("NPATH-11/12 UNC basename/extname and suffix handling", () => {
    assert.equal(win32.basename("\\\\server\\share"), "share");
    assert.equal(win32.basename("//a//b"), "b");
    assert.equal(win32.extname("\\\\server\\share.dir"), ".dir");
    assert.equal(posix.basename(".js", ".js"), "");
    assert.equal(posix.basename("a", "a"), "");
    assert.equal(posix.basename("/", "."), "/");
    assert.equal(posix.basename("///", "x"), "///");
});

test("NPATH-13 relative UNC shares and Unicode case folding", () => {
    assert.equal(win32.relative("\\\\foo\\baz-quux", "\\\\foo\\baz"), "..\\baz");
    assert.equal(win32.relative("\\\\foo\\baz", "\\\\foo\\baz-quux"), "..\\baz-quux");
    assert.equal(win32.relative("c:\\\u212A\\a", "c:\\k\\b"), "..\\b");
    assert.equal(
        win32.relative("c:\\\u0130\\a\\i\u0307", "c:\\\u0130\\b\\\u0130\\test.txt"),
        "..\\..\\b\\\u0130\\test.txt",
    );
});

test("NPATH-14 format reads inherited fields in Node order", () => {
    assert.equal(posix.format(Object.create({ dir: "/a", base: "b" })), "/a/b");
    throwsCode(() => posix.format([]), "ERR_INVALID_ARG_TYPE");
    assert.equal(posix.format({ base: 1 }), 1);
    assert.equal(posix.format({ dir: 1, base: "b" }), "1/b");
    const guarded = {
        base: "b",
        get ext() { throw new Error("ext touched"); },
        get name() { throw new Error("name touched"); },
    };
    assert.equal(posix.format(guarded), "b");
});

test("NPATH-15/16 NUL and long lexical paths, Node-shaped type errors", () => {
    assert.equal(posix.normalize("a\0b"), "a\0b");
    assert.equal(posix.normalize("a".repeat(70000)).length, 70000);
    const err = throwsCode(() => posix.normalize(1), "ERR_INVALID_ARG_TYPE");
    assert.equal(err.message, 'The "path" argument must be of type string. Received type number (1)');
    throwsCode(() => posix.format("x"), "ERR_INVALID_ARG_TYPE");
});

test("NPATH-17 parse of /.. and NPATH-18 mutable path objects with _makeLong", () => {
    assert.deepEqual({ ...posix.parse("/..") }, { root: "/", dir: "/", base: "..", ext: ".", name: "." });
    assert.equal(Object.isFrozen(path.posix), false);
    assert.equal(Object.isFrozen(path.win32), false);
    assert.equal(typeof win32._makeLong, "function");
    assert.equal(win32._makeLong, win32.toNamespacedPath);
    assert.equal(posix._makeLong, posix.toNamespacedPath);
    assert.equal(Object.getOwnPropertyDescriptor(path.posix, "sep").writable, true);
});

test("NPATH-19 Lite join/resolve accept more than 4096 arguments", () => {
    const parts = new Array(4097).fill("a");
    assert.equal(posix.join(...parts).length, 8193);
    assert.equal(win32.join(...parts).length, 8193);
});

// ---------------------------------------------------------------------------
// Round 2 regressions (Split A/B + reviewer)
// ---------------------------------------------------------------------------

test("R2 H1 matchesGlob metering: unclosed brackets and wide extglob", () => {
    assert.throws(() => posix.matchesGlob("a", "[".repeat(4_000_000)), RangeError);
    assert.throws(
        () => posix.matchesGlob("a".repeat(90_000) + "b".repeat(3_910_000), "!(+(a))"),
        RangeError,
    );
    // 128 brace expansions are within budget; 8192 exceed the cap.
    assert.equal(posix.matchesGlob("a".repeat(7), "{a,b}".repeat(7)), true);
    assert.throws(() => posix.matchesGlob("a", "{a,b}".repeat(13)), RangeError);
    // Cumulative brace byte budget (1 MiB) aborts amplified patterns.
    const amplified = `{${"a,".repeat(2000)}}${"x".repeat(300)}`.repeat(50);
    assert.throws(() => posix.matchesGlob("a", amplified), RangeError);
});

test("R2 H2 win32.relative rooted paths never panic; posix empty cwd", () => {
    // Device-less rooted paths only yield the clamped `""`/`"c"`
    // results under a POSIX cwd; a Windows drive cwd roots both
    // endpoints on that drive, yielding ordinary `..\` relatives.
    withCwd("/vael-posix-cwd", () => {
        assert.equal(win32.relative("/abc", "/ab"), "");
        assert.equal(win32.relative("/ab", "/abc"), "c");
        assert.equal(win32.relative("\\abc", "\\ab"), "");
        assert.equal(win32.relative("\\ab", "\\abc"), "c");
    });
    withCwd("D:\\vael-win-cwd", () => {
        assert.equal(win32.relative("/abc", "/ab"), "..\\ab");
        assert.equal(win32.relative("/ab", "/abc"), "..\\abc");
        assert.equal(win32.relative("\\abc", "\\ab"), "..\\ab");
        assert.equal(win32.relative("\\ab", "\\abc"), "..\\abc");
    });
    const origCwd = process.cwd;
    try {
        process.cwd = () => "é";
        assert.equal(posix.relative("éx", "éy"), "../éy");
        process.cwd = () => "";
        assert.equal(posix.relative("éx", "éy"), "../éy");
    } finally {
        process.cwd = origCwd;
    }
});

test("R2 M1 win32 per-drive cwd reads process.env overlay (=C:)", () => {
    withDriveEnv("C:\\overlay", () => {
        assert.equal(win32.resolve("C:foo"), "C:\\overlay\\foo");
        assert.equal(win32.relative("C:foo", "C:\\overlay\\foo"), "");
    });
});

test("R2 L1 win32 device namespaces and reserved names", () => {
    assert.equal(win32.normalize("\\\\.\\COM1:\\foo"), "\\\\.\\COM1:\\foo");
    assert.equal(win32.normalize("\\\\?\\COM1:foo"), "\\\\?\\COM1:foo");
    assert.equal(win32.normalize("\\\\?\\COM1:\\foo"), "\\\\?\\COM1:\\foo");
    assert.equal(win32.join("a/CON:", "..", "b"), "a\\CON:\\..\\b");
    assert.equal(win32.normalize("a\\..\\CON:foo"), ".\\CON:foo");
});

test("R2 posix %5C, windows %5C/%2F, fileURLToPathBuffer raw bytes", () => {
    assert.equal(url.fileURLToPath("file:///tmp/a%5Cb", { windows: false }), "/tmp/a\\b");
    throwsCode(
        () => url.fileURLToPath("file:///C:/a%5Cb", { windows: true }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPath("file:///tmp/a%2Fb", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    const buf = url.fileURLToPathBuffer("file:///tmp/%FF", { windows: false });
    assert.ok(Buffer.isBuffer(buf));
    assert.deepEqual([...buf], [...Buffer.from("/tmp/", "utf8"), 0xff]);
    const winBuf = url.fileURLToPathBuffer("file:///C:/x", { windows: true });
    assert.deepEqual([...winBuf], [...Buffer.from("C:\\x", "utf8")]);
});

test("R2 pathToFileURL windows option and undefined preservation", () => {
    assert.equal(url.pathToFileURL("C:\\x", { windows: true }).href, "file:///C:/x");
    assert.equal(url.pathToFileURL("/tmp/a\\b", { windows: false }).href, "file:///tmp/a%5Cb");
    assert.equal(
        url.pathToFileURL("/tmp/x", {}).href,
        url.pathToFileURL("/tmp/x").href,
    );
    assert.equal(
        url.pathToFileURL("/tmp/x", { windows: undefined }).href,
        url.pathToFileURL("/tmp/x").href,
    );
    if (process.platform !== "win32") {
        assert.equal(url.fileURLToPath("file:///tmp/x", {}), "/tmp/x");
        assert.equal(url.fileURLToPath("file:///tmp/x", { windows: undefined }), "/tmp/x");
    }
});

test("R2 createObjectURL wires buffer.resolveObjectURL and revoke", () => {
    const blob = new Blob(["hello"]);
    const created = URL.createObjectURL(blob);
    assert.match(created, /^blob:nodedata:/);
    assert.equal(resolveObjectURL(created), blob);
    URL.revokeObjectURL(created);
    assert.equal(resolveObjectURL(created), undefined);
    // Private brand: tampering with the global Blob must not matter.
    const realBlob = globalThis.Blob;
    try {
        globalThis.Blob = class FakeBlob {};
        const second = new realBlob(["x"]);
        const url2 = URL.createObjectURL(second);
        assert.equal(resolveObjectURL(url2), second);
        URL.revokeObjectURL(url2);
        throwsCode(() => URL.createObjectURL(new globalThis.Blob()), "ERR_INVALID_ARG_TYPE");
    } finally {
        globalThis.Blob = realBlob;
    }
});

test("R2 searchParams append canonicalizes owned search", () => {
    const u = new URL("https://x/?a=%20&b=~");
    u.searchParams.append("c", "d");
    assert.equal(u.search, "?a=+&b=%7E&c=d");
    assert.equal(u.search, `?${u.searchParams.toString()}`);
});

test("R2 standalone URLSearchParams budgets", () => {
    const params = new URLSearchParams();
    for (let i = 0; i < 65536; i += 1) params.append(`k${i}`, "v");
    assert.equal(params.size, 65536);
    assert.throws(() => params.append("one-too-many", "v"), RangeError);
    assert.throws(() => new URLSearchParams().append("k", "x".repeat(17 * 1024 * 1024)), RangeError);
});

test("R2 url.parse authority only with // for special schemes", () => {
    const bare = url.parse("http:foo/bar");
    assert.equal(bare.host, null);
    assert.equal(bare.hostname, null);
    assert.equal(bare.pathname, "foo/bar");
    const oneSlash = url.parse("http:/foo/bar");
    assert.equal(oneSlash.host, null);
    assert.equal(oneSlash.pathname, "/foo/bar");
    const authority = url.parse("http://example.com/baz");
    assert.equal(authority.host, "example.com");
    assert.equal(authority.pathname, "/baz");
});

test("R2 WHATWG host setter preserves port; FILE protocol case-insensitive", () => {
    const host = new URL("http://example.net:8080/p");
    host.host = "example.com";
    assert.equal(host.href, "http://example.com:8080/p");
    assert.equal(host.port, "8080");
    const proto = new URL("http://x/p");
    proto.protocol = "FILE";
    assert.equal(proto.href, "file://x/p");
});

test("R2 querystring and legacy format output budgets", () => {
    assert.throws(() => qs.parse(`a=${"x".repeat(17 * 1024 * 1024)}`), RangeError);
    assert.throws(() => qs.stringify({ a: "x".repeat(17 * 1024 * 1024) }), RangeError);
    assert.throws(
        () => url.format({ protocol: "http:", host: "x", pathname: `/${"a".repeat(17 * 1024 * 1024)}` }),
        RangeError,
    );
});

test("R2 npm virtual path preserves registry port", () => {
    const p = url.fileURLToPath("npm://registry.npmjs.org:8443/pkg/1.0.0/0/index.js");
    const forward = p.split("\\").join("/");
    assert.ok(forward.includes("registry.npmjs.org:8443"), forward);
    assert.ok(forward.endsWith("/pkg/1.0.0/0/index.js"), forward);
});

// ---------------------------------------------------------------------------
// Round 3 regressions (reviewer + Split A/B security audit)
// ---------------------------------------------------------------------------

test("R3 assertPathString encoded UTF-8 ceiling is incremental", () => {
    // 4,000,000 lone surrogates fit the UTF-16 length bound but each
    // encodes to 8 UTF-8 bytes, crossing the 4 MiB ceiling long before
    // the encoded string itself is built.
    throwsCode(() => posix.normalize("\uD800".repeat(4_000_000)), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(() => posix.normalize("\uE000".repeat(4_000_000)), "ERR_OUT_OF_RANGE", RangeError);
});

test("R3 basename suffix stripping compares logical code units", () => {
    assert.equal(posix.basename("a\uD800", "D800"), "a\uD800");
    assert.equal(posix.basename("\uD800", "0D800"), "\uD800");
    assert.equal(posix.basename("a\uD800", "\uD800"), "a");
    assert.equal(win32.basename("a\uD800", "D800"), "a\uD800");
    assert.equal(win32.basename("\uD800", "0D800"), "\uD800");
    assert.equal(posix.basename("/a/b/", "b"), "b");
    assert.equal(posix.basename("foo", ""), "foo");
    assert.equal(posix.basename("foo.txt", "txt"), "foo.");
    const err = throwsCode(() => posix.basename("foo", 123), "ERR_INVALID_ARG_TYPE");
    assert.ok(err.message.includes('"suffix"'), err.message);
    // Suffix is validated before path, matching Node.
    const both = throwsCode(() => posix.basename(123, 456), "ERR_INVALID_ARG_TYPE");
    assert.ok(both.message.includes('"suffix"'), both.message);
});

test("R3 matchesGlob decodes sentinel units for ?, classes, and ranges", () => {
    assert.equal(posix.matchesGlob("\uD800", "?"), true);
    assert.equal(posix.matchesGlob("\uD800", "*[0-9]*"), false);
    assert.equal(posix.matchesGlob("\uD800", "*D800"), false);
    assert.equal(posix.matchesGlob("\uD800", "[\uE000]*"), false);
    assert.equal(posix.matchesGlob("0", "[\uD800]"), false);
    assert.equal(posix.matchesGlob("A", "[\uD800-\uDFFF]"), false);
    assert.equal(posix.matchesGlob("\uE000", "?"), true);
    assert.equal(posix.matchesGlob("\uE000", "??"), false);
    assert.equal(posix.matchesGlob("\uD800", "[\uD800]"), true);
    assert.equal(posix.matchesGlob("\uDC00", "[\uD800-\uDFFF]"), true);
    assert.equal(posix.matchesGlob("\uE000", "[\uE000]"), true);
    assert.equal(posix.matchesGlob("\uD800", "[!\uE000]"), true);
    assert.equal(win32.matchesGlob("\uD800", "?"), true);
});

test("R3 win32 =C: env values round-trip sentinel characters", () => {
    withDriveEnv("C:\\dir\uE0000D800", () => {
        assert.equal(win32.resolve("C:foo"), "C:\\dir\uE0000D800\\foo");
    });
    withDriveEnv("C:\\\uE000\uE000", () => {
        assert.equal(win32.resolve("C:foo"), "C:\\\uE000\uE000\\foo");
        assert.equal(win32.relative("C:foo", "C:\\\uE000\uE000\\foo"), "");
    });
    // POSIX dialects never consult per-drive env entries.
    withDriveEnv("C:\\dir", () => {
        assert.equal(posix.resolve("/tmp/x"), "/tmp/x");
    });
});

test("R3 win32.relative rooted sentinel segment matches Node", () => {
    withCwd("/vael-posix-cwd", () => {
        assert.equal(win32.relative("/\uE000", "/\uE000x"), "..\uE000x");
        assert.equal(win32.relative("/\uE000x", "/\uE000"), "..\uE000");
        assert.equal(win32.relative("/ab", "/abc"), "c");
    });
    // Same rooted inputs under a Windows drive cwd root on that
    // drive, so `/ab` -> `/abc` is an ordinary `..\abc` relative —
    // and the sentinel pair gains the separator the device-less
    // clamped-slice result lacks (`..\<E000>x`).
    withCwd("D:\\vael-win-cwd", () => {
        assert.equal(win32.relative("/\uE000", "/\uE000x"), "..\\\uE000x");
        assert.equal(win32.relative("/\uE000x", "/\uE000"), "..\\\uE000");
        assert.equal(win32.relative("/ab", "/abc"), "..\\abc");
    });
});

test("R3 URLSearchParams budget counts UTF-8 bytes incrementally", () => {
    // "€" is 3 UTF-8 bytes: 5,592,405 of them plus a 1-byte key land
    // exactly on the 16 MiB cap; one more byte crosses it. UTF-16
    // counting would accept both appends.
    const params = new URLSearchParams();
    params.append("k", "€".repeat(5_592_405));
    assert.equal(params.size, 1);
    assert.throws(() => params.append("x", "y"), RangeError);
    // Generator input is rejected mid-iteration, before materializing
    // every entry.
    function* gen() {
        yield ["a", "x".repeat(9_000_000)];
        yield ["b", "y".repeat(9_000_000)];
    }
    assert.throws(() => new URLSearchParams(gen()), RangeError);
    // Array input with multi-byte values.
    assert.throws(() => new URLSearchParams([["k", "é".repeat(9_000_000)]]), RangeError);
    // `set` that would cross the cap leaves the old value intact.
    const one = new URLSearchParams("k=v");
    assert.throws(() => one.set("k", "€".repeat(6_000_000)), RangeError);
    assert.equal(one.get("k"), "v");
});

test("R3 querystring and legacy format pre-expansion caps", () => {
    throwsCode(() => qs.unescape("a".repeat(17 * 1024 * 1024)), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(
        () => qs.unescapeBuffer(Buffer.alloc(17 * 1024 * 1024)),
        "ERR_OUT_OF_RANGE",
        RangeError,
    );
    // 6M '#' expand 3x past the 16 MiB budget during escaping.
    assert.throws(
        () => url.format({ protocol: "http:", host: "x", pathname: `/${"#".repeat(6_000_000)}` }),
        RangeError,
    );
    assert.throws(
        () => url.format({ protocol: "http:", host: "x", pathname: "/", search: `?${"#".repeat(6_000_000)}` }),
        RangeError,
    );
});

test("R3 querystring options are own-only and read exactly once", () => {
    Object.prototype.maxKeys = 1;
    Object.prototype.decodeURIComponent = () => "PWNED";
    try {
        assert.deepEqual(Object.keys(qs.parse("a=1&b=2&c=3")), ["a", "b", "c"]);
        assert.deepEqual({ ...qs.parse("a=%20b") }, { a: " b" });
    } finally {
        delete Object.prototype.maxKeys;
        delete Object.prototype.decodeURIComponent;
    }
    let reads = 0;
    const opts = {};
    Object.defineProperty(opts, "maxKeys", {
        enumerable: true,
        get() {
            reads += 1;
            return reads === 1 ? 1 : 1000;
        },
    });
    assert.deepEqual(Object.keys(qs.parse("a=1&b=2&c=3", null, null, opts)), ["a"]);
    assert.equal(reads, 1);
    Object.prototype.encodeURIComponent = () => "PWNED";
    try {
        assert.equal(qs.stringify({ a: "x y" }), "a=x%20y");
    } finally {
        delete Object.prototype.encodeURIComponent;
    }
});

test("R3 captured Boolean/String resist global tampering", () => {
    const realBoolean = globalThis.Boolean;
    const realString = globalThis.String;
    let winPath;
    let formatted;
    let createErr;
    const unicodeUrl = new URL("https://xn--bcher-kva.example/p#frag");
    try {
        globalThis.Boolean = () => true;
        winPath = url.fileURLToPath("file:///C:/x", { windows: true });
        formatted = url.format(unicodeUrl, {
            unicode: false,
            fragment: false,
        });
    } finally {
        globalThis.Boolean = realBoolean;
    }
    assert.equal(winPath, "C:\\x");
    assert.equal(formatted, "https://xn--bcher-kva.example/p");
    try {
        globalThis.String = () => "TAMPERED";
        try {
            URL.createObjectURL(123);
        } catch (err) {
            createErr = err;
        }
    } finally {
        globalThis.String = realString;
    }
    assert.equal(createErr.code, "ERR_INVALID_ARG_TYPE");
    assert.ok(createErr.message.includes("(123)"), createErr.message);
});

test("R3 fileURLToPathBuffer percent-decoding is lenient, separators still rejected", () => {
    assert.equal(
        url.fileURLToPathBuffer("file:///tmp/%zz", { windows: false }).toString(),
        "/tmp/%zz",
    );
    assert.equal(
        url.fileURLToPathBuffer("file:///tmp/%2", { windows: false }).toString(),
        "/tmp/%2",
    );
    assert.equal(
        url.fileURLToPathBuffer("file:///tmp/%", { windows: false }).toString(),
        "/tmp/%",
    );
    assert.equal(
        url.fileURLToPathBuffer("file:///C:/tmp/%zz", { windows: true }).toString(),
        "C:\\tmp\\%zz",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///tmp/%2f", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///tmp/%00", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///C:/tmp/%5c", { windows: true }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    // (The strict string variant `fileURLToPath` is unchanged.)
});

// ---------------------------------------------------------------------------
// Round 4 regressions (reviewer #1/#2 + Split A L-1/L-2)
// ---------------------------------------------------------------------------

test("R4 strict fileURLToPath rejects malformed escapes/invalid UTF-8; buffer stays lenient", () => {
    // Strict string API, POSIX dialect on any host: `%zz` (malformed
    // escape) and `%ff` (invalid UTF-8) must reject.
    throwsCode(
        () => url.fileURLToPath("file:///tmp/%zz", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPath("file:///tmp/%ff", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPath("file:///tmp/%FF", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPath("file:///tmp/%2", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    // Buffer variant: `%zz` survives literally, `%ff` is a raw 0xFF byte.
    assert.equal(
        url.fileURLToPathBuffer("file:///tmp/%zz", { windows: false }).toString(),
        "/tmp/%zz",
    );
    const ffBuf = url.fileURLToPathBuffer("file:///tmp/%ff", { windows: false });
    assert.ok(Buffer.isBuffer(ffBuf));
    assert.deepEqual([...ffBuf], [...Buffer.from("/tmp/", "utf8"), 0xff]);
    // Buffer variant still rejects well-formed disallowed escapes.
    throwsCode(
        () => url.fileURLToPathBuffer("file:///tmp/%00", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///tmp/%2f", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///tmp/%2F", { windows: false }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///C:/tmp/%5c", { windows: true }),
        "ERR_INVALID_FILE_URL_PATH",
    );
    throwsCode(
        () => url.fileURLToPathBuffer("file:///C:/tmp/%5C", { windows: true }),
        "ERR_INVALID_FILE_URL_PATH",
    );
});

test("R4 legacy format auth budgets UTF-8 bytes and percent-expansion incrementally", () => {
    // 6M '@' percent-encode 3x (18 MiB) past the 16 MiB budget: reject
    // during encoding, not after allocating the whole output.
    throwsCode(
        () => url.format({ protocol: "http:", auth: "@".repeat(6_000_000), host: "x", pathname: "/" }),
        "ERR_OUT_OF_RANGE",
        RangeError,
    );
    // 16M 3-byte BMP chars fit the UTF-16 length check but exceed the
    // UTF-8 byte budget (48 MiB): reject before the decode buffer is
    // allocated.
    throwsCode(
        () => url.format({ protocol: "http:", auth: "€".repeat(16 * 1024 * 1024), host: "x", pathname: "/" }),
        "ERR_OUT_OF_RANGE",
        RangeError,
    );
    // Small auth still encodes normally.
    assert.equal(
        url.format({ protocol: "http:", auth: "u:p@x", host: "good.com", pathname: "/" }),
        "http://u:p%40x@good.com/",
    );
});

test("R4 querystring unescape/unescapeBuffer bound every input type before copying", () => {
    const bigView = new Uint8Array(20_000_000);
    const bigDataView = new DataView(bigView.buffer);
    const bigBoxed = new String("a".repeat(20_000_000));
    // qs.unescape: TypedArray, DataView, and boxed String all reject
    // immediately with ERR_OUT_OF_RANGE (no huge coercion/copy first).
    throwsCode(() => qs.unescape(bigView), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(() => qs.unescape(bigDataView), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(() => qs.unescape(bigBoxed), "ERR_OUT_OF_RANGE", RangeError);
    // qsUnescapeBuffer: same for non-Buffer views (no `new Uint8Array`
    // copy) and boxed Strings.
    throwsCode(() => qs.unescapeBuffer(bigView), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(() => qs.unescapeBuffer(bigDataView), "ERR_OUT_OF_RANGE", RangeError);
    throwsCode(() => qs.unescapeBuffer(bigBoxed), "ERR_OUT_OF_RANGE", RangeError);
    // Small equivalents still work.
    assert.equal(qs.unescape(new String("a%20b")), "a b");
    assert.equal(qs.unescapeBuffer(new String("a+b"), true).toString(), "a b");
    assert.equal(qs.unescapeBuffer(new Uint8Array([97, 98])).toString(), "ab");
    assert.equal(qs.unescapeBuffer(new DataView(new Uint8Array([97, 98]).buffer)).toString(), "ab");
    // Boot-safe boxed check: replacing the global `String` must not
    // break (or bypass) boxed-String handling.
    const realString = globalThis.String;
    try {
        globalThis.String = () => "TAMPERED";
        assert.equal(qs.unescape(new realString("a%20b")), "a b");
        assert.equal(qs.unescapeBuffer(new realString("a+b"), true).toString(), "a b");
        throwsCode(() => qs.unescape(new realString("a".repeat(20_000_000))), "ERR_OUT_OF_RANGE", RangeError);
        throwsCode(() => qs.unescapeBuffer(new realString("a".repeat(20_000_000))), "ERR_OUT_OF_RANGE", RangeError);
    } finally {
        globalThis.String = realString;
    }
});

// ---------------------------------------------------------------------------
// Round 5 regression (L-2b boot-capture `bootStringValueOf`)
// ---------------------------------------------------------------------------

test("R5 L-2b querystring survives String.prototype.valueOf tampering", () => {
    const origValueOf = String.prototype.valueOf;
    let results;
    let bigErr;
    try {
        String.prototype.valueOf = () => "TAMPERED";
        results = [
            qs.unescape(new String("a%20b")),
            qs.unescapeBuffer(new String("a+b"), true),
            qs.unescape("a%20b"),
            qs.unescapeBuffer("a+b", true),
        ];
        try {
            qs.unescape(new String("a".repeat(20_000_000)));
        } catch (error) {
            bigErr = error;
        }
        String.prototype.valueOf = () => { throw new Error("TAMPERED"); };
        results.push(qs.unescape(new String("a%20b")));
        results.push(qs.unescapeBuffer(new String("a+b"), true));
    } finally {
        String.prototype.valueOf = origValueOf;
    }
    assert.deepEqual(results.map((r) => r.toString()), ["a b", "a b", "a b", "a b", "a b", "a b"]);
    assert.equal(bigErr?.code, "ERR_OUT_OF_RANGE");
});
