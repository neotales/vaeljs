#![cfg(feature = "intl-segmenter")]
use vaeljs_lite_core::Runtime;

fn check(source: &str) {
    Runtime::new()
        .unwrap()
        .run_source("segmenter-review.js", source)
        .unwrap();
}

#[test]
fn preserves_lone_surrogates() {
    check(
        r#"
for (const granularity of ['grapheme', 'word', 'sentence']) {
  const input = 'a\ud800\u0301\udc00😀b';
  const segments = Array.from(new Intl.Segmenter('en', { granularity }).segment(input));
  if (segments.map(x => x.segment).join('') !== input) throw Error('lost UTF-16 units');
  for (const x of segments) if (x.segment !== input.slice(x.index, x.index + x.segment.length)) throw Error('bad offset');
  for (const unit of ['\ud800', '\udc00']) {
    const entry = segments.find(x => x.segment === unit);
    if (!entry || entry.segment.length !== 1) throw Error('lone surrogate was not a single segment');
  }
}
"#,
    );
}
#[test]
fn coerces_options_and_indices() {
    check(
        r#"
const s = new Intl.Segmenter().segment('abc');
if (s.containing().segment !== 'a' || s.containing(NaN).segment !== 'a') throw Error('NaN index');
for (const index of [1n, Object(1n)]) { let ok = false; try { s.containing(index); } catch (e) { ok = e instanceof TypeError; } if (!ok) throw Error('BigInt'); }
let ok = false; try { new Intl.Segmenter(undefined, null); } catch (e) { ok = e instanceof TypeError; } if (!ok) throw Error('null options');
new Intl.Segmenter(undefined, 1);
if (new Intl.Segmenter(undefined, {granularity: {toString() { return 'word'; }}}).resolvedOptions().granularity !== 'word') throw Error('option coercion');
"#,
    );
}
#[test]
fn canonicalizes_locales() {
    check(
        r#"
const locales = Intl.Segmenter.supportedLocalesOf(['EN-us', 'en-US', 'fr-latn-fr']);
if (JSON.stringify(locales) !== '["en-US","fr-Latn-FR"]') throw Error('canonicalization');
"#,
    );
}
#[test]
fn validates_matcher() {
    check(
        r#"
for (const fn of [() => new Intl.Segmenter('en', {localeMatcher: 'bad'}), () => Intl.Segmenter.supportedLocalesOf('en', {localeMatcher: 'bad'})]) { let ok = false; try { fn(); } catch(e) { ok = e instanceof RangeError; } if (!ok) throw Error('matcher'); }
"#,
    );
}
#[test]
fn validates_matcher_null_and_symbol() {
    check(
        r#"
for (const fn of [
  () => new Intl.Segmenter('en', { localeMatcher: null }),
  () => Intl.Segmenter.supportedLocalesOf('en', { localeMatcher: null })
]) { let ok = false; try { fn(); } catch (e) { ok = e instanceof RangeError; } if (!ok) throw Error('null matcher'); }
for (const fn of [
  () => new Intl.Segmenter('en', { localeMatcher: Symbol('x') }),
  () => Intl.Segmenter.supportedLocalesOf('en', { localeMatcher: Symbol('x') })
]) { let ok = false; try { fn(); } catch (e) { ok = e instanceof TypeError; } if (!ok) throw Error('symbol matcher'); }
for (const fn of [
  () => new Intl.Segmenter('en', null),
  () => Intl.Segmenter.supportedLocalesOf('en', null)
]) { let ok = false; try { fn(); } catch (e) { ok = e instanceof TypeError; } if (!ok) throw Error('null options'); }
"#,
    );
}
#[test]
fn rejects_duplicate_variants() {
    check(
        r#"
for (const fn of [
  () => new Intl.Segmenter('de-DE-1901-1901'),
  () => Intl.Segmenter.supportedLocalesOf('de-DE-1901-1901'),
  () => new Intl.Segmenter('sl-ROZAJ-BISKE-rozaj')
]) { let ok = false; try { fn(); } catch (e) { ok = e instanceof RangeError; } if (!ok) throw Error('duplicate variant'); }
// Distinct variants are valid and canonicalized in sorted order like Node.
const ok = Intl.Segmenter.supportedLocalesOf('sl-ROZAJ-BISKE');
if (JSON.stringify(ok) !== '["sl-biske-rozaj"]') throw Error('variant canonicalization: ' + JSON.stringify(ok));
"#,
    );
}
#[test]
fn resolves_canonical_locale() {
    check(
        r#"
const cases = [['ZH-HANT-TW', 'zh-Hant-TW'], ['EN-us', 'en-US'], ['sr-CYRL-RS', 'sr-Cyrl-RS'], ['fr', 'fr']];
for (const [input, expected] of cases) {
  const actual = new Intl.Segmenter(input).resolvedOptions().locale;
  if (actual !== expected) throw Error(input + ' -> ' + actual + ', expected ' + expected);
}
// Constructor input deduplicates too.
if (new Intl.Segmenter(['en-US', 'EN-us', 'fr-LATN-fr']).resolvedOptions().locale !== 'en-US') throw Error('constructor did not dedupe/canonicalize');
"#,
    );
}
#[test]
fn canonicalizes_deprecated_aliases() {
    check(
        r#"
const locales = Intl.Segmenter.supportedLocalesOf(
  ['iw', 'he', 'in', 'id', 'ji', 'jw', 'mo', 'tl', 'sh', 'cmn']
);
const expected = '["he","id","yi","jv","ro","fil","sr-Latn","zh"]';
if (JSON.stringify(locales) !== expected) throw Error('alias dedup: ' + JSON.stringify(locales));
if (new Intl.Segmenter('iw').resolvedOptions().locale !== 'he') throw Error('iw resolved locale');
if (new Intl.Segmenter('in').resolvedOptions().locale !== 'id') throw Error('in resolved locale');
const regions = Intl.Segmenter.supportedLocalesOf(['en-BU', 'en-DD', 'en-SU', 'en-UK']);
if (JSON.stringify(regions) !== '["en-MM","en-DE","en-RU","en-GB"]') throw Error('region aliases: ' + JSON.stringify(regions));
const grandfathered = Intl.Segmenter.supportedLocalesOf(['zh-guoyu', 'zh-hakka', 'zh-xiang', 'art-lojban', 'cel-gaulish']);
if (JSON.stringify(grandfathered) !== '["zh","hak","hsn","jbo","xtg"]') throw Error('grandfathered: ' + JSON.stringify(grandfathered));
"#,
    );
}

