import test from "vael:test";
import assert from "vael:assert";
import * as htmlNs from "vael:html";
import {
  ClassList,
  HtmlDocument,
  HtmlElement,
  HtmlError,
  parse,
  parseFragment,
} from "vael:html";

const VPACK_RELEASES_HTML = `<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>  vpack   Releases — vjs  </title>
    <base href="/packages/vpack/releases/" />
  </head>
  <body>
    <main id="releases-app" class="container theme-dark">
      <h1>vpack <span>releases</span></h1>
      <table id="release-table" data-pkg-name="vpack" data-release-channel="stable" data-build-1="ok">
        <thead>
          <tr><th>Version</th><th>Artifact</th><th>SHA-256</th></tr>
        </thead>
        <tbody>
          <tr class="release-row latest" data-version-tag="v0.4.2" data-is-prerelease="false">
            <td class="version">0.4.2 <span class="badge">latest</span></td>
            <td><a class="dl-link" href="v0.4.2/vpack-linux-x64.tar.zst">linux-x64</a></td>
            <td><code>abcdef0123456789</code></td>
          </tr>
          <tr class="release-row" data-version-tag="v0.4.1" data-is-prerelease="false">
            <td class="version">0.4.1 <span class="badge">archived</span></td>
            <td><a class="dl-link" href="https://cdn.example.com/vpack-0.4.1.tar.zst">linux-x64</a></td>
            <td><code>9876543210fedcba</code></td>
          </tr>
          <tr class="release-row prerelease" data-version-tag="v0.5.0-rc.1" data-is-prerelease="true">
            <td class="version">0.5.0-rc.1 <span class="badge">rc</span></td>
            <td><a class="dl-link" data-mirror-url="../mirrors/v0.5.0-rc.1.tar.zst">mirror-only</a></td>
            <td><code>1111222233334444</code></td>
          </tr>
        </tbody>
      </table>
    </main>
  </body>
</html>
`;

function assertHtmlError(fn: () => unknown, expectedCode: string): void {
  let caught: unknown = null;
  let threw = false;
  try {
    fn();
  } catch (err) {
    threw = true;
    caught = err;
  }
  assert.strictEquals(threw, true, `expected HtmlError(${expectedCode}) to throw`);
  assert.ok(caught instanceof Error);
  assert.ok(caught instanceof HtmlError);
  assert.strictEquals((caught as HtmlError).name, "HtmlError");
  assert.strictEquals((caught as HtmlError).code, expectedCode);
  assert.strictEquals(Object.prototype.propertyIsEnumerable.call(caught, "code"), true);
}

test("vael:html registry identity, frozen exports, and constructible HtmlError", async () => {
  const list = Vael.getBuiltInModulesList();
  assert.ok(list.includes("vael:html"));
  const reg = Vael.getBuiltInModule("vael:html");
  assert.ok(reg !== undefined);
  assert.strictEquals(Object.getPrototypeOf(reg), null);
  assert.strictEquals(Object.isFrozen(reg), true);
  assert.ok(htmlNs !== reg);
  assert.strictEquals("default" in htmlNs, false);
  assert.strictEquals(reg!.parse, parse);
  assert.strictEquals(reg!.parseFragment, parseFragment);
  assert.strictEquals(reg!.HtmlDocument, HtmlDocument);
  assert.strictEquals(reg!.HtmlElement, HtmlElement);
  assert.strictEquals(reg!.ClassList, ClassList);
  assert.strictEquals(reg!.HtmlError, HtmlError);

  const dynamicNs = await import("vael:html");
  assert.strictEquals(dynamicNs.parse, parse);

  const err = new HtmlError("VAEL_HTML_INVALID_SELECTOR", "unexpected token");
  assert.ok(err instanceof Error);
  assert.ok(err instanceof HtmlError);
  assert.strictEquals(err.name, "HtmlError");
  assert.strictEquals(err.code, "VAEL_HTML_INVALID_SELECTOR");
  assert.strictEquals(err.message, "unexpected token");
  assert.strictEquals(Object.prototype.propertyIsEnumerable.call(err, "code"), true);
  assert.strictEquals(Object.getOwnPropertyDescriptor(err, "code")?.writable, false);
  assert.throws(() => {
    "use strict";
    (err as unknown as { code: string }).code = "VAEL_HTML_DISPOSED";
  }, TypeError);

  assert.strictEquals(parse.length, 1);
  assert.strictEquals(parseFragment.length, 1);
  assert.strictEquals(HtmlDocument.length, 0);
  assert.strictEquals(HtmlElement.length, 0);
  assert.strictEquals(ClassList.length, 0);
  assert.strictEquals(HtmlError.length, 2);
  assert.strictEquals(HtmlElement.prototype.resolveUrl.length, 0);
  assert.strictEquals(ClassList.prototype.toggle.length, 1);
});

