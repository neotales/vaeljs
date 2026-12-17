import test from "vael:test";
import assert from "vael:assert";
import { parse, HtmlError } from "vael:html";
import { render, compile } from "vael:template";
import { packBytesSync, unpackBytesSync } from "vael:archive";
import { mkdtempSync, writeTextFileSync, writeJsonSync, readJsonSync, readTextFileSync, walkSync, rmSync, readTextFileLines, mkdirSync } from "vael:fs";
import { platform } from "vael:os";

test("vael:html append keeps table rows and template contents", () => {
  const doc = parse(
    "<table id=\"t\"></table><template id=\"tpl\"><p>inside</p></template><a id=\"bad\" href=\"javascript:alert(1)\"></a><div id=\"c\" class=\"a b a\"></div>",
  );
  try {
    const table = doc.getElementById("t");
    table.append("<tr><td>cell</td></tr>");
    const html = table.outerHTML;
    assert.ok(html.includes("<tr>"), html);
    assert.ok(html.includes("cell"), html);
    assert.ok(!html.includes("data-vael-html-sentinel"), html);

    const tpl = doc.getElementById("tpl");
    assert.ok(tpl.innerHTML.includes("inside"), tpl.innerHTML);

    const bad = doc.getElementById("bad");
    assert.ok(String(bad.resolveUrl()).includes("javascript:"));
    assert.strictEquals(bad.resolveSafeUrl(), null);

    const list = doc.getElementById("c").classList;
    assert.strictEquals(list.value, list.toString());
    assert.strictEquals(list.value, "a b");

    const host = doc.getElementById("c");
    host.setTextContent("<b>nope</b>");
    assert.ok(host.innerHTML.includes("&lt;b&gt;"), host.innerHTML);
  } finally {
    doc.dispose();
  }
});

test("trusted URL still cannot break a quoted attribute", () => {
  const rendered = render(
    '<a href="{{ safeUrl .u }}">x</a>',
    { u: 'https://a.test/?x="onclick=1' },
    { htmlEscape: true },
  );
  assert.ok(rendered.startsWith('<a href="https://a.test/?x='), rendered);
  assert.ok(rendered.includes("&quot;") || rendered.includes("&#34;"), rendered);
  assert.ok(!rendered.includes('href="https://a.test/?x="'), rendered);
});

test("safeHtml is not emitted raw inside attributes", () => {
  const rendered = render(
    '<div title="{{ safeHtml .h }}">x</div>',
    { h: "<img src=x onerror=1>" },
    { htmlEscape: true },
  );
  assert.ok(!rendered.includes("<img"), rendered);
  assert.ok(rendered.includes("&lt;"), rendered);
});

test("explicit missingValue undefined matches the default", () => {
  const rendered = render("{{if .nope}}yes{{else}}no{{end}}", {}, { missingValue: undefined });
  assert.strictEquals(rendered, "no");
});

test("vael:template missingValue null guards optional fields", () => {
  const rendered = render("{{if .nope}}yes{{else}}no{{end}}", {}, { missingValue: "null" });
  assert.strictEquals(rendered, "no");
});

test("vael:template rejects an unbounded nesting depth instead of aborting", () => {
  let caught = false;
  try {
    render("x", {}, { maxNestingDepth: 100000 });
  } catch (err) {
    caught = true;
    assert.ok(err instanceof Error);
  }
  assert.strictEquals(caught, true);
});

test("vael:archive round-trips a colon path on POSIX and an empty tar", () => {
  if (platform !== "windows") {
    const packed = packBytesSync(
      [{ path: "logs/12:30.log", data: "x" }],
      { format: "tar" },
    );
    const entries = unpackBytesSync(packed, { format: "tar" });
    assert.strictEquals(entries.length, 1);
    assert.strictEquals(entries[0].path, "logs/12:30.log");
  } else {
    let caught = false;
    try {
      packBytesSync([{ path: "logs/12:30.log", data: "x" }], { format: "tar" });
    } catch (err) {
      caught = true;
      assert.strictEquals(err.code, "VAEL_ARCHIVE_UNSAFE_PATH");
    }
    assert.strictEquals(caught, true);
  }
  const empty = packBytesSync([], { format: "tar" });
  const unpacked = unpackBytesSync(empty, { format: "tar" });
  assert.strictEquals(unpacked.length, 0);
});

