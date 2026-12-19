import test from "vael:test";
import assert from "node:assert/strict";
import { ReadableStreamBYOBRequest as NodeReadableStreamBYOBRequest } from "node:stream/web";
import { URLPattern as NodeURLPattern } from "node:url";
import urlDefault from "node:url";

const isTypeError = (err) => err instanceof TypeError;
const isTypeOrRangeError = (err) => err instanceof TypeError || err instanceof RangeError;
const tick = (ms = 20) => new Promise((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------
// ReadableStreamBYOBRequest
// ---------------------------------------------------------------------------

test("ReadableStreamBYOBRequest globals, module identity, and illegal construction", () => {
    assert.equal(typeof globalThis.ReadableStreamBYOBRequest, "function");
    assert.equal(globalThis.ReadableStreamBYOBRequest, ReadableStreamBYOBRequest);
    assert.equal(NodeReadableStreamBYOBRequest, ReadableStreamBYOBRequest);
    assert.equal(ReadableStreamBYOBRequest.name, "ReadableStreamBYOBRequest");
    assert.throws(() => new ReadableStreamBYOBRequest(), (err) => isTypeError(err) && /Illegal constructor/.test(err.message));
    assert.throws(() => ReadableStreamBYOBRequest(), isTypeError);
    assert.equal(Object.prototype.toString.call(Object.create(ReadableStreamBYOBRequest.prototype)), "[object ReadableStreamBYOBRequest]");
});

test("ReadableStreamBYOBRequest pull flow: stable identity, view, respond, double respond", async () => {
    let capturedRequest = null;
    let identityInPull = false;
    let sawView = null;
    const stream = new ReadableStream({
        type: "bytes",
        pull(controller) {
            const first = controller.byobRequest;
            if (!first) return;
            if (capturedRequest === null) {
                capturedRequest = first;
                sawView = first.view;
                identityInPull = controller.byobRequest === first;
                first.view.set([65, 66, 67]);
                first.respond(3);
            }
        },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(8);
    const result = await reader.read(view);
    assert.equal(identityInPull, true, "repeated byobRequest reads must return the same instance");
    assert.equal(capturedRequest instanceof ReadableStreamBYOBRequest, true);
    assert.equal(sawView, view, "request view must be the pending reader view");
    assert.equal(result.done, false);
    assert.deepEqual(Array.from(result.value), [65, 66, 67]);
    assert.equal(capturedRequest.view, null, "view must clear after respond");
    assert.throws(() => capturedRequest.respond(1), isTypeError);
    assert.throws(() => capturedRequest.respondWithNewView(new Uint8Array(1)), isTypeError);
    await reader.cancel("done").catch(() => {});
});

test("ReadableStreamBYOBRequest stable identity across reads and direct controller.respond invalidation", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(4);
    const pending = reader.read(view);
    pending.catch(() => {});
    await tick();
    const req1 = controller.byobRequest;
    const req2 = controller.byobRequest;
    assert.equal(req1 instanceof ReadableStreamBYOBRequest, true);
    assert.equal(req1, req2, "byobRequest must be a stable cached instance");
    assert.equal(req1.view, view);
    view.set([104, 105, 106]);
    controller.respond(3);
    const result = await pending;
    assert.deepEqual(Array.from(result.value), [104, 105, 106]);
    assert.equal(req1.view, null, "direct controller.respond must invalidate the cached request");
    assert.throws(() => req1.respond(1), isTypeError);
    assert.equal(controller.byobRequest, null);
    await reader.cancel("done").catch(() => {});
});

test("ReadableStreamBYOBRequest respondWithNewView transfers bytes and invalidates", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(4);
    const pending = reader.read(view);
    pending.catch(() => {});
    await tick();
    const req = controller.byobRequest;
    assert.equal(req.view, view);
    const newView = new Uint8Array(view.buffer, view.byteOffset, 2);
    newView.set([90, 91]);
    req.respondWithNewView(newView);
    const result = await pending;
    assert.equal(result.done, false);
    assert.deepEqual(Array.from(result.value), [90, 91]);
    assert.equal(req.view, null);
    assert.throws(() => req.respondWithNewView(newView), isTypeError);
    assert.throws(() => req.respond(1), isTypeError);
    await reader.cancel("done").catch(() => {});
});

test("ReadableStreamBYOBRequest direct controller.respondWithNewView invalidates cached request", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(4);
    const pending = reader.read(view);
    pending.catch(() => {});
    await tick();
    const req = controller.byobRequest;
    assert.equal(req.view, view);
    const newView = new Uint8Array(view.buffer, view.byteOffset, 2);
    newView.set([67, 68]);
    controller.respondWithNewView(newView);
    const result = await pending;
    assert.deepEqual(Array.from(result.value), [67, 68]);
    assert.equal(req.view, null);
    assert.throws(() => req.respond(1), isTypeError);
    await reader.cancel("done").catch(() => {});
});

test("ReadableStreamBYOBRequest forged receivers throw TypeError", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const pending = reader.read(new Uint8Array(4));
    pending.catch(() => {});
    await tick();
    const req = controller.byobRequest;
    assert.equal(req instanceof ReadableStreamBYOBRequest, true);
    const viewGet = Object.getOwnPropertyDescriptor(ReadableStreamBYOBRequest.prototype, "view").get;
    assert.throws(() => viewGet.call({}), isTypeError);
    assert.throws(() => viewGet.call(Object.create(ReadableStreamBYOBRequest.prototype)), isTypeError);
    assert.throws(() => Object.create(ReadableStreamBYOBRequest.prototype).view, isTypeError);
    assert.throws(() => ReadableStreamBYOBRequest.prototype.respond.call({}, 1), isTypeError);
    assert.throws(() => ReadableStreamBYOBRequest.prototype.respondWithNewView.call({}, new Uint8Array(1)), isTypeError);
    assert.throws(() => ReadableStreamBYOBRequest.prototype.respond.call(Object.create(ReadableStreamBYOBRequest.prototype), 1), isTypeError);
    assert.throws(
        () => controller.respond(0),
        (err) => isTypeError(err) && /only valid on a closed/.test(err.message),
        "respond(0) on an open stream must throw without consuming the pending view",
    );
    assert.equal(req.view.byteLength, 4, "pending view must survive a rejected respond(0)");
    controller.close();
    // close() preserves the pending BYOB request; respond(0) settles it.
    req.respond(0);
    const closedResult = await pending;
    assert.equal(closedResult.done, true);
    assert.equal(closedResult.value.byteLength, 0);
});