test("vpack release-manifest HTML scraping, baseURI, resolveUrl, ownText, closest, matches", () => {
  using doc = parse(VPACK_RELEASES_HTML, {
    baseUrl: "https://registry.vaeljs.dev/index.html",
  });

  assert.ok(doc instanceof HtmlDocument);
  assert.strictEquals(doc.disposed, false);
  assert.strictEquals(doc.title, "vpack Releases — vjs");
  assert.strictEquals(doc.baseURI, "https://registry.vaeljs.dev/packages/vpack/releases/");
  assert.strictEquals(doc.head?.tagName, "HEAD");
  assert.strictEquals(doc.body?.tagName, "BODY");
  assert.strictEquals(doc.documentElement?.tagName, "HTML");
  assert.strictEquals(doc.documentElement?.localName, "html");
  assert.strictEquals(doc.documentElement?.getAttribute("lang"), "en");
  assert.strictEquals(doc.documentElement?.parentElement, null);
  assert.ok(doc.outerHTML.includes("vpack-linux-x64.tar.zst"));
  assert.ok(doc.textContent.includes("0.4.2"));

  const table = doc.getElementById("release-table");
  assert.ok(table instanceof HtmlElement);

  const rows = table!.querySelectorAll("tbody > tr.release-row");
  assert.strictEquals(Array.isArray(rows), true);
  assert.strictEquals(rows.length, 3);
  for (const row of rows) {
    assert.ok(row instanceof HtmlElement);
  }

  const versionCell = rows[0].querySelector("td.version")!;
  assert.strictEquals(versionCell.ownText.trim(), "0.4.2");
  assert.strictEquals(versionCell.textContent.trim(), "0.4.2 latest");

  const link0 = rows[0].querySelector("a.dl-link")!;
  assert.strictEquals(
    link0.resolveUrl(),
    "https://registry.vaeljs.dev/packages/vpack/releases/v0.4.2/vpack-linux-x64.tar.zst",
  );
  assert.strictEquals(link0.matches("a.dl-link[href]"), true);
  assert.strictEquals(link0.matches("tr.latest"), false);
  assert.strictEquals(link0.closest("tr.release-row")?.dataset.versionTag, "v0.4.2");
  assert.strictEquals(link0.closest(".nonexistent"), null);

  const link1 = rows[1].querySelector("a.dl-link")!;
  assert.strictEquals(link1.resolveUrl(), "https://cdn.example.com/vpack-0.4.1.tar.zst");

  const link2 = rows[2].querySelector("a.dl-link")!;
  assert.strictEquals(link2.resolveUrl(), null);
  assert.strictEquals(
    link2.resolveUrl("data-mirror-url"),
    "https://registry.vaeljs.dev/packages/vpack/mirrors/v0.5.0-rc.1.tar.zst",
  );

  // Document-level getElementsByTagName / getElementsByClassName return plain arrays
  const links = doc.getElementsByTagName("a");
  assert.strictEquals(Array.isArray(links), true);
  assert.strictEquals(links.length, 3);
  const allEls = doc.getElementsByTagName("*");
  assert.strictEquals(Array.isArray(allEls), true);
  assert.ok(allEls.length > 10);

  const latestRows = doc.getElementsByClassName("release-row latest");
  assert.strictEquals(Array.isArray(latestRows), true);
  assert.strictEquals(latestRows.length, 1);
  assert.strictEquals(latestRows[0].dataset.versionTag, "v0.4.2");

  // Element-level getElementsByTagName / getElementsByClassName
  const tableRows = table!.getElementsByTagName("tr");
  assert.strictEquals(Array.isArray(tableRows), true);
  assert.strictEquals(tableRows.length, 4);
  const prereleaseRows = table!.getElementsByClassName("prerelease release-row");
  assert.strictEquals(Array.isArray(prereleaseRows), true);
  assert.strictEquals(prereleaseRows.length, 1);
});