#[test]
fn rejects_private_use_only_tags() {
    check(
        r#"
for (const fn of [
  () => new Intl.Segmenter('x-test'),
  () => new Intl.Segmenter(['x-private']),
  () => Intl.Segmenter.supportedLocalesOf('x-test')
]) { let ok = false; try { fn(); } catch (e) { ok = e instanceof RangeError; } if (!ok) throw Error('accepted private-use-only tag'); }
// A private-use section after a real language remains valid.
const ok = Intl.Segmenter.supportedLocalesOf('en-x-test');
if (JSON.stringify(ok) !== '["en-x-test"]') throw Error('private-use section: ' + JSON.stringify(ok));
"#,
    );
}

#[test]
fn rejects_malformed_tags() {
    check(
        r#"
for (const tag of ['', 'e', 'en-', '-en', 'en--US', 'en-US-', 'en-abcdefghi', 'en-US-x', '123']) {
  let ok = false; try { new Intl.Segmenter(tag); } catch (e) { ok = e instanceof RangeError; } if (!ok) throw Error('accepted: ' + JSON.stringify(tag));
}
"#,
    );
}

#[test]
fn list_format_omitted_list_and_honest_locales() {
    check(
        r#"
const lf = new Intl.ListFormat('en');
if (lf.format() !== '' || lf.format(undefined) !== '') throw Error('format(undefined) must be empty');
if (JSON.stringify(lf.formatToParts()) !== '[]' || JSON.stringify(lf.formatToParts(undefined)) !== '[]') throw Error('formatToParts(undefined) must be []');
if (JSON.stringify(Intl.ListFormat.supportedLocalesOf(['zz'])) !== '[]') throw Error('zz must not be supported');
if (new Intl.ListFormat('zz').resolvedOptions().locale !== 'en') throw Error('zz must resolve honestly to en');
if (new Intl.ListFormat('zz').format(['a', 'b', 'c']) !== 'a, b, and c') throw Error('zz fallback must use English patterns');
// Sec L7/Reviewer #1: Lite supports strictly en/en-US.
if (JSON.stringify(Intl.ListFormat.supportedLocalesOf(['en', 'en-US', 'en-GB', 'fr', 'zz'])) !== JSON.stringify(['en', 'en-US'])) throw Error('supportedLocalesOf must claim only en/en-US: ' + JSON.stringify(Intl.ListFormat.supportedLocalesOf(['en', 'en-US', 'en-GB', 'fr', 'zz'])));
for (const loc of ['en-GB', 'fr', 'es', 'zz']) {
  if (new Intl.ListFormat(loc).resolvedOptions().locale !== 'en') throw Error(loc + ' must fall back honestly to en');
}
// Sec L7: poisoned [Symbol.hasInstance] (own property on the constructor,
// shadowing Function.prototype's non-configurable one) must not let a
// plain call re-initialize an existing ListFormat (new.target guard).
Object.defineProperty(Intl.ListFormat, Symbol.hasInstance, {value: function () { return true; }, configurable: true});
try {
  let ok = false;
  try { Reflect.apply(Intl.ListFormat, lf, ['en-US', {type: 'unit'}]); } catch (e) { ok = true; }
  if (!ok) throw Error('plain ListFormat call with poisoned hasInstance must throw');
} finally { delete Intl.ListFormat[Symbol.hasInstance]; }
if (lf.resolvedOptions().locale !== 'en' || lf.resolvedOptions().type !== 'conjunction') throw Error('poisoned hasInstance re-initialized existing ListFormat');
"#,
    );
}

