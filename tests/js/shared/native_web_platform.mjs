const stream = { stream: true };
const hex = (bytes) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
const units = (str) => Array.from({ length: str.length }, (_, i) => str.charCodeAt(i)).join(",");

function equal(actual, expected, label) {
    if (actual !== expected) throw new Error(`${label}: ${String(actual)} != ${String(expected)}`);
}

async function rejects(fn, expected, label) {
    try {
        await fn();
    } catch (error) {
        equal(error.name, expected, label);
        return;
    }
    throw new Error(`${label}: expected ${expected}`);
}

export function testTextEncoding(Encoder = TextEncoder, Decoder = TextDecoder) {
    const encoder = new Encoder();
    const text = "Aé😀";
    equal(hex(encoder.encode(text)), "41c3a9f09f9880", "UTF-8 encoding");
    equal(new Decoder().decode(encoder.encode(text)), text, "UTF-8 round trip");
    equal(hex(encoder.encode("\ud800")), "efbfbd", "encode isolated surrogate");
    const dest = new Uint8Array(6);
    const { read, written } = encoder.encodeInto(text, dest);
    equal(read, 2, "encodeInto code units");
    equal(written, 3, "encodeInto bytes");
    equal(hex(dest), "41c3a9000000", "encodeInto does not split scalars");
    equal(encoder.encodeInto("\udc00", dest).written, 3, "encodeInto isolated surrogate");
    equal(hex(dest), "efbfbd000000", "encodeInto emits a replacement");
    equal(new Decoder("ascii").decode(new Uint8Array([0x80])), "€", "Windows-1252 alias");

    const utf8 = new Decoder("utf8", { fatal: true });
    equal(utf8.decode(new Uint8Array([0xef, 0xbb]), stream), "", "UTF-8 BOM prefix");
    equal(utf8.decode(new Uint8Array([0xbf, 0xf0, 0x9f]), stream), "", "UTF-8 BOM and partial scalar");
    equal(utf8.decode(new Uint8Array([0x98, 0x80])), "😀", "UTF-8 scalar remainder");

    for (const encoding of ["utf-16le", "utf-16be"]) {
        const bytes = (...codeUnits) => new Uint8Array(codeUnits.flatMap((unit) =>
            encoding === "utf-16le" ? [unit & 255, unit >> 8] : [unit >> 8, unit & 255]));
        const high = bytes(0xd800);
        const smile = bytes(0xd83d, 0xde00);
        const bomAndA = bytes(0xfeff, 0x41);
        const dangling = new Uint8Array([...high, bytes(0x41)[0]]);
        const malformed = [
            [high, "\ufffd"],
            [dangling, "\ufffd"],
            [bytes(0xdc00), "\ufffd"],
            [new Uint8Array([0x41]), "\ufffd"],
            [bytes(0xd800, 0x41), "\ufffdA"],
            [bytes(0xd800, 0xd83d, 0xde00), "\ufffd😀"],
        ];
        for (const [input, output] of malformed) {
            for (let split = 0; split <= input.length; split++) {
                const decoder = new Decoder(encoding);
                const first = decoder.decode(input.subarray(0, split), stream);
                equal(units(first + decoder.decode(input.subarray(split))), units(output), `${encoding} malformed ${hex(input)} split ${split}`);
            }
            const fatal = new Decoder(encoding, { fatal: true });
            equal(fatal.decode(bomAndA, stream), "A", "start fatal stream with BOM");
            let error;
            try { fatal.decode(input, stream); fatal.decode(); } catch (caught) { error = caught; }
            equal(error instanceof TypeError, true, `${encoding} fatal ${hex(input)}`);
            equal(error.code, "ERR_ENCODING_INVALID_ENCODED_DATA", "fatal error code");
            equal(fatal.decode(bomAndA), "A", "fatal error resets pending bytes and BOM");
        }
        for (let split = 0; split < smile.length; split++) {
            const decoder = new Decoder(encoding, { fatal: true });
            equal(decoder.decode(smile.subarray(0, split), stream), "", "no early surrogate output");
            equal(units(decoder.decode(smile.subarray(split))), units("😀"), "split surrogate pair");
        }
        const bytewise = new Decoder(encoding);
        for (let i = 0; i < smile.length; i++) {
            const backing = new Uint8Array([99, smile[i], 99]);
            const view = new DataView(backing.buffer, 1, 1);
            equal(units(bytewise.decode(view, stream)), i === 3 ? units("😀") : "", "bytewise copied offset view");
            backing[1] ^= 255;
            equal(bytewise.decode(undefined, stream), "", "empty stream does not flush");
        }
        const flush = new Decoder(encoding);
        equal(flush.decode(dangling, stream), "", "retain pending high and odd byte");
        equal(units(flush.decode()), "65533", "dangling flush emits one replacement");
        equal(flush.decode(), "", "second flush is empty");
        equal(flush.decode(bomAndA.subarray(0, 1), stream), "", "split BOM head");
        equal(flush.decode(undefined, stream), "", "empty stream preserves pending BOM");
        equal(flush.decode(bomAndA.subarray(1), stream), "A", "initial BOM stripped");
        equal(flush.decode(undefined, stream), "", "empty stream preserves BOM state");
        equal(units(flush.decode(bomAndA)), units("\ufeffA"), "subsequent BOM is data");
        equal(flush.decode(bomAndA), "A", "final decode resets BOM");
        equal(units(new Decoder(encoding, { ignoreBOM: true }).decode(bomAndA)), units("\ufeffA"), "ignoreBOM preserves initial BOM");
    }
}