// ---------------------------------------------------------------------------
// URLPattern: construction, getters, matching
// ---------------------------------------------------------------------------

test("URLPattern global presence and node:url identity", () => {
    assert.equal(typeof globalThis.URLPattern, "function");
    assert.equal(globalThis.URLPattern, URLPattern);
    assert.equal(NodeURLPattern, URLPattern);
    assert.equal(urlDefault.URLPattern, URLPattern);
    assert.equal(URLPattern.name, "URLPattern");
    assert.equal(URLPattern.prototype[Symbol.toStringTag], "URLPattern");
    assert.equal(Object.prototype.toString.call(new URLPattern()), "[object URLPattern]");
    assert.throws(() => URLPattern({ pathname: "/x" }), isTypeError);
    assert.throws(() => URLPattern(), isTypeError);
});

test("URLPattern defaults are all wildcards", () => {
    for (const pattern of [new URLPattern(), new URLPattern({})]) {
        assert.equal(pattern.protocol, "*");
        assert.equal(pattern.username, "*");
        assert.equal(pattern.password, "*");
        assert.equal(pattern.hostname, "*");
        assert.equal(pattern.port, "*");
        assert.equal(pattern.pathname, "*");
        assert.equal(pattern.search, "*");
        assert.equal(pattern.hash, "*");
        assert.equal(pattern.hasRegExpGroups, false);
        assert.equal(pattern.test("https://user:pass@example.com:8443/a/b?q=1#h"), true);
        assert.equal(pattern.test(), true);
    }
});

test("URLPattern string constructor components and matching", () => {
    const pattern = new URLPattern("https://example.com/:category/*");
    assert.equal(pattern.protocol, "https");
    assert.equal(pattern.username, "*");
    assert.equal(pattern.password, "*");
    assert.equal(pattern.hostname, "example.com");
    assert.equal(pattern.port, "");
    assert.equal(pattern.pathname, "/:category/*");
    assert.equal(pattern.search, "*");
    assert.equal(pattern.hash, "*");
    assert.equal(pattern.hasRegExpGroups, false);
    assert.equal(pattern.test("https://example.com/products/"), true);
    assert.equal(pattern.test("https://example.com/blog/our-greatest-product-ever"), true);
    assert.equal(pattern.test("https://example.com/"), false);
    assert.equal(pattern.test("http://example.com/products/"), false);
    assert.equal(pattern.test("https://example.com:8443/blog/x"), false);
    const result = pattern.exec("https://example.com/blog/post-1");
    assert.deepEqual(result.inputs, ["https://example.com/blog/post-1"]);
    assert.equal(result.protocol.input, "https");
    assert.equal(result.pathname.groups.category, "blog");
    assert.equal(result.pathname.groups["0"], "post-1");
});

test("URLPattern relative string constructor resolves against baseURL", () => {
    const pattern = new URLPattern("../admin/*", "https://discussion.example/forum/?page=2");
    assert.equal(pattern.protocol, "https");
    assert.equal(pattern.hostname, "discussion.example");
    assert.equal(pattern.port, "");
    assert.equal(pattern.pathname, "/admin/*");
    assert.equal(pattern.search, "*");
    assert.equal(pattern.test("https://discussion.example/admin/"), true);
    assert.equal(pattern.test("https://discussion.example/forum/admin/"), false);

    const searchOnly = new URLPattern("?q=1", "https://example.com/foo#h");
    assert.equal(searchOnly.protocol, "https");
    assert.equal(searchOnly.hostname, "example.com");
    assert.equal(searchOnly.pathname, "/foo");
    assert.equal(searchOnly.search, "q=1");
    assert.equal(searchOnly.hash, "*");
});

test("URLPatternInit object constructor, baseURL inheritance, and relative pathname", () => {
    const pattern = new URLPattern({
        pathname: "/foo",
        baseURL: "https://user:pass@example.com:8443/bar?x=1#h",
    });
    assert.equal(pattern.protocol, "https");
    assert.equal(pattern.username, "*");
    assert.equal(pattern.password, "*");
    assert.equal(pattern.hostname, "example.com");
    assert.equal(pattern.port, "8443");
    assert.equal(pattern.pathname, "/foo");
    assert.equal(pattern.search, "*");
    assert.equal(pattern.hash, "*");

    const relative = new URLPattern({
        pathname: "rel/path",
        baseURL: "https://example.com/dir/page?x=1",
    });
    assert.equal(relative.pathname, "/dir/rel/path");
    assert.equal(relative.hostname, "example.com");
    assert.equal(relative.port, "");
    assert.equal(relative.search, "*");
});

test("URLPattern overloads: string+base+options, object+options, invalid combinations", () => {
    const withBase = new URLPattern("/Books/:id", "https://example.com", { ignoreCase: true });
    assert.equal(withBase.protocol, "https");
    assert.equal(withBase.test("https://example.com/books/42"), true);

    const withOptions = new URLPattern({ pathname: "/Books/:id" }, { ignoreCase: true });
    assert.equal(withOptions.test({ pathname: "/books/42" }), true);

    const stringOptions = new URLPattern("https://example.com/Books/:id", { ignoreCase: true });
    assert.equal(stringOptions.test("https://example.com/books/42"), true);

    assert.throws(() => new URLPattern({ pathname: "/foo" }, "https://example.com/"), isTypeError);
    assert.throws(() => new URLPattern({ pathname: "/foo" }, { ignoreCase: true }, {}), isTypeError);
    assert.throws(() => new URLPattern("/foo", "not a url"), isTypeError);
    assert.throws(() => new URLPattern("/foo"), isTypeError);
});

test("URLPattern ignoreCase applies to pathname and search", () => {
    const pathPattern = new URLPattern({ pathname: "/AbC/:id" }, { ignoreCase: true });
    assert.equal(pathPattern.test({ pathname: "/aBc/42" }), true);
    const pathSensitive = new URLPattern({ pathname: "/AbC/:id" });
    assert.equal(pathSensitive.test({ pathname: "/aBc/42" }), false);

    const searchPattern = new URLPattern({ search: "Q=ABC" }, { ignoreCase: true });
    assert.equal(searchPattern.test({ search: "q=abc" }), true);
    assert.equal(new URLPattern({ search: "Q=ABC" }).test({ search: "q=abc" }), false);
});

