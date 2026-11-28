// WPT URL & URL setters conformance runner for VaelJS (`node:url`).
// Runs pinned WPT vectors (`urltestdata.json` & `setters_tests.json`) via `vael:test`.

import test from "vael:test";
import assert from "vael:assert";
import { readTextFile } from "vael:fs";
import { dirname, join } from "vael:path";
import { URL, URLSearchParams, fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const WPT_URL_DIR = join(HERE, "vendor", "wpt", "url");

const REASON_NUL_POLICY =
    "Intentional VaelJS policy: validate_url_input rejects embedded/leading NUL bytes upfront";
const REASON_STRICT_QUERY_PERCENT =
    "VaelJS URLSearchParams decodeFormComponent uses decodeURIComponent and rejects malformed % escapes";
const REASON_RUST_URL_EDGE =
    "Upstream rust-url 2.5.9 WHATWG edge-case divergence (file: hosts/paths, non-special opaque spaces, IDNA xn--, or /// relative base)";
const REASON_SETTER_UPDATE_URL =
    "VaelJS update_url / rust-url 2.5.9 setter divergence (u16 port parsing, opaque path set_path, empty ?/# clearing, or file:/non-special host rules)";
const REASON_RUST_URL_PANIC =
    'Upstream rust-url 2.5.9 panics in Url::set_host("") on non-special scheme with port (sc://test:12/)';

/**
 * Explicit, individually keyed WPT `urltestdata.json` divergences.
 * Any unlisted failure or newly passing entry fails the test immediately.
 */
const KNOWN_URL_DIVERGENCES = new Map([
    ["#135:\"file:///w|/m\"@null", REASON_RUST_URL_EDGE],
    ["#284:\"\\u0000\\u001b\\u0004\\u0012 http://example.com/\\u001f \\r \"@null", REASON_NUL_POLICY],
    ["#289:\"non-special:opaque  ?hi\"@null", REASON_RUST_URL_EDGE],
    ["#290:\"non-special:opaque  #hi\"@null", REASON_RUST_URL_EDGE],
    ["#293:\"non-special:opaque \\t\\t  \\t#hi\"@null", REASON_RUST_URL_EDGE],
    ["#294:\"non-special:opaque \\t\\t  #hi\"@null", REASON_RUST_URL_EDGE],
    ["#295:\"non-special:opaque\\t\\t  \\r #hi\"@null", REASON_RUST_URL_EDGE],
    ["#302:\"http://a.b.c.xn--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#303:\"http://10.0.0.xn--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#304:\"http://a.b.c.XN--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#305:\"http://a.b.c.Xn--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#306:\"http://10.0.0.XN--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#307:\"http://10.0.0.xN--pokxncvks\"@null", REASON_RUST_URL_EDGE],
    ["#565:\"/\"@\"file://h/C:/a/b\"", REASON_RUST_URL_EDGE],
    ["#577:\"file:\\\\\\\\//\"@null", REASON_RUST_URL_EDGE],
    ["#578:\"file:\\\\\\\\\\\\\\\\\"@null", REASON_RUST_URL_EDGE],
    ["#579:\"file:\\\\\\\\\\\\\\\\?fox\"@null", REASON_RUST_URL_EDGE],
    ["#580:\"file:\\\\\\\\\\\\\\\\#guppy\"@null", REASON_RUST_URL_EDGE],
    ["#581:\"file://spider///\"@null", REASON_RUST_URL_EDGE],
    ["#582:\"file:\\\\\\\\localhost//\"@null", REASON_RUST_URL_EDGE],
    ["#584:\"file://\\\\/localhost//cat\"@null", REASON_RUST_URL_EDGE],
    ["#585:\"file://localhost//a//../..//\"@null", REASON_RUST_URL_EDGE],
    ["#586:\"/////mouse\"@\"file:///elephant\"", REASON_RUST_URL_EDGE],
    ["#588:\"\\\\/localhost//pig\"@\"file://lion/\"", REASON_RUST_URL_EDGE],
    ["#589:\"//localhost//pig\"@\"file://lion/\"", REASON_RUST_URL_EDGE],
    ["#590:\"/..//localhost//pig\"@\"file://lion/\"", REASON_RUST_URL_EDGE],
    ["#594:\"C|\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#595:\"C|\"@\"file://host/D:/dir1/dir2/file\"", REASON_RUST_URL_EDGE],
    ["#596:\"C|#\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#597:\"C|?\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#598:\"C|/\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#599:\"C|\\n/\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#600:\"C|\\\\\"@\"file://host/dir/file\"", REASON_RUST_URL_EDGE],
    ["#606:\"/c:/foo/bar\"@\"file://host/path\"", REASON_RUST_URL_EDGE],
    ["#607:\"..\"@\"abc://x/y/z/C:/\"", REASON_RUST_URL_EDGE],
    ["#612:\"C|/\"@\"file://host/\"", REASON_RUST_URL_EDGE],
    ["#613:\"/C:/\"@\"file://host/\"", REASON_RUST_URL_EDGE],
    ["#614:\"file:C:/\"@\"file://host/\"", REASON_RUST_URL_EDGE],
    ["#615:\"file:/C:/\"@\"file://host/\"", REASON_RUST_URL_EDGE],
    ["#635:\"file://localhost//a//../..//foo\"@null", REASON_RUST_URL_EDGE],
    ["#636:\"file://localhost////foo\"@null", REASON_RUST_URL_EDGE],
    ["#637:\"file:////foo\"@null", REASON_RUST_URL_EDGE],
    ["#639:\"file:////one/two\"@\"file:///\"", REASON_RUST_URL_EDGE],
    ["#642:\"////one/two\"@\"file:///\"", REASON_RUST_URL_EDGE],
    ["#643:\"file:///.//\"@\"file:////\"", REASON_RUST_URL_EDGE],
    ["#644:\"file:.//p\"@null", REASON_RUST_URL_EDGE],
    ["#645:\"file:/.//p\"@null", REASON_RUST_URL_EDGE],
    ["#726:\"http://example.org/test?%GH\"@null", REASON_STRICT_QUERY_PERCENT],
    ["#738:\"http://example.org/test?a#b\\u0000c\"@null", REASON_NUL_POLICY],
    ["#739:\"non-spec://example.org/test?a#b\\u0000c\"@null", REASON_NUL_POLICY],
    ["#740:\"non-spec:/test?a#b\\u0000c\"@null", REASON_NUL_POLICY],
    ["#749:\"file://xn--/p\"@null", REASON_RUST_URL_EDGE],
    ["#751:\"non-special:cannot-be-a-base-url-\\u0000\\u0001\\u001f\\u001e~\u007f\u0080\"@null", REASON_NUL_POLICY],
    ["#763:\"foo://host/dir/? !\\\"$%&'()*+,-./:;<=>?@[\\\\]^_`{|}~\"@null", REASON_STRICT_QUERY_PERCENT],
    ["#764:\"wss://host/dir/? !\\\"$%&'()*+,-./:;<=>?@[\\\\]^_`{|}~\"@null", REASON_STRICT_QUERY_PERCENT],
    ["#804:\"https://x/\\u0000y\"@null", REASON_NUL_POLICY],
    ["#805:\"https://x/?\\u0000y\"@null", REASON_NUL_POLICY],
    ["#806:\"https://x/?#\\u0000y\"@null", REASON_NUL_POLICY],
    ["#811:\"non-special:\\u0000y\"@null", REASON_NUL_POLICY],
    ["#812:\"non-special:x/\\u0000y\"@null", REASON_NUL_POLICY],
    ["#813:\"non-special:x/?\\u0000y\"@null", REASON_NUL_POLICY],
    ["#814:\"non-special:x/?#\\u0000y\"@null", REASON_NUL_POLICY],
    ["#824:\"https://xn--/\"@null", REASON_RUST_URL_EDGE],
    ["#885:\"///test\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#886:\"///\\\\//\\\\//test\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#887:\"///example.org/path\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#888:\"///example.org/../path\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#889:\"///example.org/../../\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#890:\"///example.org/../path/../../\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#891:\"///example.org/../path/../../path\"@\"http://example.org/\"", REASON_RUST_URL_EDGE],
    ["#894:\"/\\\\//\\\\/a/../\"@\"file:///\"", REASON_RUST_URL_EDGE],
    ["#903:\"\\\\a\"@\"foo://foo/a\"", REASON_RUST_URL_EDGE],
    ["#904:\"\\\\/a\"@\"foo://foo/a\"", REASON_RUST_URL_EDGE],
    ["#905:\"\\\\\\\\a\"@\"foo://foo/a\"", REASON_RUST_URL_EDGE],
    ["#908:\"data:text/plain,test#\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"@null", REASON_NUL_POLICY],
    ["#909:\"about:blank#\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"@null", REASON_NUL_POLICY],
]);

/**
 * Explicit, individually keyed WPT `setters_tests.json` divergences.
 */
const KNOWN_SETTER_DIVERGENCES = new Map([
    ["protocol#26:\"http://example.net\"=>\"https:foo : bar\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["protocol#27:\"data:text/html,<p>Test\"=>\"view-source+data:foo : bar\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["protocol#31:\"http://test/\"=>\"https\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["username#8:\"http://example.net\"=>\"\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["password#7:\"http://example.net\"=>\"\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["host#0:\"sc://x/\"=>\"\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["host#1:\"sc://x/\"=>\"\\t\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#2:\"sc://x/\"=>\"\\n\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#3:\"sc://x/\"=>\"\\r\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#5:\"sc://x/\"=>\"#\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#6:\"sc://x/\"=>\"/\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#7:\"sc://x/\"=>\"?\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#14:\"http://example.net:8080\"=>\"example.com\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#16:\"http://example.net:8080\"=>\"example.com:\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#28:\"http://example.net/path\"=>\"example.com/stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#29:\"http://example.net/path\"=>\"example.com:8080/stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#30:\"http://example.net/path\"=>\"example.com?stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#31:\"http://example.net/path\"=>\"example.com?stuff:8080\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#32:\"http://example.net/path\"=>\"example.com:8080?stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#33:\"http://example.net/path\"=>\"example.com#stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#34:\"http://example.net/path\"=>\"example.com:8080#stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#35:\"http://example.net/path\"=>\"example.com\\\\stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#36:\"http://example.net/path\"=>\"example.com:8080\\\\stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#38:\"view-source+http://example.net/path\"=>\"example.com:8080stuff2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#39:\"http://example.net/path\"=>\"example.com:8080stuff2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#40:\"http://example.net/path\"=>\"example.com:8080+2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#43:\"http://example.net:8080/test\"=>\"[::1]\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#51:\"file://y/\"=>\"x:123\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#52:\"file://y/\"=>\"loc%41lhost\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#53:\"file://hi/x\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#55:\"sc://test@test/\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#56:\"sc://test:12/\"=>\"\"", { reason: REASON_RUST_URL_PANIC, panics: true }],
    ["host#58:\"sc://example.com/\"=>\"///bad.com\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#62:\"https://example.com/\"=>\"xn--\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#65:\"https://test.invalid/\"=>\"foo\\t\\r\\nbar\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#67:\"https://test.invalid/\"=>\"test/@aaa\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#68:\"https://test.invalid/\"=>\"test/:aaa\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["host#69:\"foo://path/to\"=>\":80\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#0:\"sc://x/\"=>\"\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["hostname#1:\"sc://x/\"=>\"\\t\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#2:\"sc://x/\"=>\"\\n\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#3:\"sc://x/\"=>\"\\r\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#5:\"sc://x/\"=>\"#\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#6:\"sc://x/\"=>\"/\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#7:\"sc://x/\"=>\"?\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#13:\"view-source+http://example.net/foo\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#17:\"http://example.net/path\"=>\"example.com:8080\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#18:\"http://example.net:8080/path\"=>\"example.com:\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#19:\"http://example.net/path\"=>\"example.com/stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#20:\"http://example.net/path\"=>\"example.com?stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#21:\"http://example.net/path\"=>\"example.com#stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#22:\"http://example.net/path\"=>\"example.com\\\\stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#29:\"file://y/\"=>\"x:123\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#30:\"file://y/\"=>\"loc%41lhost\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#33:\"sc://test@test/\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#34:\"sc://test:12/\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#35:\"non-spec:/.//p\"=>\"h\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#36:\"non-spec:/.//p\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#38:\"sc://example.com/\"=>\"///bad.com\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#42:\"https://example.com/\"=>\"xn--\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#45:\"https://test.invalid/\"=>\"foo\\t\\r\\nbar\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#47:\"https://test.invalid/\"=>\"test/@aaa\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hostname#48:\"https://test.invalid/\"=>\"test/:aaa\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#6:\"http://example.net/path\"=>\"8080/stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#7:\"http://example.net/path\"=>\"8080?stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#8:\"http://example.net/path\"=>\"8080#stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#9:\"http://example.net/path\"=>\"8080\\\\stuff\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#10:\"view-source+http://example.net/path\"=>\"8080stuff2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#11:\"http://example.net/path\"=>\"8080stuff2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#12:\"http://example.net/path\"=>\"8080+2\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#23:\"https://domain.com:443\"=>\"\\t8080\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#24:\"wpt++://domain.com:443\"=>\"\\t8080\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#25:\"https://www.google.com:4343\"=>\"4wpt\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["port#26:\"https://domain.com:3000\"=>\"\\n\\t80\\n\\t80\\n\\t\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#0:\"mailto:me@example.net\"=>\"/foo\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#1:\"data:original\"=>\"new value\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#2:\"sc:original\"=>\"new value\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#6:\"foo:/some/path\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#14:\"a:/\"=>\"\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["pathname#18:\"sc://example.net\"=>\"?\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#19:\"sc://example.net\"=>\"#\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#22:\"file://monkey/\"=>\"\\\\\\\\\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#23:\"file:///unicorn\"=>\"//\\\\/\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#24:\"file:///unicorn\"=>\"//monkey/..//\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#25:\"non-spec:/\"=>\"/.//p\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#26:\"non-spec:/\"=>\"/..//p\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#27:\"non-spec:/\"=>\"//p\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#28:\"non-spec:/.//\"=>\"p\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["pathname#32:\"http://example.net\"=>\"\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["search#4:\"https://example.net?lang=en-US#nav\"=>\"?\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["search#8:\"a:/\"=>\"\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["search#10:\"data:space ?query\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["search#11:\"sc:space ?query\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["search#12:\"data:space  ?query#fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["search#13:\"sc:space  ?query#fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["search#15:\"http://example.net\"=>\"\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["hash#4:\"https://example.net?lang=en-US#nav\"=>\"#\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hash#11:\"a:/\"=>\"\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["hash#12:\"http://example.net\"=>\"a\\u0000b\"", { reason: REASON_NUL_POLICY }],
    ["hash#13:\"non-spec:/\"=>\"a\\u0000b\"", { reason: REASON_NUL_POLICY }],
    ["hash#16:\"data:space                                                                                                                                  #fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hash#17:\"sc:space    #fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hash#18:\"data:space  ?query#fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hash#19:\"sc:space  ?query#fragment\"=>\"\"", { reason: REASON_SETTER_UPDATE_URL }],
    ["hash#21:\"http://example.net\"=>\"\\u0000\"", { reason: REASON_NUL_POLICY }],
    ["hash#24:\"data:text/plain,test\"=>\"#\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
    ["hash#25:\"about:blank\"=>\"#\\u0000\\u0001\\t\\n\\r\\u001f !\\\"#$%&'()*+,-./09:;<=>?@AZ[\\\\]^_`az{|}~\u007f\u0080\u0081\u00c9\u00e9\"", { reason: REASON_NUL_POLICY }],
]);

function loadJson(filename) {
    return JSON.parse(readTextFile(join(WPT_URL_DIR, filename)));
}

function formatCaseKey(index, entry) {
    return `#${index}:${JSON.stringify(entry.input)}@${JSON.stringify(entry.base ?? null)}`;
}

function formatSetterKey(attr, index, entry) {
    return `${attr}#${index}:${JSON.stringify(entry.href)}=>${JSON.stringify(entry.new_value)}`;
}

test("node:url leaks no ambient globals and enforces MAX_URL_BYTES + NUL policy", () => {
    assert.strictEquals(globalThis.URL, undefined);
    assert.strictEquals(globalThis.URLSearchParams, undefined);
    assert.strictEquals(typeof URL, "function");
    assert.strictEquals(typeof URLSearchParams, "function");

    // VaelJS caps URL inputs at 64 KiB (MAX_URL_BYTES = 65_536) and rejects NUL bytes.
    const prefix = "https://example.com/";
    const maxOk = prefix + "a".repeat(65_536 - prefix.length);
    assert.strictEquals(new URL(maxOk).href.length, 65_536);
    assert.throws(() => new URL(maxOk + "a"));
    assert.throws(() => new URL("https://example.com/\0"));
});

test("WPT urltestdata.json conformance", () => {
    const raw = loadJson("urltestdata.json");
    const cases = raw.filter((item) => typeof item === "object" && item !== null);
    assert.ok(cases.length > 900, `expected >900 WPT URL cases, got ${cases.length}`);

    let passed = 0;
    let knownDiverged = 0;
    const unexpectedFailures = [];

    for (let i = 0; i < cases.length; i++) {
        const entry = cases[i];
        const key = formatCaseKey(i, entry);
        const base = entry.base === null || entry.base === undefined ? undefined : entry.base;

        let failureMsg = null;
        try {
            if (entry.failure) {
                let threw = false;
                try {
                    if (base === undefined) {
                        new URL(entry.input);
                    } else {
                        new URL(entry.input, base);
                    }
                } catch {
                    threw = true;
                }
                if (!threw) {
                    failureMsg = `expected failure for ${key}, but new URL() succeeded`;
                } else if (URL.canParse(entry.input, base) !== false) {
                    failureMsg = `expected URL.canParse() === false for ${key}`;
                } else if (URL.parse(entry.input, base) !== null) {
                    failureMsg = `expected URL.parse() === null for ${key}`;
                }
            } else {
                const parsed = base === undefined ? new URL(entry.input) : new URL(entry.input, base);
                const props = [
                    "href",
                    "protocol",
                    "username",
                    "password",
                    "host",
                    "hostname",
                    "port",
                    "pathname",
                    "search",
                    "hash",
                ];
                for (const prop of props) {
                    if (parsed[prop] !== entry[prop]) {
                        failureMsg = `${key} .${prop}: expected ${JSON.stringify(entry[prop])}, got ${JSON.stringify(parsed[prop])}`;
                        break;
                    }
                }
                if (failureMsg === null && "origin" in entry && parsed.origin !== entry.origin) {
                    failureMsg = `${key} .origin: expected ${JSON.stringify(entry.origin)}, got ${JSON.stringify(parsed.origin)}`;
                }
                if (
                    failureMsg === null &&
                    "searchParams" in entry &&
                    parsed.searchParams.toString() !== entry.searchParams
                ) {
                    failureMsg = `${key} .searchParams: expected ${JSON.stringify(entry.searchParams)}, got ${JSON.stringify(parsed.searchParams.toString())}`;
                }
                if (failureMsg === null && URL.canParse(entry.input, base) !== true) {
                    failureMsg = `expected URL.canParse() === true for ${key}`;
                }
            }
        } catch (err) {
            failureMsg = `${key} threw unexpectedly: ${err && err.message ? err.message : String(err)}`;
        }

        if (failureMsg !== null) {
            if (KNOWN_URL_DIVERGENCES.has(key)) {
                knownDiverged++;
            } else {
                unexpectedFailures.push(failureMsg);
            }
        } else {
            if (KNOWN_URL_DIVERGENCES.has(key)) {
                unexpectedFailures.push(`${key} is listed in KNOWN_URL_DIVERGENCES but now passes`);
            }
            passed++;
        }
    }

    assert.strictEquals(
        unexpectedFailures.length,
        0,
        `WPT urltestdata.json failed (${passed} passed, ${knownDiverged} known, ${unexpectedFailures.length} unexpected):\n` +
            unexpectedFailures.slice(0, 25).join("\n"),
    );
    assert.strictEquals(passed + knownDiverged, cases.length);
});

test("WPT setters_tests.json conformance", () => {
    const data = loadJson("setters_tests.json");
    const attrs = Object.keys(data).filter((k) => k !== "comment");
    assert.ok(attrs.length >= 10, `expected >=10 setter groups, got ${attrs.length}`);

    let passed = 0;
    let knownDiverged = 0;
    let total = 0;
    const unexpectedFailures = [];

    for (const attr of attrs) {
        const list = data[attr];
        for (let i = 0; i < list.length; i++) {
            total++;
            const entry = list[i];
            const key = formatSetterKey(attr, i, entry);
            const known = KNOWN_SETTER_DIVERGENCES.get(key);
            if (known && known.panics) {
                knownDiverged++;
                continue;
            }

            let failureMsg = null;
            try {
                const u = new URL(entry.href);
                u[attr] = entry.new_value;
                for (const [expProp, expVal] of Object.entries(entry.expected)) {
                    if (u[expProp] !== expVal) {
                        failureMsg = `${key} -> .${expProp}: expected ${JSON.stringify(expVal)}, got ${JSON.stringify(u[expProp])}`;
                        break;
                    }
                }
            } catch (err) {
                failureMsg = `${key} threw unexpectedly: ${err && err.message ? err.message : String(err)}`;
            }

            if (failureMsg !== null) {
                if (known) {
                    knownDiverged++;
                } else {
                    unexpectedFailures.push(failureMsg);
                }
            } else {
                if (known) {
                    unexpectedFailures.push(`${key} is listed in KNOWN_SETTER_DIVERGENCES but now passes`);
                }
                passed++;
            }
        }
    }

    assert.strictEquals(
        unexpectedFailures.length,
        0,
        `WPT setters_tests.json failed (${passed} passed, ${knownDiverged} known, ${unexpectedFailures.length} unexpected):\n` +
            unexpectedFailures.slice(0, 25).join("\n"),
    );
    assert.strictEquals(passed + knownDiverged, total);
});