#[test]
fn list_format_rejects_pollution_tags_and_hostile_locale_lists() {
    check(
        r#"
for (const bad of ['constructor', '__proto__']) {
  let ok = false; try { new Intl.ListFormat(bad); } catch (e) { ok = e instanceof RangeError; }
  if (!ok) throw Error(bad + ' constructor must be RangeError');
  ok = false; try { Intl.ListFormat.supportedLocalesOf([bad]); } catch (e) { ok = e instanceof RangeError; }
  if (!ok) throw Error(bad + ' supportedLocalesOf must be RangeError');
}
// Hostile array-like locales fail immediately with TypeError/RangeError.
for (const bad of [{length: Infinity}, {length: 1000000000}, {length: -1}, {length: 1.5}, {length: '2'}]) {
  let ok = false; try { new Intl.ListFormat(bad); } catch (e) { ok = e instanceof TypeError || e instanceof RangeError; }
  if (!ok) throw Error('hostile length accepted: ' + JSON.stringify(bad));
}
for (const bad of [{length: 1, 0: 42}, {length: 2, 0: 'en', 1: null}, {length: 1, 0: {}}]) {
  let ok = false; try { new Intl.ListFormat(bad); } catch (e) { ok = e instanceof TypeError; }
  if (!ok) throw Error('non-string locale element accepted');
}
// Over-long tags are capped before structural parsing work.
let ok = false; try { new Intl.ListFormat('en-' + 'a'.repeat(300)); } catch (e) { ok = e instanceof RangeError; }
if (!ok) throw Error('over-long tag must be RangeError');
// Polluted Object.prototype option values must not be injected: option
// reads stop before Object.prototype.
Object.prototype.localeMatcher = 'bogus';
Object.prototype.type = 'bogus';
try {
  const resolved = new Intl.ListFormat('en', {}).resolvedOptions();
  if (resolved.type !== 'conjunction') throw Error('polluted Object.prototype.type leaked: ' + resolved.type);
} finally {
  delete Object.prototype.localeMatcher;
  delete Object.prototype.type;
}
// A poisoned Array.prototype.indexOf must not break type/style checks.
const origIndexOf = Array.prototype.indexOf;
Array.prototype.indexOf = function () { return -1; };
try {
  if (new Intl.ListFormat('en', {type: 'unit', style: 'narrow'}).format(['a', 'b']) !== 'a b') throw Error('indexOf poison broke unit narrow');
} finally { Array.prototype.indexOf = origIndexOf; }
// Inherited (non-Object.prototype) option values still apply.
if (new Intl.ListFormat('en', Object.create({type: 'unit'})).resolvedOptions().type !== 'unit') throw Error('inherited type option ignored');
"#,
    );
}