test("URLPattern getters for all components and hasRegExpGroups", () => {
    const pattern = new URLPattern({
        protocol: "https:",
        username: "user",
        password: "pass",
        hostname: "EXAMPLE.COM",
        port: "8443",
        pathname: "/a/../books/:id(\\d+)",
        search: "?q=1",
        hash: "#frag",
    });
    assert.equal(pattern.protocol, "https");
    assert.equal(pattern.username, "user");
    assert.equal(pattern.password, "pass");
    assert.equal(pattern.hostname, "example.com");
    assert.equal(pattern.port, "8443");
    assert.equal(pattern.pathname, "/books/:id(\\d+)");
    assert.equal(pattern.search, "q=1");
    assert.equal(pattern.hash, "frag");
    assert.equal(pattern.hasRegExpGroups, true);

    assert.equal(new URLPattern({ pathname: "/books/:id" }).hasRegExpGroups, false);
    assert.equal(new URLPattern({ pathname: "*" }).hasRegExpGroups, false);
    assert.equal(new URLPattern({ pathname: "/files/:name*" }).hasRegExpGroups, false);
    assert.equal(new URLPattern({ pathname: "/(\\d+)" }).hasRegExpGroups, true);
    assert.equal(new URLPattern({ pathname: "/:id(\\d+)" }).hasRegExpGroups, true);
});

test("URLPattern named, custom, unnamed, and wildcard groups in exec", () => {
    const named = new URLPattern({ pathname: "/:product/:user/:action" });
    const namedResult = named.exec({ pathname: "/store/wanderview/view" });
    assert.equal(namedResult.pathname.input, "/store/wanderview/view");
    assert.deepEqual(namedResult.pathname.groups, { product: "store", user: "wanderview", action: "view" });

    const custom = new URLPattern({ pathname: "/blog/:year(\\d+)/:month(\\d+)" });
    assert.equal(custom.hasRegExpGroups, true);
    assert.equal(custom.test({ pathname: "/blog/2012/02" }), true);
    assert.equal(custom.test({ pathname: "/blog/abcd/02" }), false);
    assert.deepEqual(custom.exec({ pathname: "/blog/2012/02" }).pathname.groups, { year: "2012", month: "02" });

    const unnamed = new URLPattern({ pathname: "/(\\d+)-([a-z]+)" });
    assert.deepEqual(unnamed.exec({ pathname: "/123-abc" }).pathname.groups, { "0": "123", "1": "abc" });

    const wildcard = new URLPattern({ pathname: "/docs/*" });
    assert.deepEqual(wildcard.exec({ pathname: "/docs/a/b/c" }).pathname.groups, { "0": "a/b/c" });

    const hostWildcard = new URLPattern({ hostname: "*.example.com" });
    assert.deepEqual(hostWildcard.exec("https://cdn.example.com/").hostname.groups, { "0": "cdn" });
    assert.equal(hostWildcard.test("https://example.com/"), false);
});

test("URLPattern optional and repeating groups", () => {
    const optional = new URLPattern({ pathname: "/products/:id?" });
    assert.equal(optional.test({ pathname: "/products" }), true);
    assert.equal(optional.test({ pathname: "/products/2" }), true);
    assert.equal(optional.test({ pathname: "/products/" }), false);
    const absent = optional.exec({ pathname: "/products" });
    assert.equal(Object.prototype.hasOwnProperty.call(absent.pathname.groups, "id"), true);
    assert.equal(absent.pathname.groups.id, undefined);
    assert.equal(optional.exec({ pathname: "/products/2" }).pathname.groups.id, "2");

    const zeroOrMore = new URLPattern({ pathname: "/files/:name*" });
    assert.equal(zeroOrMore.test({ pathname: "/files/a/b/c" }), true);
    assert.equal(zeroOrMore.exec({ pathname: "/files/a/b/c" }).pathname.groups.name, "a/b/c");

    const oneOrMore = new URLPattern({ pathname: "/files/:name+" });
    assert.equal(oneOrMore.test({ pathname: "/files" }), false);
    assert.equal(oneOrMore.exec({ pathname: "/files/a/b" }).pathname.groups.name, "a/b");

    const grouped = new URLPattern({ pathname: "/foo{/:id}?/bar" });
    assert.equal(grouped.test({ pathname: "/foo/bar" }), true);
    assert.equal(grouped.test({ pathname: "/foo/123/bar" }), true);
    assert.equal(grouped.exec({ pathname: "/foo/bar" }).pathname.groups.id, undefined);
    assert.equal(grouped.exec({ pathname: "/foo/123/bar" }).pathname.groups.id, "123");

    const hostGrouped = new URLPattern({ hostname: "{*.}?example.com" });
    assert.equal(hostGrouped.hostname, "{*.}?example.com");
    assert.equal(hostGrouped.test("https://example.com/"), true);
    assert.equal(hostGrouped.test("https://a.example.com/"), true);
    assert.equal(hostGrouped.exec("https://example.com/").hostname.groups["0"], undefined);
    assert.equal(hostGrouped.exec("https://a.example.com/").hostname.groups["0"], "a");
});

test("URLPattern default port normalization", () => {
    const fromString = new URLPattern("https://example.com:443/");
    assert.equal(fromString.port, "");
    assert.equal(fromString.test("https://example.com/"), true);
    assert.equal(fromString.test("https://example.com:443/"), true);
    assert.equal(fromString.test("https://example.com:8443/"), false);

    const fromObject = new URLPattern({ protocol: "https", hostname: "example.com", port: "443" });
    assert.equal(fromObject.port, "");
    assert.equal(fromObject.test("https://example.com/"), true);

    const httpObject = new URLPattern({ protocol: "http:", port: "80" });
    assert.equal(httpObject.port, "");

    const anyPort = new URLPattern("https://example.com:*/");
    assert.equal(anyPort.port, "*");
    assert.equal(anyPort.test("https://example.com:8443/"), true);
});

test("URLPattern IPv6 hostname patterns", () => {
    const escaped = new URLPattern({ hostname: "[\\:\\:1]", pathname: "/" });
    assert.equal(escaped.hostname, "[\\:\\:1]");
    assert.equal(escaped.test("https://[::1]/"), true);
    assert.equal(escaped.test("https://[::2]/"), false);

    const plain = new URLPattern({ hostname: "[::1]", pathname: "/" });
    assert.equal(plain.test("https://[::1]/"), true);

    const fromString = new URLPattern("https://[2001:DB8::1]/foo");
    assert.equal(fromString.test("https://[2001:db8::1]/foo"), true);
    assert.equal(fromString.test("https://[2001:db8::2]/foo"), false);
});