test("traversal properties, dataset snapshot safety, classList, and SVG attributes", () => {
  using doc = parse(
    `<div id="root.box" class="alpha beta alpha" data-foo-bar="baz" data-__proto__="polluted">
      <span id="first">A</span>
      <em id="second" class="mid">B</em>
      <strong id="third">C</strong>
    </div>
    <svg viewBox="0 0 10 10"><use xlink:href="#icon"></use></svg>`,
  );

  const box = doc.getElementById("root.box")!;
  assert.strictEquals(box.id, "root.box");
  box.id = "box.updated";
  assert.strictEquals(box.id, "box.updated");
  assert.strictEquals(doc.getElementById("box.updated")?.localName, "div");

  const kids = box.children;
  assert.strictEquals(Array.isArray(kids), true);
  assert.strictEquals(kids.length, 3);
  assert.strictEquals(box.firstElementChild?.id, "first");
  assert.strictEquals(box.lastElementChild?.id, "third");
  assert.strictEquals(kids[0].nextElementSibling?.id, "second");
  assert.strictEquals(kids[2].previousElementSibling?.id, "second");
  assert.strictEquals(kids[1].parentElement?.id, "box.updated");

  // dataset is a fresh frozen snapshot and safe against __proto__ keys
  const ds = box.dataset;
  assert.strictEquals(Object.isFrozen(ds), true);
  assert.strictEquals(ds.fooBar, "baz");
  assert.strictEquals(Object.getOwnPropertyDescriptor(ds, "__proto__")?.value, "polluted");
  assert.strictEquals(Object.getPrototypeOf(ds), Object.prototype);
  assert.throws(() => {
    (ds as Record<string, string>).fooBar = "mutated";
  }, TypeError);

  // ClassList inspection, mutation, iteration, and bounds
  const cl = box.classList;
  assert.ok(cl instanceof ClassList);
  assert.strictEquals(cl.length, 2);
  assert.strictEquals(cl.value, "alpha beta");
  assert.strictEquals(cl.toString(), "alpha beta");
  assert.equals(cl.toArray(), ["alpha", "beta"]);
  assert.equals([...cl], ["alpha", "beta"]);
  assert.strictEquals(cl.item(0), "alpha");
  assert.strictEquals(cl.item(1), "beta");
  assert.strictEquals(cl.item(2), null);
  assert.strictEquals(cl.item(-1), null);
  assert.strictEquals(cl.contains("beta"), true);
  assert.strictEquals(cl.contains("missing"), false);

  cl.add("gamma", "alpha");
  assert.equals([...cl], ["alpha", "beta", "gamma"]);
  assert.strictEquals(cl.toggle("gamma"), false);
  assert.strictEquals(cl.toggle("gamma", true), true);
  assert.strictEquals(cl.replace("gamma", "delta"), true);
  assert.strictEquals(cl.replace("nonexistent", "x"), false);
  cl.remove("beta");
  assert.equals([...cl], ["alpha", "delta"]);
  box.className = "clean";
  assert.strictEquals(cl.value, "clean");
  assert.equals(cl.toArray(), ["clean"]);

  // Attribute methods and SVG case/xlink:href
  box.setAttribute("data-added", "42");
  assert.strictEquals(box.hasAttribute("data-added"), true);
  assert.strictEquals(box.getAttribute("DATA-ADDED"), "42");
  assert.ok(box.getAttributeNames().includes("data-added"));
  box.removeAttribute("data-added");
  assert.strictEquals(box.hasAttribute("data-added"), false);

  const svg = doc.querySelector("svg")!;
  assert.strictEquals(svg.tagName, "svg");
  assert.strictEquals(svg.getAttribute("viewBox"), "0 0 10 10");
  const useEl = doc.querySelector("use")!;
  assert.strictEquals(useEl.getAttribute("xlink:href"), "#icon");
  assert.strictEquals(useEl.hasAttribute("xlink:href"), true);
  assert.ok(useEl.getAttributeNames().includes("xlink:href"));
  useEl.setAttribute("href", "#other");
  assert.strictEquals(useEl.getAttribute("xlink:href"), "#icon");
  assert.strictEquals(useEl.getAttribute("href"), "#other");
  assert.equals(useEl.getAttributeNames(), ["xlink:href", "href"]);
  useEl.setAttribute("xlink:href", "#updated");
  assert.strictEquals(useEl.getAttribute("xlink:href"), "#updated");
  assert.strictEquals(useEl.getAttribute("href"), "#other");
  assert.equals(useEl.getAttributeNames(), ["xlink:href", "href"]);
  useEl.removeAttribute("xlink:href");
  assert.strictEquals(useEl.hasAttribute("xlink:href"), false);
  assert.strictEquals(useEl.getAttribute("href"), "#other");
});