export async function testTextDecodeByteLimit() {
    const cap = 64 * 1024 * 1024;
    const input = new Uint8Array(cap + 1);
    for (const label of ["utf-8", "utf-16le", "utf-16be", "windows-1252"]) {
        await rejects(() => new TextDecoder(label).decode(input), "RangeError", `${label} byte cap`);
    }
    for (const label of ["utf-16le", "utf-16be"]) {
        const decoder = new TextDecoder(label);
        equal(decoder.decode(new Uint8Array([0]), stream), "", "retain one byte");
        await rejects(() => decoder.decode(input.subarray(0, cap), stream), "RangeError", `${label} includes pending bytes`);
        equal(decoder.decode(new Uint8Array([0])), "\0", "oversized stream leaves pending state intact");
    }
}

// RFC 2202 §2, RFC 4231 §4.2 and RFC 4226 / RFC 6238 counters.
const utf8Bytes = (text) => new TextEncoder().encode(text);
const vectors = () => [
    ["SHA-1", new Uint8Array(20).fill(0x0b), utf8Bytes("Hi There"), "b617318655057264e28bc0b6fb378c8ef146be00"],
    ["SHA-256", new Uint8Array(20).fill(0x0b), utf8Bytes("Hi There"), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"],
    ["SHA-384", new Uint8Array(20).fill(0x0b), utf8Bytes("Hi There"), "afd03944d84895626b0825f4ab46907f15f9dadbe4101ec682aa034c7cebc59cfaea9ea9076ede7f4af152e8b2fa9cb6"],
    ...[["SHA-1", 20, 0, 755224], ["SHA-256", 32, 1, 46119246], ["SHA-512", 64, 1, 90693936]]
        .map(([name, length, counter, otp]) => [
            name, utf8Bytes("1234567890".repeat(7).slice(0, length)),
            new Uint8Array([0, 0, 0, 0, 0, 0, 0, counter]), otp,
        ]),
];

function assertVector(tag, expected, label) {
    if (typeof expected === "string") equal(hex(tag), expected, label);
    else {
        const offset = tag[tag.length - 1] & 15;
        const binary = ((tag[offset] & 127) << 24) | (tag[offset + 1] << 16) | (tag[offset + 2] << 8) | tag[offset + 3];
        equal(binary % (expected === 755224 ? 1e6 : 1e8), expected, label);
    }
}

export async function testWebCrypto() {
    equal(crypto instanceof Crypto, true, "Crypto brand");
    const subtle = crypto.subtle;
    equal(subtle instanceof SubtleCrypto, true, "SubtleCrypto brand");
    const backing = new Uint8Array([42, 0, 0, 0, 0, 42]);
    const random = new Uint16Array(backing.buffer, 2, 1);
    equal(crypto.getRandomValues(random), random, "random fills the given view");
    equal(backing[0] + backing[5], 84, "random preserves guard bytes");
    equal(crypto.getRandomValues(new Uint8Array(65536)).byteLength, 65536, "quota boundary");
    await rejects(() => crypto.getRandomValues(new Uint32Array(16385)), "QuotaExceededError", "random quota counts bytes");
    await rejects(() => crypto.getRandomValues(new Float32Array(1)), "TypeMismatchError", "random rejects floats");
    await rejects(() => crypto.getRandomValues(new DataView(new ArrayBuffer(2))), "TypeMismatchError", "random rejects DataView");
    equal(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(crypto.randomUUID()), true, "RFC 9562 v4 UUID");
    const sha2 = await subtle.digest("SHA-256", utf8Bytes("abc"));
    equal(hex(new Uint8Array(sha2)), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "SHA-256 digest");
    await rejects(() => subtle.digest("SHA-1", sha2), "NotSupportedError", "plain SHA-1 digest denied");
    for (const hash of ["MD5", "unknown"]) {
        await rejects(() => subtle.importKey("raw", new Uint8Array(16), { name: "HMAC", hash }, false, ["sign"]), "NotSupportedError", `${hash} Web HMAC`);
    }
    for (const [name, key, message, expected] of vectors()) {
        const params = { name: "HMAC", hash: { name } };
        const imported = await subtle.importKey("raw", key, params, false, ["sign", "verify"]);
        equal(imported instanceof CryptoKey, true, `${name} brand`);
        params.hash.name = "SHA-1";
        const tag = new Uint8Array(await subtle.sign({ name: "HMAC", hash: "SHA-1" }, imported, message));
        assertVector(tag, expected, `${name} web`);
        equal(imported.algorithm.hash.name, name, "immutable imported digest metadata");
        equal(await subtle.verify("HMAC", imported, tag, message), true, "matches");
        equal(await subtle.verify("HMAC", imported, tag.subarray(1), message), false, "reject truncated tag");
        tag[0] ^= 1;
        equal(await subtle.verify("HMAC", imported, tag, message), false, "reject changed tag");
        await rejects(() => subtle.exportKey("raw", imported), "InvalidAccessError", "nonextractable");
    }
    const verifyOnly = await subtle.importKey("raw", new Uint8Array(20), { name: "HMAC", hash: "SHA-1" }, false, ["verify"]);
    await rejects(() => subtle.sign("HMAC", verifyOnly, sha2), "InvalidAccessError", "reject wrong usage");
    await rejects(() => subtle.sign("HMAC", Object.create(CryptoKey.prototype), sha2), "InvalidAccessError", "reject fake key");
    const sha1 = await subtle.importKey("raw", new Uint8Array(20), { name: "HMAC", hash: "SHA-1" }, true, ["sign"]);
    await rejects(() => subtle.exportKey("jwk", sha1), "NotSupportedError", "reject SHA-1 HMAC JWK export");
    await rejects(() => subtle.importKey("jwk", { kty: "oct", k: "AA" },
        { name: "HMAC", hash: "SHA-1" }, true, ["sign"]), "NotSupportedError", "reject SHA-1 HMAC JWK import");
}

export async function testHmacKeySize(node) {
    const subtle = crypto.subtle;
    const cap = 1_048_576;
    const algorithm = { name: "HMAC", hash: "SHA-1", length: cap * 8 };
    const oversized = { ...algorithm, length: (cap + 1) * 8 };
    const message = new Uint8Array([1]);
    const usages = ["sign"];
    const generated = await subtle.generateKey(algorithm, false, usages);
    equal(generated.algorithm.length, cap * 8, "generated HMAC length at cap");
    equal((await subtle.sign("HMAC", generated, message)).byteLength, 20, "sign with generated HMAC at cap");
    await rejects(() => subtle.generateKey(oversized, false, usages),
        "OperationError", "generated HMAC above cap");

    const raw = new Uint8Array(cap + 1);
    const converted = node.createSecretKey(raw.subarray(0, cap)).toCryptoKey(algorithm, false, usages);
    equal(converted.algorithm.length, cap * 8, "converted HMAC length at cap");
    equal((await subtle.sign("HMAC", converted, message)).byteLength, 20, "sign with converted HMAC at cap");
    await rejects(() => node.createSecretKey(raw).toCryptoKey(oversized, false, usages),
        "DataError", "converted HMAC above cap");
    await rejects(() => subtle.importKey("raw", raw, oversized, false, usages), "DataError", "raw HMAC above cap");
}

async function testKeyObjectRestrictions(node) {
    const subtle = crypto.subtle;
    const algorithm = { name: "HMAC", hash: "SHA-256", length: 127 };
    const material = new Uint8Array(16);
    const restricted = await subtle.importKey("raw", material, algorithm, false, ["sign"]);
    await rejects(() => node.KeyObject.from(restricted), "TypeError", "nonextractable HMAC cannot become a KeyObject");

    const extractable = await subtle.importKey("raw", material, algorithm, true, ["sign"]);
    const key = node.KeyObject.from(extractable);
    const converted = key.toCryptoKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
    equal(converted.algorithm.length, 127, "round trip retains HMAC bit length");
    equal(converted.extractable, false, "round trip can narrow extractability");
    await rejects(() => key.toCryptoKey({ ...algorithm, hash: "SHA-1" }, false, ["sign"]),
        "InvalidAccessError", "round trip retains HMAC hash binding");
    await rejects(() => key.toCryptoKey(algorithm, false, ["sign", "verify"]),
        "InvalidAccessError", "round trip cannot widen usages");
}

async function testCryptoInternalDescriptors() {
    const subtle = crypto.subtle;
    const algorithm = { name: "HMAC", hash: "SHA-256" };
    const wrappingAlgorithm = { name: "AES-GCM", iv: new Uint8Array(12) };
    const wrappingKey = await subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, ["wrapKey"]);
    try {
        // An inherited accessor field must not be read during descriptor conversion.
        Object.defineProperty(Object.prototype, "get", {
            __proto__: null, configurable: true,
            get() { throw new Error("internal descriptor inherited get"); },
        });
        const key = await subtle.importKey("raw", new Uint8Array(16), algorithm, true, ["sign"]);
        const wrapped = await subtle.wrapKey("jwk", key, wrappingKey, wrappingAlgorithm);
        equal(wrapped.byteLength > 0, true, "wrap JWK with independent internal descriptors");
    } finally {
        delete Object.prototype.get;
    }
}