test("URLPattern search and hash matching", () => {
    const pattern = new URLPattern("https://example.com/path?q=:query#section-:n(\\d+)");
    assert.equal(pattern.search, "q=:query");
    assert.equal(pattern.hash, "section-:n(\\d+)");
    const result = pattern.exec("https://example.com/path?q=hello#section-42");
    assert.equal(result.search.input, "q=hello");
    assert.equal(result.search.groups.query, "hello");
    assert.equal(result.hash.input, "section-42");
    assert.equal(result.hash.groups.n, "42");
    assert.equal(pattern.test("https://example.com/path?q=hello"), false);

    const objectPattern = new URLPattern({ search: "?a=1", hash: "#top" });
    assert.equal(objectPattern.search, "a=1");
    assert.equal(objectPattern.hash, "top");
    assert.equal(objectPattern.test({ search: "a=1", hash: "top" }), true);
});

test("URLPattern exec result shape, inputs identity, and null cases", () => {
    const pattern = new URLPattern({ protocol: "https", hostname: "example.com", pathname: "/books/:id" });
    const input = { protocol: "https", hostname: "example.com", pathname: "/books/42" };
    const result = pattern.exec(input);
    assert.equal(result.inputs.length, 1);
    assert.equal(result.inputs[0], input);
    assert.equal(result.protocol.input, "https");
    assert.equal(result.hostname.input, "example.com");
    assert.equal(result.pathname.input, "/books/42");
    assert.equal(result.pathname.groups.id, "42");
    assert.equal(result.port.input, "");
    assert.equal(result.search.input, "");

    const withBase = pattern.exec("/books/42", "https://example.com");
    assert.deepEqual(withBase.inputs, ["/books/42", "https://example.com"]);
    assert.equal(withBase.pathname.groups.id, "42");

    assert.equal(pattern.exec("https://other.example/books/42"), null);
    assert.equal(pattern.exec("/books/42"), null);
    assert.equal(pattern.test("/books/42"), false);
    assert.equal(pattern.test("not a url"), false);
    assert.throws(() => pattern.exec({ pathname: "/books/42" }, "https://example.com"), isTypeError);
    assert.throws(() => pattern.test({ pathname: "/books/42" }, "https://example.com"), isTypeError);

    const urlInput = new URL("https://example.com/books/42");
    assert.equal(pattern.test(urlInput), true);
    const urlResult = pattern.exec(urlInput);
    assert.equal(urlResult.inputs[0], urlInput);
    assert.equal(urlResult.pathname.groups.id, "42");
});

test("URLPattern custom regex constructs compile and match through the NFA", () => {
    const cases = [
        [{ pathname: "/:x([a-z]+)" }, { pathname: "/abc" }, true],
        [{ pathname: "/:x([a-z]+)" }, { pathname: "/ab1" }, false],
        [{ pathname: "/:x([^0-9]+)" }, { pathname: "/abc" }, true],
        [{ pathname: "/:x(\\d+)" }, { pathname: "/123" }, true],
        [{ pathname: "/:x(\\w+)" }, { pathname: "/a_1" }, true],
        [{ pathname: "/:x(\\s+)" }, { search: "  " }, false],
        [{ search: ":x(\\S+)" }, { search: "abc" }, true],
        [{ pathname: "/:x(a{2,3})" }, { pathname: "/aa" }, true],
        [{ pathname: "/:x(a{2,3})" }, { pathname: "/a" }, false],
        [{ pathname: "/:x(a{2,})" }, { pathname: "/aaaaa" }, true],
        [{ pathname: "/:x(a+?)" }, { pathname: "/aaa" }, true],
        [{ pathname: "/:x(cat|dog)" }, { pathname: "/dog" }, true],
        [{ pathname: "/:x((?:ab)+)" }, { pathname: "/abab" }, true],
        [{ pathname: "/:x(\\x41+)" }, { pathname: "/AAA" }, true],
        [{ pathname: "/:x(\\u{61}+)" }, { pathname: "/aaa" }, true],
        [{ pathname: "/:x(.+)" }, { pathname: "/a/b" }, true],
        [{ search: ":x(^a+$)" }, { search: "aaa" }, true],
        [{ search: ":x(^a+$)" }, { search: "aba" }, false],
    ];
    for (const [init, input, expected] of cases) {
        assert.equal(new URLPattern(init).test(input), expected, JSON.stringify([init, input]));
    }
    const lazy = new URLPattern({ pathname: "/:x(a+?)" });
    assert.equal(lazy.exec({ pathname: "/aaa" }).pathname.groups.x, "aaa");
});

test("URLPattern __proto__ named group is an own property and does not pollute", () => {
    const pattern = new URLPattern({ pathname: "/:__proto__" });
    const result = pattern.exec({ pathname: "/polluted-value" });
    const groups = result.pathname.groups;
    assert.equal(Object.prototype.hasOwnProperty.call(groups, "__proto__"), true);
    assert.equal(groups["__proto__"], "polluted-value");
    assert.equal(Object.getPrototypeOf(groups), Object.prototype);
    assert.equal({}.pollutedValue, undefined);
    assert.equal(Object.prototype.pollutedValue, undefined);
});

test("URLPattern forged receivers and readonly getters throw TypeError", () => {
    const pattern = new URLPattern({ pathname: "/x/:id" });
    for (const field of ["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash", "hasRegExpGroups"]) {
        const desc = Object.getOwnPropertyDescriptor(URLPattern.prototype, field);
        assert.equal(typeof desc.get, "function", field);
        assert.equal(desc.set, undefined, field);
        assert.equal(desc.enumerable, true, field);
        assert.throws(() => desc.get.call({}), isTypeError);
        assert.throws(() => desc.get.call(Object.create(URLPattern.prototype)), isTypeError);
    }
    assert.throws(() => {
        pattern.pathname = "/mutated";
    }, isTypeError);
    assert.equal(pattern.pathname, "/x/:id");
    assert.throws(() => URLPattern.prototype.test.call({}), isTypeError);
    assert.throws(() => URLPattern.prototype.exec.call(Object.create(URLPattern.prototype)), isTypeError);
    assert.throws(() => URLPattern.prototype.test.call(Object.create(URLPattern.prototype)), isTypeError);
});