test("script innerHTML keeps raw text", () => {
  using doc = parse("<script>if (a < b && c > d) {}</script>");
  const script = doc.querySelector("script");
  assert.ok(script);
  assert.strictEquals(script.innerHTML, "if (a < b && c > d) {}");
});

test("DOM mutations (append, prepend, replaceWith, remove) and parseFragment", () => {
  using frag = parseFragment('<ul id="list"><li class="mid">2</li></ul>');
  assert.strictEquals(frag.head, null);
  assert.strictEquals(frag.body, null);
  assert.strictEquals(frag.documentElement, null);
  assert.strictEquals(frag.querySelector("html"), null);

  const ul = frag.querySelector("ul")!;
  assert.strictEquals(ul.parentElement, null);
  assert.strictEquals(ul.closest("html"), null);

  ul.prepend('<li class="first">1</li>');
  ul.append('<li class="last">3</li>');
  assert.strictEquals(ul.children.length, 3);
  assert.strictEquals(ul.innerHTML, '<li class="first">1</li><li class="mid">2</li><li class="last">3</li>');

  ul.querySelector("li.mid")!.replaceWith('<li class="two">TWO</li>');
  assert.strictEquals(ul.children[1].textContent, "TWO");
  ul.querySelector("li.last")!.remove();
  assert.strictEquals(ul.children.length, 2);
  assert.strictEquals(frag.outerHTML, '<ul id="list"><li class="first">1</li><li class="two">TWO</li></ul>');
});

test("deterministic disposal via using & dispose(), hardened [Symbol.dispose], and GC/disposed errors", () => {
  const disposeDesc = Object.getOwnPropertyDescriptor(HtmlDocument.prototype, Symbol.dispose);
  assert.ok(disposeDesc !== undefined);
  assert.strictEquals(typeof disposeDesc!.value, "function");
  assert.strictEquals(disposeDesc!.value, HtmlDocument.prototype.dispose);
  assert.strictEquals(disposeDesc!.writable, false);
  assert.strictEquals(disposeDesc!.enumerable, false);
  assert.strictEquals(disposeDesc!.configurable, false);

  let leakedDoc: HtmlDocument | null = null;
  let leakedEl: HtmlElement | null = null;
  let leakedCl: ClassList | null = null;
  {
    using doc = parse('<div class="item">hello</div>');
    leakedDoc = doc;
    leakedEl = doc.querySelector("div.item")!;
    leakedCl = leakedEl.classList;
    assert.strictEquals(doc.disposed, false);
  }
  assert.strictEquals(leakedDoc!.disposed, true);
  // Idempotent second dispose
  leakedDoc!.dispose();
  assert.strictEquals(leakedDoc!.disposed, true);

  assertHtmlError(() => leakedDoc!.querySelector("div"), "VAEL_HTML_DISPOSED");
  assertHtmlError(() => leakedDoc!.title, "VAEL_HTML_DISPOSED");
  assertHtmlError(() => leakedEl!.textContent, "VAEL_HTML_DISPOSED");
  assertHtmlError(() => leakedEl!.setAttribute("id", "x"), "VAEL_HTML_DISPOSED");
  assertHtmlError(() => leakedCl!.add("x"), "VAEL_HTML_DISPOSED");
  assertHtmlError(() => leakedCl!.toString(), "VAEL_HTML_DISPOSED");
  assertHtmlError(() => [...leakedCl!], "VAEL_HTML_DISPOSED");
});