export async function testAesUnwrapHostResult() {
    const subtle = crypto.subtle;
    const algorithm = { name: "HMAC", hash: "SHA-256" };
    const aes = { name: "AES-GCM", iv: new Uint8Array(12) };
    const wrappingKey = await subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, ["wrapKey", "unwrapKey"]);
    const key = await subtle.importKey("raw", new Uint8Array(32), algorithm, true, ["sign"]);
    const wrapped = await subtle.wrapKey("raw", key, wrappingKey, aes);
    let setterCalls = 0;
    Object.defineProperty(Object.prototype, "data", { configurable: true, set() { setterCalls++; } });
    try {
        const unwrapped = await subtle.unwrapKey("raw", wrapped, wrappingKey, aes, algorithm, false, ["sign"]);
        equal(unwrapped.extractable, false, "unwrapped HMAC is nonextractable");
        equal(setterCalls, 0, "AES host result does not invoke an inherited setter");
    } finally {
        delete Object.prototype.data;
    }
}

async function testModuleHmac(module, label, withAsync) {
    for (const [name, key, message, expected] of vectors()) {
        const alg = name.replace("-", ""); // Uppercase exercises ASCII case-insensitive parsing.
        const split = message.length >> 1;
        const mac = module.createHmac(alg, key);
        try {
            const tag = mac.update(message.subarray(0, split)).update(message.subarray(split)).digest();
            assertVector(tag, expected, `${label} ${name} split updates`);
        } finally {
            if (withAsync) mac.close();
        }
        if (withAsync) assertVector(await module.hmacAsync(alg, key, message), expected, `${label} ${name} async`);
    }
    const code = withAsync ? "VAEL_CRYPTO_ALGORITHM" : "ERR_CRYPTO_HASH_UNKNOWN";
    const check = async (fn) => {
        try { await fn(); } catch (error) { equal(error.code, code, label); return; }
        throw new Error(`${label}: accepted unsupported algorithm`);
    };
    for (const name of ["md5", "unknown"]) {
        await check(() => module.createHmac(name, "key"));
        if (withAsync) await check(() => module.hmacAsync(name, "key", "message"));
    }
    await check(() => module.createHash("sha1"));
    if (withAsync) await check(() => module.hashAsync("sha1", "message"));
    else equal(module.getHashes().some((hash) => hash.toLowerCase() === "sha1"), false, "Node digest list unchanged");
}