test("URLPattern invalid patterns, duplicate groups, lookaround, and backreferences throw", () => {
    const invalid = [
        () => new URLPattern({ pathname: "/:id/:id" }),
        () => new URLPattern({ pathname: "/:x(a(?=b))" }),
        () => new URLPattern({ pathname: "/:x(a(?!b))" }),
        () => new URLPattern({ pathname: "/:x((?<=a)b)" }),
        () => new URLPattern({ pathname: "/:x((?<!a)b)" }),
        () => new URLPattern({ pathname: "/:x(a\\1)" }),
        () => new URLPattern({ pathname: "/:x(a\\k<name>)" }),
        () => new URLPattern({ pathname: "/:x(\\p{L}+)" }),
        () => new URLPattern({ pathname: "/:123abc" }),
        () => new URLPattern({ pathname: "/:" }),
        () => new URLPattern({ pathname: "/:x(a" }),
        () => new URLPattern({ pathname: "/:x([a" }),
        () => new URLPattern({ pathname: "/:x(a{3,2})" }),
        () => new URLPattern({ pathname: "/:x(a{2,1})" }),
        () => new URLPattern({ pathname: "/:x(*)" }),
        () => new URLPattern({ hostname: "exam ple.com" }),
        () => new URLPattern({ pathname: "/foo", baseURL: "not a url" }),
        () => new URLPattern({ pathname: Symbol("s") }),
    ];
    for (const make of invalid) {
        assert.throws(make, isTypeError);
    }
});

test("URLPattern resource bounds fail closed", () => {
    assert.throws(() => new URLPattern({ pathname: "/" + "a".repeat(9000) }), isTypeOrRangeError);
    assert.throws(() => new URLPattern("https://example.com/" + "a".repeat(9000)), isTypeOrRangeError);
    assert.throws(() => new URLPattern({ pathname: "/:x(a{0,100000})" }), isTypeOrRangeError);
    assert.throws(() => new URLPattern({ pathname: "/:x(a{257})" }), isTypeOrRangeError);
    assert.throws(() => new URLPattern({ pathname: "/:x((?:a{256}){256})" }), isTypeOrRangeError);
    const manyGroups = "/" + Array.from({ length: 257 }, (_, i) => `:g${i}`).join("/");
    assert.throws(() => new URLPattern({ pathname: manyGroups }), isTypeOrRangeError);
    const pattern = new URLPattern({ pathname: "/:rest(.*)" });
    assert.throws(() => pattern.test({ pathname: "/" + "a".repeat(70000) }), isTypeOrRangeError);
    assert.throws(() => pattern.exec({ pathname: "/" + "a".repeat(70000) }), isTypeOrRangeError);
});

test("URLPattern ReDoS torture patterns complete in linear time", () => {
    const pathPattern = new URLPattern({ pathname: "/(a+)+b" });
    assert.equal(pathPattern.test({ pathname: "/aaab" }), true);
    const startedPath = Date.now();
    assert.equal(pathPattern.test({ pathname: "/" + "a".repeat(2000) + "!" }), false);
    const elapsedPath = Date.now() - startedPath;
    assert.equal(elapsedPath < 50, true, `path ReDoS took ${elapsedPath}ms`);

    const searchPattern = new URLPattern({ search: "(a+)+b" });
    assert.equal(searchPattern.test({ search: "aaab" }), true);
    const startedSearch = Date.now();
    assert.equal(searchPattern.test({ search: "a".repeat(2000) + "!" }), false);
    const elapsedSearch = Date.now() - startedSearch;
    assert.equal(elapsedSearch < 50, true, `search ReDoS took ${elapsedSearch}ms`);

    const nested = new URLPattern({ pathname: "/:x((?:a+)+$)" });
    const startedNested = Date.now();
    assert.equal(nested.test({ pathname: "/" + "a".repeat(2000) + "!" }), false);
    assert.equal(Date.now() - startedNested < 50, true);
});

test("BYOB respond(0) on an open stream throws TypeError and leaves byobRequest intact", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(4);
    const pending = reader.read(view);
    pending.catch(() => {});
    await tick();
    const req = controller.byobRequest;
    assert.equal(req.view, view);
    view.set([65, 66, 67, 68]);
    assert.throws(
        () => req.respond(0),
        (err) => isTypeError(err) && /respond\(0\) is only valid on a closed/.test(err.message),
    );
    assert.equal(req.view, view, "respond(0) on open stream must not clear the request view");
    assert.equal(controller.byobRequest, req, "respond(0) on open stream must keep the same request");
    assert.throws(
        () => controller.respond(0),
        (err) => isTypeError(err) && /respond\(0\) is only valid on a closed/.test(err.message),
    );
    assert.equal(req.view, view);
    req.respond(2);
    const result = await pending;
    assert.equal(result.done, false);
    assert.deepEqual(Array.from(result.value), [65, 66]);
    assert.equal(req.view, null);
    await reader.cancel("done").catch(() => {});
});

test("BYOB respond(0) succeeds on a closed stream; respond(n>0) on closed throws before consuming pending", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    await tick();
    controller.close();
    const view = new Uint8Array(4);
    const pending = reader.read(view);
    pending.catch(() => {});
    const req = controller.byobRequest;
    assert.equal(req !== null && req.view, view, "closed-stream read must expose its pending view synchronously");
    assert.throws(
        () => req.respond(1),
        (err) => isTypeError(err) && /closed/.test(err.message),
    );
    assert.equal(req.view, view, "closed-stream respond(n>0) must throw before removing the pending view");
    req.respond(0);
    assert.equal(req.view, null);
    const result = await pending;
    assert.equal(result.done, true);
    assert.equal(result.value.byteLength, 0);
});

test("BYOB controller.close() preserves pending request for req.respond(0) (Node.js sequence); public respond is 1-arg", async () => {
    let c;
    const s = new ReadableStream({ type: "bytes", start(x) { c = x; } });
    const r = s.getReader({ mode: "byob" });
    const p = r.read(new Uint8Array(4));
    p.catch(() => {});
    await tick();
    const q = c.byobRequest;
    assert.equal(q !== null && q.view.byteLength, 4);
    // Public controller/request methods are strictly 1-arg: the
    // expected-view/request-state plumbing is closure-private.
    assert.equal(c.respond.length, 1);
    assert.equal(c.respondWithNewView.length, 1);
    assert.equal(ReadableStreamBYOBRequest.prototype.respond.length, 1);
    assert.equal(ReadableStreamBYOBRequest.prototype.respondWithNewView.length, 1);
    c.close();
    assert.equal(q.view.byteLength, 4, "close() must preserve the active BYOB request view");
    await tick();
    assert.equal(q.view.byteLength, 4, "pending BYOB request must survive close() across ticks");
    assert.equal(c.byobRequest, q);
    assert.throws(
        () => q.respond(2),
        (err) => isTypeError(err) && /closed/.test(err.message),
        "respond(n>0) after close() must throw TypeError",
    );
    assert.equal(q.view.byteLength, 4, "failed respond(n>0) after close() must not consume the pending view");
    assert.throws(
        () => c.respond(1),
        (err) => isTypeError(err) && /closed/.test(err.message),
    );
    assert.equal(q.view.byteLength, 4);
    q.respond(0);
    assert.equal(q.view, null);
    const result = await p;
    assert.equal(result.done, true);
    assert.equal(result.value.byteLength, 0);
    await r.closed;
});