test("error codes, limits, non-constructible wrappers, and Proxy/options validation", () => {
  // Byte caps: maxBytes and cumulative mutation cap
  assertHtmlError(() => parse("<div>12345</div>", { maxBytes: 5 }), "VAEL_HTML_TOO_LARGE");
  assertHtmlError(() => parse("<p>ok</p>", { maxBytes: 0 }), "VAEL_HTML_INVALID_OPTION");
  assertHtmlError(() => parse("<p>ok</p>", { maxBytes: 64 * 1024 * 1024 + 1 }), "VAEL_HTML_INVALID_OPTION");
  assertHtmlError(() => parse("<p>ok</p>", { baseUrl: "not-a-valid-url" }), "VAEL_HTML_INVALID_URL");

  {
    using doc = parse("<div></div>", { maxBytes: 20 });
    const div = doc.querySelector("div")!;
    div.append("<span>1</span>"); // 11 + 14 = 25 <= 40
    assertHtmlError(() => div.append("<span>exceeds-budget</span>"), "VAEL_HTML_TOO_LARGE");
  }

  {
    using doc = parse("<div class='a'>x</div>");
    const div = doc.querySelector("div")!;
    assertHtmlError(() => doc.querySelector("div["), "VAEL_HTML_INVALID_SELECTOR");
    assertHtmlError(() => doc.querySelectorAll(""), "VAEL_HTML_INVALID_SELECTOR");
    assertHtmlError(() => div.matches("div >"), "VAEL_HTML_INVALID_SELECTOR");
    assertHtmlError(() => div.closest(":invalid("), "VAEL_HTML_INVALID_SELECTOR");
    assertHtmlError(() => div.setAttribute("bad name", "1"), "VAEL_HTML_INVALID_ATTRIBUTE");
    assertHtmlError(() => div.classList.add("bad token"), "VAEL_HTML_INVALID_OPTION");
    assertHtmlError(() => div.classList.add(""), "VAEL_HTML_INVALID_OPTION");
  }

  // Non-constructible classes
  assert.throws(() => new (HtmlDocument as unknown as { new (): unknown })(), TypeError);
  assert.throws(() => new (HtmlElement as unknown as { new (): unknown })(), TypeError);
  assert.throws(() => new (ClassList as unknown as { new (): unknown })(), TypeError);

  // Proxy, getter, array, symbol, and unknown option rejection
  const proxyOpts = new Proxy({ baseUrl: "https://example.com/" }, {});
  assert.throws(() => parse("<p>hi</p>", proxyOpts as unknown as Record<string, unknown>), TypeError);
  assert.throws(() => parseFragment("<p>hi</p>", proxyOpts as unknown as Record<string, unknown>), TypeError);

  const getterOpts = {};
  Object.defineProperty(getterOpts, "baseUrl", {
    enumerable: true,
    get() {
      return "https://example.com/";
    },
  });
  assert.throws(() => parse("<p>hi</p>", getterOpts as unknown as Record<string, unknown>), TypeError);
  assert.throws(() => parse("<p>hi</p>", [] as unknown as Record<string, unknown>), TypeError);
  assert.throws(() => parse("<p>hi</p>", { unknownOption: true } as unknown as Record<string, unknown>), TypeError);
  assert.throws(() => parse("<p/>", { unknownOption: undefined } as unknown as Record<string, unknown>), TypeError);
  {
    using okUndef = parse("<p>ok</p>", { baseUrl: undefined, maxBytes: undefined });
    assert.strictEquals(okUndef.querySelector("p")?.textContent, "ok");
  }

  // Receiver brand checks
  assert.throws(() => HtmlDocument.prototype.dispose.call({}), TypeError);
  assert.throws(() => HtmlElement.prototype.querySelector.call({}, "div"), TypeError);
  assert.throws(() => ClassList.prototype.toArray.call({}), TypeError);
});