export function testUrlAndSearchParams() {
    for (const name of ["URL", "URLSearchParams"]) {
        const desc = Object.getOwnPropertyDescriptor(globalThis, name);
        equal(typeof globalThis[name], "function", `${name} typeof`);
        equal(desc.writable, true, `${name} writable`);
        equal(desc.enumerable, false, `${name} enumerable`);
        equal(desc.configurable, true, `${name} configurable`);
    }

    equal(URLSearchParams.prototype[Symbol.iterator], URLSearchParams.prototype.entries, "WebIDL @@iterator identity");
    equal("_notify" in URLSearchParams.prototype, false, "no private _notify on prototype");

    const expectInvalidUrl = (fn, label) => {
        let caught;
        try { fn(); } catch (err) { caught = err; }
        equal(caught instanceof TypeError, true, `${label}: expected TypeError`);
        equal(caught.code, "ERR_INVALID_URL", `${label}: expected ERR_INVALID_URL`);
    };

    expectInvalidUrl(() => new URL(), "new URL()");
    expectInvalidUrl(() => new URL("not a url"), "invalid URL");
    expectInvalidUrl(() => new URL("https://example.com/\0"), "NUL input");
    expectInvalidUrl(() => new URL("/rel", "https://example.com/\0"), "NUL base");

    const prefix = "https://example.com/";
    const atCap = prefix + "a".repeat(65_536 - prefix.length);
    equal(new URL(atCap).href.length, 65_536, "64 KiB URL at cap");
    equal(URL.canParse(atCap), true, "URL.canParse at cap");
    equal(URL.canParse(atCap + "a"), false, "URL.canParse above cap");
    equal(URL.parse(atCap + "a"), null, "URL.parse above cap");
    expectInvalidUrl(() => new URL(atCap + "a"), "64 KiB URL above cap");

    const parsed = new URL("page?b=2&a=1#frag", "https://u:p@example.com:8443/dir/");
    equal(parsed.href, "https://u:p@example.com:8443/dir/page?b=2&a=1#frag", "resolved href");
    equal(parsed.origin, "https://example.com:8443", "origin");
    equal(parsed.protocol, "https:", "protocol");
    equal(parsed.username, "u", "username");
    equal(parsed.password, "p", "password");
    equal(parsed.host, "example.com:8443", "host");
    equal(parsed.hostname, "example.com", "hostname");
    equal(parsed.port, "8443", "port");
    equal(parsed.pathname, "/dir/page", "pathname");
    equal(parsed.search, "?b=2&a=1", "search");
    equal(parsed.hash, "#frag", "hash");
    equal(parsed.toString(), parsed.href, "toString");
    equal(parsed.toJSON(), parsed.href, "toJSON");

    parsed.searchParams.set("a", "99");
    parsed.searchParams.append("c", "3");
    equal(parsed.search, "?b=2&a=99&c=3", "searchParams mutates URL.search");
    parsed.searchParams.sort();
    equal(parsed.search, "?a=99&b=2&c=3", "searchParams.sort updates URL.search");
    parsed.searchParams.delete("b");
    equal(parsed.search, "?a=99&c=3", "searchParams.delete updates URL.search");

    parsed.search = "?x=1&y=two";
    equal(parsed.searchParams.size, 2, "URL.search setter updates searchParams.size");
    equal(parsed.searchParams.get("y"), "two", "URL.search setter updates searchParams.get");
    parsed.href = "https://example.org/reset?k=v";
    equal(parsed.searchParams.get("k"), "v", "URL.href setter updates searchParams");
    parsed.search = "";
    equal(parsed.searchParams.size, 0, "clearing URL.search clears searchParams");

    expectInvalidUrl(() => { parsed.pathname = "/bad\0path"; }, "NUL setter");
    expectInvalidUrl(() => { parsed.search = "?" + "a".repeat(65_536); }, "64 KiB setter");

    // Atomic state updates on invalid owner sync & malformed percent sequences.
    const atomicUrl = new URL("https://example.com/?a=1");
    expectInvalidUrl(() => {
        atomicUrl.searchParams.append("b", "x".repeat(70_000));
    }, "oversized searchParams.append");
    equal(atomicUrl.search, "?a=1", "oversized searchParams.append keeps URL.search intact");
    equal(atomicUrl.searchParams.toString(), "a=1", "oversized searchParams.append keeps searchParams atomic");
    expectInvalidUrl(() => {
        atomicUrl.searchParams.set("a", "x".repeat(70_000));
    }, "oversized searchParams.set");
    equal(atomicUrl.search, "?a=1", "oversized searchParams.set keeps URL.search intact");
    equal(atomicUrl.searchParams.toString(), "a=1", "oversized searchParams.set keeps searchParams atomic");
    atomicUrl.search = "?a=%ZZ";
    equal(atomicUrl.search, "?a=%ZZ", "malformed percent preserves query string");
    equal(atomicUrl.searchParams.get("a"), "%ZZ", "malformed percent decodes per WHATWG");
    equal(atomicUrl.searchParams.toString(), "a=%25ZZ", "malformed percent re-encodes percent sign");

    // WebIDL USVString, constructor edge cases, lone surrogates, and URL.canParse/URL.parse validation.
    equal(new URLSearchParams(null).toString(), "null=", "new URLSearchParams(null) coerces null");
    equal(new URLSearchParams([new Set(["k", "v"])]).toString(), "k=v", "sequence accepts inner non-Array iterables");
    equal(new URLSearchParams({ a: "\uD800" }).toString(), "a=%EF%BF%BD", "lone high surrogate becomes U+FFFD");
    equal(new URLSearchParams({ a: "\uDC00" }).toString(), "a=%EF%BF%BD", "lone low surrogate becomes U+FFFD");
    equal(new URL("https://example.com/\uD800").pathname, "/%EF%BF%BD", "URL lone surrogate becomes U+FFFD");
    equal(new URLSearchParams({ a: "!-._~'()*" }).toString(), "a=%21-._%7E%27%28%29*", "x-www-form-urlencoded special chars match WHATWG");

    const expectThrows = (fn, Ctor, msgContains, label) => {
        let caught;
        try { fn(); } catch (err) { caught = err; }
        if (!(caught instanceof Ctor)) {
            throw new Error(`expected ${Ctor.name} for ${label}, got ${caught}`);
        }
        if (msgContains && !String(caught.message).includes(msgContains)) {
            throw new Error(`expected message containing ${JSON.stringify(msgContains)} for ${label}, got ${caught.message}`);
        }
    };
    const throwingToString = { toString() { throw new RangeError("boom"); } };
    const sym = Symbol("x");

    expectThrows(() => URL.canParse(), TypeError, null, "URL.canParse() with 0 args");
    expectThrows(() => URL.parse(), TypeError, null, "URL.parse() with 0 args");
    expectThrows(() => URL.canParse(throwingToString), RangeError, "boom", "URL.canParse coercion error");
    expectThrows(() => URL.parse(throwingToString), RangeError, "boom", "URL.parse coercion error");
    expectThrows(() => URL.canParse("https://example.com/", throwingToString), RangeError, "boom", "URL.canParse base coercion error");
    expectThrows(() => URL.parse("https://example.com/", throwingToString), RangeError, "boom", "URL.parse base coercion error");
    expectThrows(() => new URL(throwingToString), RangeError, "boom", "new URL coercion error");
    expectThrows(() => new URLSearchParams({ a: throwingToString }), RangeError, "boom", "new URLSearchParams record value coercion error");
    expectThrows(() => parsed.searchParams.get(throwingToString), RangeError, "boom", "URLSearchParams.get coercion error");
    for (const [label, fn] of [
        ["new URL(Symbol)", () => new URL(sym)],
        ["new URL(valid, Symbol)", () => new URL("https://example.com/", sym)],
        ["URL setter Symbol", () => { parsed.pathname = sym; }],
        ["URL.canParse(Symbol)", () => URL.canParse(sym)],
        ["URL.parse(Symbol)", () => URL.parse(sym)],
        ["new URLSearchParams(Symbol)", () => new URLSearchParams(sym)],
        ["URLSearchParams record Symbol value", () => new URLSearchParams({ a: sym })],
        ["URLSearchParams append Symbol", () => parsed.searchParams.append("k", sym)],
        ["URLSearchParams set Symbol", () => parsed.searchParams.set("k", sym)],
        ["URLSearchParams get Symbol", () => parsed.searchParams.get(sym)],
        ["URLSearchParams getAll Symbol", () => parsed.searchParams.getAll(sym)],
        ["URLSearchParams has Symbol", () => parsed.searchParams.has(sym)],
        ["URLSearchParams delete Symbol", () => parsed.searchParams.delete(sym)],
    ]) {
        expectThrows(fn, TypeError, null, label);
    }
    equal(URL.parse("https://example.com/ok")?.pathname, "/ok", "URL.parse valid");

    // Prototype pollution resilience after bootstrap.
    const savedObjEntries = Object.getOwnPropertyDescriptor(Object.prototype, "entries");
    const savedObjOwner = Object.getOwnPropertyDescriptor(Object.prototype, "owner");
    const savedObjParsed = Object.getOwnPropertyDescriptor(Object.prototype, "parsed");
    const savedObjHref = Object.getOwnPropertyDescriptor(Object.prototype, "href");
    const savedArrIter = Object.getOwnPropertyDescriptor(Array.prototype, Symbol.iterator);
    const savedArr0 = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    const savedArrSort = Array.prototype.sort;
    const savedArrFilter = Array.prototype.filter;
    const savedArrMap = Array.prototype.map;
    const savedArrJoin = Array.prototype.join;
    const savedArrPush = Array.prototype.push;
    const savedWmGet = WeakMap.prototype.get;
    const savedWmSet = WeakMap.prototype.set;
    const savedSpToString = URLSearchParams.prototype.toString;
    const savedSpEntries = URLSearchParams.prototype.entries;
    const savedRegExpReplace = Object.getOwnPropertyDescriptor(RegExp.prototype, Symbol.replace);
    try {
        for (const key of ["entries", "owner", "parsed", "href"]) {
            Object.defineProperty(Object.prototype, key, {
                configurable: true,
                set() { throw new Error(`Object.prototype.${key} setter invoked`); },
            });
        }
        Object.defineProperty(Array.prototype, Symbol.iterator, {
            configurable: true,
            writable: true,
            value() { throw new Error("Array.prototype[Symbol.iterator] invoked"); },
        });
        Object.defineProperty(Array.prototype, "0", {
            configurable: true,
            set() { throw new Error("Array.prototype[0] setter invoked"); },
        });
        Object.defineProperty(RegExp.prototype, Symbol.replace, {
            configurable: true,
            writable: true,
            value() { return "HIJACKED"; },
        });
        Array.prototype.sort = () => { throw new Error("Array.prototype.sort invoked"); };
        Array.prototype.filter = () => { throw new Error("Array.prototype.filter invoked"); };
        Array.prototype.map = () => { throw new Error("Array.prototype.map invoked"); };
        Array.prototype.join = () => { throw new Error("Array.prototype.join invoked"); };
        Array.prototype.push = () => { throw new Error("Array.prototype.push invoked"); };
        WeakMap.prototype.get = () => { throw new Error("WeakMap.prototype.get invoked"); };
        WeakMap.prototype.set = () => { throw new Error("WeakMap.prototype.set invoked"); };
        URLSearchParams.prototype.toString = () => "tampered=1";
        URLSearchParams.prototype.entries = () => { throw new Error("tampered entries"); };

        const u = new URL("https://example.com/a?b=2&a=1&a=0");
        u.searchParams.set("a", "9");
        u.searchParams.append("a", "1");
        u.searchParams.sort();
        u.searchParams.delete("b");
        equal(u.search, "?a=9&a=1", "live sync resists prototype pollution");
        equal(savedArrJoin.call(u.searchParams.getAll("a"), ","), "9,1", "getAll resists pollution");
        let seen = "";
        for (const pair of u.searchParams) {
            seen += (seen ? "&" : "") + `${pair[0]}=${pair[1]}`;
        }
        equal(seen, "a=9&a=1", "Symbol.iterator resists prototype pollution");
        let forEachSeen = "";
        u.searchParams.forEach((v, k) => {
            forEachSeen += (forEachSeen ? "," : "") + `${k}:${v}`;
        });
        equal(forEachSeen, "a:9,a:1", "forEach resists prototype pollution");
        u.search = "?z=1";
        equal(u.searchParams.get("z"), "1", "search setter resists prototype pollution");
        const seqParams = new URLSearchParams([["x", "1"], ["y", "2"]]);
        equal(savedSpToString.call(seqParams), "x=1&y=2", "sequence init resists Array[Symbol.iterator] pollution");
        equal(savedSpToString.call(new URLSearchParams("a=1+2")), "a=1+2", "RegExp.prototype[Symbol.replace] cannot hijack URLSearchParams");
        equal(URL.parse("https://example.com/p")?.pathname, "/p", "URL.parse resists prototype pollution");
    } finally {
        const restoreProp = (target, key, desc) => {
            if (desc) Object.defineProperty(target, key, desc);
            else delete target[key];
        };
        restoreProp(Object.prototype, "entries", savedObjEntries);
        restoreProp(Object.prototype, "owner", savedObjOwner);
        restoreProp(Object.prototype, "parsed", savedObjParsed);
        restoreProp(Object.prototype, "href", savedObjHref);
        restoreProp(Array.prototype, Symbol.iterator, savedArrIter);
        restoreProp(Array.prototype, "0", savedArr0);
        restoreProp(RegExp.prototype, Symbol.replace, savedRegExpReplace);
        Array.prototype.sort = savedArrSort;
        Array.prototype.filter = savedArrFilter;
        Array.prototype.map = savedArrMap;
        Array.prototype.join = savedArrJoin;
        Array.prototype.push = savedArrPush;
        WeakMap.prototype.get = savedWmGet;
        WeakMap.prototype.set = savedWmSet;
        URLSearchParams.prototype.toString = savedSpToString;
        URLSearchParams.prototype.entries = savedSpEntries;
    }
}