test("BYOB respondWithNewView rejects unrelated buffers and snapshots resizable buffers", async () => {
    let controller1 = null;
    const stream1 = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller1 = ctrl; },
    });
    const reader1 = stream1.getReader({ mode: "byob" });
    const view1 = new Uint8Array(4);
    const pending1 = reader1.read(view1);
    pending1.catch(() => {});
    await tick();
    const req1 = controller1.byobRequest;
    assert.equal(req1.view, view1);
    assert.throws(
        () => req1.respondWithNewView(new Uint8Array([9, 9])),
        (err) => isTypeError(err) && /buffer/.test(err.message),
    );
    assert.throws(
        () => controller1.respondWithNewView(new Uint8Array([9])),
        (err) => isTypeError(err) && /buffer/.test(err.message),
    );
    assert.equal(req1.view, view1, "rejected respondWithNewView must leave the request intact");
    assert.equal(controller1.byobRequest, req1);
    const okView = new Uint8Array(view1.buffer, 0, 2);
    okView.set([65, 66]);
    req1.respondWithNewView(okView);
    const result1 = await pending1;
    assert.equal(result1.done, false);
    assert.deepEqual(Array.from(result1.value), [65, 66]);
    await reader1.cancel("done").catch(() => {});

    let controller2 = null;
    const stream2 = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller2 = ctrl; },
    });
    const reader2 = stream2.getReader({ mode: "byob" });
    const rab = new ArrayBuffer(8, { maxByteLength: 16 });
    const pendingView = new Uint8Array(rab);
    pendingView.set([1, 2, 3, 4, 5, 6, 7, 8]);
    const pending2 = reader2.read(pendingView);
    pending2.catch(() => {});
    await tick();
    const req2 = controller2.byobRequest;
    assert.equal(req2.view, pendingView);
    const trackingView = new Uint8Array(rab, 0);
    req2.respondWithNewView(trackingView);
    rab.resize(16);
    new Uint8Array(rab, 8, 8).fill(0xff);
    const result2 = await pending2;
    assert.equal(result2.done, false);
    assert.equal(result2.value.byteLength, 8, "snapshot must fix the responded byte length before resize");
    assert.deepEqual(Array.from(result2.value), [1, 2, 3, 4, 5, 6, 7, 8]);
    await reader2.cancel("done").catch(() => {});
});

test("BYOB respond re-entrant valueOf fails closed without consuming the next view", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const view1 = new Uint8Array(4);
    const view2 = new Uint8Array(4);
    const pending1 = reader.read(view1);
    pending1.catch(() => {});
    const pending2 = reader.read(view2);
    pending2.catch(() => {});
    await tick();
    const req1 = controller.byobRequest;
    assert.equal(req1.view, view1);
    view1.set([65, 66]);
    assert.throws(
        () => req1.respond({
            valueOf() {
                req1.respond(1);
                return 2;
            },
        }),
        isTypeError,
        "outer respond must fail after re-entrant inner respond consumed view1",
    );
    assert.equal(req1.view, null);
    const result1 = await pending1;
    assert.equal(result1.done, false);
    assert.deepEqual(Array.from(result1.value), [65]);
    await tick();
    const req2 = controller.byobRequest;
    assert.equal(req2 !== null && req2.view, view2, "outer respond must not consume view2");
    assert.notEqual(req2, req1);
    view2.set([66, 67]);
    req2.respond(2);
    const result2 = await pending2;
    assert.equal(result2.done, false);
    assert.deepEqual(Array.from(result2.value), [66, 67]);
    await reader.cancel("done").catch(() => {});
});

test("BYOB byobRequest getter throws TypeError on forged receivers", async () => {
    let controller = null;
    const stream = new ReadableStream({
        type: "bytes",
        start(ctrl) { controller = ctrl; },
    });
    const reader = stream.getReader({ mode: "byob" });
    const pending = reader.read(new Uint8Array(4));
    pending.catch(() => {});
    await tick();
    const proto = Object.getPrototypeOf(controller);
    const desc = Object.getOwnPropertyDescriptor(proto, "byobRequest");
    assert.equal(typeof desc.get, "function");
    assert.throws(() => desc.get.call({}), isTypeError);
    assert.throws(() => desc.get.call(Object.create(proto)), isTypeError);
    assert.throws(() => desc.get.call(Object.create(Object.getPrototypeOf(proto))), isTypeError);
    const req = controller.byobRequest;
    assert.equal(req.view.byteLength, 4, "legitimate receiver must still expose the pending request");
    req.view.set([7]);
    req.respond(1);
    const result = await pending;
    assert.deepEqual(Array.from(result.value), [7]);
    await reader.cancel("done").catch(() => {});
});

test("URLPattern OP_CLASS range and compiled-work budgets fail closed fast", () => {
    const isRangeError = (err) => err instanceof RangeError;
    assert.throws(
        () => new URLPattern({ pathname: `/:x([${"a-b".repeat(129)}])` }),
        isRangeError,
        "a class with more than 128 ranges must be rejected",
    );
    assert.throws(
        () => new URLPattern({ pathname: `/:x([${"a-b".repeat(100)}]{200})` }),
        (err) => isRangeError(err) && /work budget/.test(err.message),
        "duplicated OP_CLASS emission must charge the compiled-work budget",
    );
    const hex2 = (n) => n.toString(16).padStart(2, "0");
    const pairRanges = [];
    for (let code = 0x20; code <= 0x7c; code += 2) {
        pairRanges.push(`\\x${hex2(code)}-\\x${hex2(code + 1)}`);
    }
    pairRanges.push("\\x7e-\\x7f");
    const stepPattern = new URLPattern({ search: `:x([${pairRanges.join("")}]+)!` });
    const started = Date.now();
    assert.throws(
        () => stepPattern.test({ search: "~".repeat(40000) }),
        (err) => isRangeError(err) && /step budget/.test(err.message),
        "pathological class scanning must stop at the per-match step budget",
    );
    assert.equal(Date.now() - started < 10000, true, "step-budget rejection must be fast (debug QuickJS is slower than V8)");
    const normal = new URLPattern({ pathname: "/:rest(.*)" });
    assert.equal(normal.test({ pathname: "/" + "a".repeat(60000) }), true, "normal 60 KiB match stays within budget");
    assert.equal(new URLPattern({ pathname: "/:x([a-z]+)" }, { ignoreCase: true }).test({ pathname: "/ABC" }), true);
    assert.equal(new URLPattern({ pathname: "/:x([A-Z]+)" }, { ignoreCase: true }).test({ pathname: "/abc" }), true);
});