#[test]
fn list_format_item_and_char_caps_close_iterator() {
    check(
        r#"
const lf = new Intl.ListFormat('en');
// Item cap: 65537 items is rejected BEFORE appending the excess item.
let closed = false;
let produced = 0;
const huge = { [Symbol.iterator]() { return {
  next() { produced++; return produced <= 70000 ? {done: false, value: 'a'} : {done: true}; },
  return() { closed = true; return {done: true}; }
}; } };
let ok = false; try { lf.format(huge); } catch (e) { ok = e instanceof RangeError; }
if (!ok) throw Error('item cap must be RangeError');
if (!closed) throw Error('iterator not closed on item-cap failure');
if (produced > 65537) throw Error('item cap not enforced before append, produced=' + produced);
// Character cap: cumulative budget enforced before appending.
const big = 'a'.repeat(9 * 1024 * 1024);
ok = false; try { lf.format([big, big]); } catch (e) { ok = e instanceof RangeError; }
if (!ok) throw Error('char cap must be RangeError');
// Exactly at the limits still works for a single huge string under the cap.
if (lf.format(['a'.repeat(1024)]).length !== 1024) throw Error('under-cap format broke');
"#,
    );
}

#[test]
fn list_format_exact_non_english_patterns() {
    // Reviewer #1: Lite claims only en/en-US. Non-English locales are not
    // supported and fall back honestly to English patterns (unlike V8,
    // whose ICU supports them — the shared JS test branches on engine).
    check(
        r#"
const cases = [
  ['fr', undefined, ['a', 'b'], 'a and b'],
  ['fr', undefined, ['a', 'b', 'c'], 'a, b, and c'],
  ['fr', {type: 'unit'}, ['a', 'b', 'c'], 'a, b, c'],
  ['fr', {style: 'narrow'}, ['a', 'b'], 'a, b'],
  ['de', {type: 'unit'}, ['a', 'b'], 'a, b'],
  ['de', {type: 'unit'}, ['a', 'b', 'c'], 'a, b, c'],
  ['de', undefined, ['a', 'b', 'c'], 'a, b, and c'],
  ['es', {type: 'unit', style: 'short'}, ['a', 'b', 'c'], 'a, b, c'],
  ['es', {type: 'unit'}, ['a', 'b'], 'a, b'],
  ['ja', undefined, ['a', 'b', 'c'], 'a, b, and c'],
  ['ja', {type: 'disjunction'}, ['a', 'b'], 'a or b'],
  ['ja', {type: 'disjunction'}, ['a', 'b', 'c'], 'a, b, or c'],
  ['ja', {type: 'unit', style: 'narrow'}, ['a', 'b', 'c'], 'a b c'],
  ['en-GB', undefined, ['a', 'b', 'c'], 'a, b, and c'],
];
for (const [locale, options, list, expected] of cases) {
  const actual = new Intl.ListFormat(locale, options).format(list);
  if (actual !== expected) throw Error(locale + ' ' + JSON.stringify(options) + ': ' + JSON.stringify(actual) + ' !== ' + JSON.stringify(expected));
}
const parts = new Intl.ListFormat('ja', {type: 'unit', style: 'narrow'}).formatToParts(['a', 'b']);
if (JSON.stringify(parts) !== JSON.stringify([{type: 'element', value: 'a'}, {type: 'literal', value: ' '}, {type: 'element', value: 'b'}])) throw Error('fallback unit narrow parts: ' + JSON.stringify(parts));
// Supported locales are exactly en/en-US (canonical forms kept).
const supported = Intl.ListFormat.supportedLocalesOf(['en-US', 'fr', 'zz', 'EN-us', 'de-DE', 'ja-JP', 'es']);
if (JSON.stringify(supported) !== JSON.stringify(['en-US'])) throw Error('supported: ' + JSON.stringify(supported));
if (JSON.stringify(Intl.ListFormat.supportedLocalesOf(['en', 'en-US', 'en-GB', 'fr', 'zz'])) !== JSON.stringify(['en', 'en-US'])) throw Error('supportedLocalesOf en/en-US strictness');
if (new Intl.ListFormat('fr-FR').resolvedOptions().locale !== 'en') throw Error('fr-FR must fall back to en');
if (new Intl.ListFormat(['zz', 'de']).resolvedOptions().locale !== 'en') throw Error('no supported locale must fall back to en');
if (new Intl.ListFormat(['zz', 'en-US']).resolvedOptions().locale !== 'en-US') throw Error('first supported locale must win');
"#,
    );
}
