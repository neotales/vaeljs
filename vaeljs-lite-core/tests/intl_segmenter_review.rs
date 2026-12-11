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