test("URLPattern empty nested subclasses are charged at classMatches entry and hit the step cap fast", () => {
    const isRangeError = (err) => err instanceof RangeError;
    // 127 empty nested `[]` subclasses contribute no ranges/preds to
    // charge against; each recursive classMatches() entry must charge.
    // (48 cheap hex ranges ride along so the cap is reached in well
    // under 50ms on V8; debug QuickJS needs the wider bound used by
    // the step-budget test above.)
    const hex2 = (n) => n.toString(16).padStart(2, "0");
    const plainRanges = [];
    for (let code = 0x00; code <= 0x5e; code += 2) {
        plainRanges.push(`\\x${hex2(code)}-\\x${hex2(code + 1)}`);
    }
    const nestedEmpty = new URLPattern({ pathname: "/:x(.*[" + "[]".repeat(127) + plainRanges.join("") + "a])" });
    assert.equal(nestedEmpty.test({ pathname: "/a" }), true);
    assert.equal(nestedEmpty.test({ pathname: "/b" }), false);
    const started = Date.now();
    assert.throws(
        () => nestedEmpty.test({ pathname: "/" + "b".repeat(60000) }),
        (err) => isRangeError(err) && /step budget/.test(err.message),
        "empty nested subclasses against a 64 KiB-class string must hit the per-match step cap",
    );
    const elapsed = Date.now() - started;
    assert.equal(elapsed < 10000, true, `empty-subclass step-cap rejection took ${elapsed}ms`);
});

test("URLPattern deep group and class nesting is rejected cleanly without stack overflow", () => {
    const cleanRangeError = (err) => err instanceof RangeError && /nesting exceeds maximum depth/.test(err.message);
    const deep40 = "(?:".repeat(40) + "a" + ")*".repeat(40);
    assert.throws(() => new URLPattern({ pathname: `/:x(${deep40})` }), cleanRangeError);
    const deepClass = "[".repeat(20) + "a" + "]".repeat(20);
    assert.throws(() => new URLPattern({ pathname: `/:x(${deepClass})` }), cleanRangeError);
    const groups32WithClass = "(?:".repeat(32) + "[a]" + ")".repeat(32);
    assert.throws(
        () => new URLPattern({ pathname: `/:x(${groups32WithClass})` }),
        cleanRangeError,
        "the outermost '[' must count toward regex depth (32 groups + class = 33)",
    );
    const groups31WithClass = "(?:".repeat(31) + "[a]" + ")".repeat(31);
    assert.equal(new URLPattern({ pathname: `/:x(${groups31WithClass})` }).test({ pathname: "/a" }), true);
    const rep32 = "(?:".repeat(32) + "a" + ")*".repeat(32);
    const repPattern = new URLPattern({ pathname: `/:x(${rep32})` });
    assert.equal(repPattern.test({ pathname: "/" }), true, "32 nested repetition groups compile within the depth guard");
});

test("URLPattern authority confusion canonicalizers reject delimiters", () => {
    assert.throws(() => new URLPattern({ protocol: "https://evil.com/#" }), isTypeError);
    assert.throws(() => new URLPattern({ protocol: "https\\:\\/\\/evil.com\\/#" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "attacker:pass@example.com" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "attacker\\:pass@example.com" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "example.com:8443" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "example.com\\:8443" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "example.com/evil" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "example.com?evil" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "[:::1]" }), isTypeError);
    assert.throws(() => new URLPattern({ hostname: "[::1" }), isTypeError);
    const compressed = new URLPattern({ hostname: "[2001:0db8::0001]", pathname: "/" });
    assert.equal(compressed.test("https://[2001:db8::1]/"), true);
    assert.equal(compressed.test("https://[2001:0db8:0000:0000:0000:0000:0000:0001]/"), true);
    assert.equal(compressed.test("https://[2001:db8::2]/"), false);
    const ipv6Group = new URLPattern({ hostname: "[2001:db8::{*}]", pathname: "/" });
    assert.equal(ipv6Group.test("https://[2001:db8::1]/"), true);
    assert.equal(ipv6Group.exec("https://[2001:db8::1]/").hostname.groups["0"], "1");
});

test("URLPattern IPv6 hostname match inputs canonicalize; trailing junk after ']' is rejected", () => {
    assert.equal(new URLPattern({ hostname: "[::1]" }).test({ hostname: "[::1]" }), true);
    assert.equal(
        new URLPattern("https://[2001:db8::1]/").test({ hostname: "[2001:0db8::0001]", protocol: "https", pathname: "/" }),
        true,
    );
    // Without `::` the literal is not a valid IPv6 address and must not match.
    assert.equal(
        new URLPattern("https://[2001:db8::1]/").test({ hostname: "[2001:0db8:0001]", protocol: "https", pathname: "/" }),
        false,
    );
    for (const bad of ["[::1]:443", "[:::1]:", "[::1]a"]) {
        assert.throws(() => new URLPattern({ hostname: bad }), isTypeError, `hostname pattern ${bad} must throw`);
    }
    assert.equal(new URLPattern({ hostname: "[::1]" }).test({ hostname: "[::1]a" }), false);
    assert.equal(new URLPattern({ hostname: "[::1]" }).test({ hostname: "[::1]:443" }), false);
});

test("URLPattern unclosed bracketed IPv6 hostname match inputs fail closed", () => {
    const anyHostname = new URLPattern({ hostname: "*" });
    for (const s of ["[::1", "[:::1", "[abcd", "["]) {
        assert.equal(anyHostname.test({ hostname: s }), false, `hostname ${JSON.stringify(s)} must not match`);
    }
    assert.equal(anyHostname.test({ hostname: "[::1]" }), true);
});