test("vael:fs walk clamps maxDepth above 64 instead of throwing", () => {
  const root = mkdtempSync();
  try {
    writeTextFileSync(`${root}/leaf.txt`, "ok");
    const shallow = [...walkSync(root, { maxDepth: 100 })];
    assert.ok(shallow.length >= 1);
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("HtmlError rejects unknown codes and isSameNode compares native identity", () => {
  assert.throws(() => new HtmlError("NOT_A_CODE", "x"), TypeError);
  const doc = parse('<div id="a"></div><span id="b"></span>');
  try {
    const one = doc.getElementById("a");
    const two = doc.querySelector("div");
    assert.strictEquals(one === two, false);
    assert.strictEquals(one.isSameNode(two), true);
    assert.strictEquals(one.isSameNode(doc.getElementById("b")), false);
    assert.strictEquals(one.isSameNode(null), false);
  } finally {
    doc.dispose();
  }
});

test("detached append past maxDepth is rejected without mutating", () => {
  const doc = parse('<div id="host"><span id="inner">x</span></div>', { maxDepth: 6 });
  try {
    const inner = doc.getElementById("inner");
    const before = inner.outerHTML;
    inner.remove();
    const docBefore = doc.outerHTML;
    const deep = `<div>${"<div>".repeat(6)}${"</div>".repeat(6)}</div>`;
    let caught = false;
    try {
      inner.append(deep);
    } catch (err) {
      caught = true;
      assert.strictEquals(err.code, "VAEL_HTML_TOO_LARGE");
    }
    assert.strictEquals(caught, true);
    assert.strictEquals(inner.outerHTML, before);
    caught = false;
    try {
      inner.prepend(deep);
    } catch (err) {
      caught = true;
      assert.strictEquals(err.code, "VAEL_HTML_TOO_LARGE");
    }
    assert.strictEquals(caught, true);
    assert.strictEquals(inner.outerHTML, before);
    inner.append("<b>ok</b>");
    assert.ok(inner.outerHTML.includes("<b>"), inner.outerHTML);
    assert.ok(!inner.outerHTML.includes("<div><div>"), inner.outerHTML);
    assert.strictEquals(doc.outerHTML, docBefore);
  } finally {
    doc.dispose();
  }
});

test("compiled template handle cap is 4096 (TMPL-07)", () => {
  const held = [];
  let failed = false;
  for (let i = 0; i < 4097; i++) {
    try {
      held.push(compile("x{{.a}}"));
    } catch (err) {
      failed = true;
      assert.ok(String(err.message).includes("4096"), String(err));
      break;
    }
  }
  assert.strictEquals(failed, true);
  assert.strictEquals(held.length, 4096);
});

test("writeJson round-trips supplementary characters in keys and values", () => {
  const root = mkdtempSync();
  const path = `${root}/emoji.json`;
  const value = { "😀": "😀" };
  try {
    writeJsonSync(path, value);
    const read = readJsonSync(path);
    assert.strictEquals(read["😀"], "😀");
    assert.strictEquals(Object.keys(read)[0], "😀");
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("writeJson observes each getter once", () => {
  const root = mkdtempSync();
  const path = `${root}/once.json`;
  let reads = 0;
  const value = {
    get n() {
      reads += 1;
      return reads;
    },
    toJSON() {
      return { n: this.n };
    },
  };
  try {
    writeJsonSync(path, value);
    assert.strictEquals(readTextFileSync(path), "{\"n\":1}");
    assert.strictEquals(reads, 1);
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("readTextFileLines next after a missing file stays done", async () => {
  const lines = readTextFileLines("/no/such/vael-batch-2a-lines.txt");
  let caught;
  try {
    await lines.next();
  } catch (err) {
    caught = err;
  }
  assert.ok(caught, "first next() rejects");
  const again = await lines.next();
  assert.strictEquals(again.done, true);
  assert.strictEquals(again.value, undefined);
});

test("readTextFileLines is directly async-iterable", async () => {
  const root = mkdtempSync();
  const path = `${root}/lines.txt`;
  try {
    writeTextFileSync(path, "a\nb\n");
    const lines = [];
    for await (const line of readTextFileLines(path)) lines.push(line);
    assert.equals(lines, ["a", "b"]);
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("walk skip prunes descendants when directories are not yielded", () => {
  const root = mkdtempSync();
  try {
    mkdirSync(`${root}/skip-me`);
    writeTextFileSync(`${root}/skip-me/hidden.txt`, "no");
    writeTextFileSync(`${root}/keep.txt`, "yes");
    const paths = [...walkSync(root, { includeDirs: false, skip: [/skip-me/] })].map((e) => e.path);
    assert.ok(paths.some((p) => p.endsWith("keep.txt")), paths.join(","));
    assert.ok(!paths.some((p) => p.includes("hidden")), paths.join(","));
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("allowDuplicateEntries true is accepted when limits omit it", () => {
  const packed = packBytesSync(
    [{ path: "one.txt", data: "ok" }],
    { format: "tar" },
  );
  assert.strictEquals(
    unpackBytesSync(packed, { format: "tar", allowDuplicateEntries: true }).length,
    1,
  );
});

test("conflicting allowDuplicateEntries sites throw TypeError", () => {
  const packed = packBytesSync([{ path: "one.txt", data: "ok" }], { format: "tar" });
  let caught;
  try {
    unpackBytesSync(packed, {
      format: "tar",
      allowDuplicateEntries: true,
      limits: { allowDuplicateEntries: false },
    });
  } catch (err) {
    caught = err;
  }
  assert.ok(caught instanceof TypeError, caught && caught.message);
});

test("disposed HTML document fails with VAEL_HTML_DISPOSED before using the fragment", () => {
  const doc = parse("<div id=\"a\"></div>");
  const el = doc.getElementById("a");
  doc.dispose();
  let caught;
  try {
    el.append("x".repeat(4096));
  } catch (err) {
    caught = err;
  }
  assert.strictEquals(caught && caught.code, "VAEL_HTML_DISPOSED");
});

test("vael:archive packBytesSync accepts explicit limits", () => {
  const packed = packBytesSync(
    [{ path: "one.txt", data: "ok" }],
    { format: "tar", limits: { maxEntries: 1 } },
  );
  assert.strictEquals(unpackBytesSync(packed, { format: "tar" }).length, 1);
});