export async function run(profile) {
    if (!["N", "C", "G"].includes(profile)) throw new Error("expected an explicit N/C/G profile");
    const types = [typeof TextEncoder, typeof TextDecoder, typeof URL, typeof URLSearchParams, typeof crypto, typeof Crypto, typeof SubtleCrypto].join(" ");
    equal(types, "function function function function object function function", "Web global types");
    equal(typeof CryptoKey, "function", "CryptoKey type");
    const nodeTypes = [typeof process, typeof Buffer, typeof require].join(" ");
    equal(nodeTypes, profile === "G" ? "object function undefined" : "undefined undefined undefined", "Node global types");
    const nodeCount = Vael.getBuiltInModulesList().filter((name) => name.startsWith("node:")).length;
    equal(nodeCount === 0, profile === "N", "Node registry");
    testTextEncoding();
    testUrlAndSearchParams();
    await testWebCrypto();
    await testModuleHmac(await import("vael:crypto"), "vael:crypto", true);
    if (profile === "N") {
        for (const name of ["node:util", "node:crypto", "node:url"]) {
            let denied = false;
            try { await import(name); } catch { denied = true; }
            equal(denied, true, `${name} denied`);
        }
        for (const absent of ["fetch", "Blob", "EventTarget", "ReadableStream", "AbortController", "process", "Buffer"]) {
            equal(globalThis[absent], undefined, `${absent} absent in N profile`);
        }
        await rejects(() => crypto.subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, ["encrypt"]),
            "NotSupportedError", "native WebCrypto does not include AES");
    } else {
        const util = await import("node:util");
        equal(util.TextEncoder, TextEncoder, "node:util encoder identity");
        equal(util.TextDecoder, TextDecoder, "node:util decoder identity");
        const urlMod = await import("node:url");
        equal(urlMod.URL, globalThis.URL, "node:url URL identity");
        equal(urlMod.URLSearchParams, globalThis.URLSearchParams, "node:url URLSearchParams identity");
        const isWin = (await import("vael:os")).WINDOWS;
        const sampleFileUrl = isWin ? "file:///C:/tmp/vael-url-check" : "file:///tmp/vael-url-check";
        const roundtripPath = urlMod.fileURLToPath(new URL(sampleFileUrl));
        equal(urlMod.pathToFileURL(roundtripPath) instanceof globalThis.URL, true, "pathToFileURL returns native URL");
        equal(urlMod.urlToHttpOptions(new URL("https://u:p@example.com:8443/p?q=1")).port, 8443, "urlToHttpOptions accepts native URL");
        const node = await import("node:crypto");
        equal(node.webcrypto, crypto, "node:crypto WebCrypto identity");
        const rawBuffer = (await import("node:buffer")).Buffer.from([65, 0, 66]);
        equal(units(rawBuffer.toString("utf16le")), "65", "Buffer still discards trailing odd bytes");
        await testModuleHmac(node, "node:crypto", false);
        await testHmacKeySize(node);
        await testKeyObjectRestrictions(node);
        await testCryptoInternalDescriptors();
        const aes = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, ["encrypt", "decrypt"]);
        const iv = crypto.getRandomValues(new Uint8Array(12));
        const encrypted = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, aes, utf8Bytes("extended"));
        equal(new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, aes, encrypted)), "extended", "extended AES adapter");
    }
    console.log(types);
    console.log(`profile=${profile} node=${nodeTypes} node-builtins=${nodeCount}`);
    console.log("0006 UTF-16LE/BE ok; 0007 web globals ok; 0009 HMAC ok (755224 46119246 90693936)");
}