test("URLPattern aggregate component budgets fail closed", () => {
    const isRangeError = (err) => err instanceof RangeError;
    const groupSeries = (prefix, count) => "/" + Array.from({ length: count }, (_, i) => `:${prefix}${i}`).join("/");
    assert.throws(
        () => new URLPattern({ pathname: groupSeries("g", 150), search: groupSeries("h", 150) }),
        isRangeError,
        "aggregate groups across components must be capped",
    );
    const heavy = ":x((?:a{256}){12})";
    assert.throws(
        () => new URLPattern({ pathname: "/" + heavy, search: heavy, hash: heavy }),
        isRangeError,
        "aggregate NFA states across components must be capped",
    );
    const anyPattern = new URLPattern();
    assert.throws(
        () => anyPattern.test({
            pathname: "/" + "a".repeat(25000),
            search: "b".repeat(25000),
            hash: "c".repeat(25000),
        }),
        isRangeError,
        "aggregate match input length across components must be capped",
    );
});

test("URLPattern prototype pollution via [] and URL objects does not leak; port newline normalized", () => {
    const pollutedKeys = ["ignoreCase", "protocol"];
    for (const key of pollutedKeys) {
        Object.defineProperty(Object.prototype, key, {
            value: key === "ignoreCase" ? true : "polluted-scheme",
            configurable: true,
            writable: true,
        });
    }
    try {
        const fromArray = new URLPattern([]);
        assert.equal(fromArray.protocol, "*");
        assert.equal(fromArray.pathname, "*");
        const fromObjectPrototype = new URLPattern(Object.prototype);
        assert.equal(fromObjectPrototype.protocol, "*");
        const arrayOpts = new URLPattern({ pathname: "/AbC" }, []);
        assert.equal(arrayOpts.test({ pathname: "/abc" }), false, "polluted ignoreCase via [] must not leak");
        assert.equal(arrayOpts.test({ pathname: "/AbC" }), true);
        const urlOpts = new URLPattern({ pathname: "/AbC" }, new URL("https://example.com/"));
        assert.equal(urlOpts.test({ pathname: "/abc" }), false, "polluted ignoreCase via URL options must not leak");
        assert.equal(urlOpts.test({ pathname: "/AbC" }), true);
        const fromUrl = new URLPattern(new URL("https://example.com/Foo"));
        assert.equal(fromUrl.protocol, "https");
        assert.equal(fromUrl.pathname, "/Foo");
    } finally {
        for (const key of pollutedKeys) delete Object.prototype[key];
    }
    for (const suffix of ["\n", "\t", "\r\n", "\r"]) {
        const httpsPattern = new URLPattern({ protocol: "https", hostname: "example.com", port: `443${suffix}` });
        assert.equal(httpsPattern.port, "", `port "443${JSON.stringify(suffix)}" must normalize to the default-port empty string`);
        assert.equal(httpsPattern.test("https://example.com/"), true);
    }
    const nonDefault = new URLPattern({ protocol: "https", hostname: "example.com", port: "8443\n" });
    assert.equal(nonDefault.port, "8443");
});

test("URLPattern oversized inputs are rejected by length before sanitization scans", () => {
    const isRangeError = (err) => err instanceof RangeError;
    assert.throws(
        () => new URLPattern("/x", "https://example.com/" + "\ud800".repeat(70000)),
        isRangeError,
        "oversized baseURL string argument must fail by length first",
    );
    const pattern = new URLPattern({ pathname: "/x" });
    assert.throws(
        () => pattern.test("/" + "\ud800".repeat(70000), "https://example.com"),
        isRangeError,
        "oversized match string input must fail by length first",
    );
    assert.throws(
        () => pattern.test({ pathname: "/" + "a".repeat(70000) }),
        isRangeError,
    );
});

test("URLPattern constructor overloads implement the strict WHATWG shapes", () => {
    assert.equal(
        new URLPattern("https://example.com/Books/:id", { ignoreCase: true }).test("https://example.com/books/42"),
        true,
    );
    assert.equal(new URLPattern("https://example.com/:x", undefined).test("https://example.com/a"), true);
    assert.throws(() => new URLPattern("https://example.com/:x", undefined, { ignoreCase: true }), isTypeError);
    assert.throws(() => new URLPattern({ pathname: "/a" }, "https://example.com"), isTypeError);
    assert.throws(() => new URLPattern({ pathname: "/a" }, undefined, { ignoreCase: true }), isTypeError);
    assert.throws(() => new URLPattern("https://example.com/:x", "https://example.com", { ignoreCase: true }, {}), isTypeError);
    assert.throws(() => new URLPattern("/x", 42), isTypeError);
    assert.throws(() => new URLPattern("/x", 42, {}), isTypeError);
});

test("URLPattern and BYOBRequest resist prototype pollution", async () => {
    const pollutedKeys = ["protocol", "hostname", "pathname", "search", "ignoreCase", "view"];
    for (const key of pollutedKeys) {
        Object.defineProperty(Object.prototype, key, {
            value: key === "ignoreCase" ? true : "polluted-value",
            configurable: true,
            writable: true,
        });
    }
    let setterObserved = null;
    try {
        const defaultPattern = new URLPattern();
        assert.equal(defaultPattern.protocol, "*");
        assert.equal(defaultPattern.hostname, "*");
        assert.equal(defaultPattern.pathname, "*");
        const objectPattern = new URLPattern({});
        assert.equal(objectPattern.pathname, "*");
        const explicit = new URLPattern({ pathname: "/AbC" }, {});
        assert.equal(explicit.test({ pathname: "/abc" }), false, "polluted ignoreCase must not enable case folding");
        assert.equal(explicit.test({ pathname: "/AbC" }), true);
        const matched = new URLPattern({ pathname: "/books/:id" }).exec({ pathname: "/books/42" });
        assert.equal(matched.pathname.groups.id, "42");

        Object.defineProperty(Array.prototype, 0, {
            configurable: true,
            get() { return undefined; },
            set(value) { setterObserved = value; },
        });
        const armedPattern = new URLPattern({ pathname: "/books/:id" });
        const armedResult = armedPattern.exec({ pathname: "/books/42" });
        const armedId = armedResult.pathname.groups.id;
        assert.equal(armedId, "42");
        assert.equal(setterObserved, null, "Array.prototype[0] setter must not observe internal array writes");
    } finally {
        delete Array.prototype[0];
        for (const key of pollutedKeys) {
            delete Object.prototype[key];
        }
    }
    assert.equal({}.pollutedValue, undefined);
    const after = new URLPattern({ pathname: "/books/:id" });
    assert.equal(after.exec({ pathname: "/books/7" }).pathname.groups.id, "7");
});
