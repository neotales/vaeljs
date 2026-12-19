//! Pure-Rust `Intl.Segmenter` for QuickJS.
//!
//! QuickJS-NG does not ship ECMA-402 `Intl`, so packages that only need
//! grapheme, word, or sentence segmentation (`string-width`, `wrap-ansi`,
//! `yargs`, `ora`, `boxen`, `cliui`, and `slice-ansi`) fail on `vjs-lite`.
//! Full `Intl` needs multi-megabyte CLDR tables; UAX #29 segmentation does not.
//! This module installs `globalThis.Intl.Segmenter` backed by the pure-Rust
//! `unicode-segmentation` crate (plus a pure-JS `Intl.ListFormat` sharing
//! the same locale canonicalization), with no ICU, C dependency, or `wasm32`
//! exclusion. Segmentation is locale-independent here, so requested locales are
//! validated and canonicalized (BCP 47 casing, deprecated alias replacement,
//! variant sorting, duplicate-variant rejection, private-use-only rejection),
//! deduplicated, and echoed but do not change the boundaries.
//!
//! JavaScript string indices are UTF-16 code-unit offsets, not UTF-8 byte
//! offsets. The host function converts every boundary to a UTF-16 offset so
//! astral characters, emoji sequences, and surrogate pairs report the same
//! `index` values as V8.

use rquickjs::{Array, Ctx, Exception, Function, Result};
use unicode_segmentation::UnicodeSegmentation;

/// Installs `Intl.Segmenter` unless the embedder already provided one.
///
/// The host bridge is a single temporary global, removed immediately after the
/// installer captures it. A build without the `intl-segmenter` feature never
/// calls this function, so `--no-default-features` leaves QuickJS's global
/// object untouched.
pub(super) fn install(ctx: &Ctx<'_>) -> Result<()> {
    let already: bool = ctx.eval(
        "typeof globalThis.Intl === 'object' && globalThis.Intl !== null \
         && typeof globalThis.Intl.Segmenter === 'function' \
         && typeof globalThis.Intl.ListFormat === 'function'",
    )?;
    if already {
        return Ok(());
    }
    ctx.globals().set(
        "__vaelIntlSegment",
        Function::new(ctx.clone(), host_segment)?,
    )?;
    ctx.eval::<(), _>(SEGMENTER_SOURCE)?;
    ctx.eval::<(), _>("delete globalThis.__vaelIntlSegment;")?;
    Ok(())
}

fn host_segment<'js>(ctx: Ctx<'js>, granularity: String, input: String) -> Result<Array<'js>> {
    let parts: Vec<&str> = match granularity.as_str() {
        "grapheme" => input.grapheme_indices(true).map(|(_, part)| part).collect(),
        "word" => input.split_word_bounds().collect(),
        "sentence" => input.split_sentence_bounds().collect(),
        _ => {
            return Err(Exception::throw_range(
                &ctx,
                "Intl.Segmenter granularity must be grapheme, word, or sentence",
            ));
        }
    };
    let is_word = granularity == "word";
    let list = Array::new(ctx.clone())?;
    let mut utf16_offset = 0usize;
    for (index, part) in parts.iter().enumerate() {
        let entry = Array::new(ctx.clone())?;
        entry.set(0, utf16_offset as f64)?;
        entry.set(1, *part)?;
        if is_word {
            entry.set(2, part.chars().any(char::is_alphanumeric))?;
        }
        list.set(index, entry)?;
        utf16_offset += part.encode_utf16().count();
    }
    Ok(list)
}

const SEGMENTER_SOURCE: &str = r#"(function () {
  "use strict";
  var hostSegment = __vaelIntlSegment;

  // Boot-captured intrinsics: every helper below goes through these
  // captures (taken while the realm is still pristine at install time),
  // never through live prototype lookups guest code could poison.
  var fnCall = Function.prototype.call;
  var reflectApplyB = Reflect.apply;
  var objCoerce = Object;
  var objDefineProperty = Object.defineProperty;
  var objCreate = Object.create;
  var objGetPrototypeOf = Object.getPrototypeOf;
  var objPrototype = Object.prototype;
  var objHasOwn = fnCall.bind(Object.prototype.hasOwnProperty);
  var weakMapGetB = fnCall.bind(WeakMap.prototype.get);
  var weakMapSetB = fnCall.bind(WeakMap.prototype.set);
  var symIteratorB = Symbol.iterator;
  var symToStringTagB = Symbol.toStringTag;
  var stringCoerceB = String;
  var stringToLowerCaseB = fnCall.bind(String.prototype.toLowerCase);
  var stringToUpperCaseB = fnCall.bind(String.prototype.toUpperCase);
  var stringSliceB = fnCall.bind(String.prototype.slice);
  var stringIndexOfB = fnCall.bind(String.prototype.indexOf);
  var stringCharCodeAtB = fnCall.bind(String.prototype.charCodeAt);
  var regExpTestB = fnCall.bind(RegExp.prototype.test);
  var numIsIntegerB = Number.isInteger;
  var numberIsNaNB = Number.isNaN;
  var mathTruncB = Math.trunc;
  var globalIsFiniteB = isFinite;
  var arraySortB = fnCall.bind(Array.prototype.sort);

  function defineVal(target, key, value) {
    var desc = {
      __proto__: null,
      value: value,
      writable: true,
      enumerable: true,
      configurable: true
    };
    objDefineProperty(target, key, desc);
  }

  function arrDefine(arr, value) {
    objDefineProperty(arr, arr.length, {
      __proto__: null,
      value: value,
      writable: true,
      enumerable: true,
      configurable: true
    });
  }

  function splitOnDash(str) {
    var out = [];
    var start = 0;
    for (;;) {
      var idx = stringIndexOfB(str, "-", start);
      if (idx === -1) {
        arrDefine(out, stringSliceB(str, start));
        break;
      }
      arrDefine(out, stringSliceB(str, start, idx));
      start = idx + 1;
    }
    return out;
  }

  // Ordinary dictionary-member lookup that walks the prototype chain but
  // stops before `Object.prototype`, so a polluted `Object.prototype`
  // cannot inject option values.
  function listReadOption(options, key) {
    var current = options;
    while (current !== null && current !== undefined && current !== objPrototype) {
      if (objHasOwn(current, key)) return current[key];
      current = objGetPrototypeOf(current);
    }
    return undefined;
  }

  var IntlObject = globalThis.Intl;
  if (typeof IntlObject !== "object" || IntlObject === null) {
    IntlObject = {};
    globalThis.Intl = IntlObject;
  }
  var ALPHA = /^[A-Za-z]+$/;
  var ALPHANUM = /^[A-Za-z0-9]+$/;
  var REGION_RE = /^[0-9]{3}$/;
  var VARIANT4_RE = /^[0-9][A-Za-z0-9]{3}$/;

  // Deprecated BCP 47 / CLDR aliases, verified against Node's
  // `Intl.getCanonicalLocales`. Null-prototype tables: lookups for
  // `"constructor"` / `"__proto__"` must miss cleanly (proper RangeError
  // from structural validation) instead of resolving through
  // `Object.prototype`, and guest pollution can never plant aliases.
  var FULL_TAG_ALIASES = {
    __proto__: null,
    "zh-guoyu": "zh",
    "zh-hakka": "hak",
    "zh-xiang": "hsn",
    "art-lojban": "jbo",
    "cel-gaulish": "xtg",
    "ja-latn-hepburn-heploc": "ja-latn-alalc97"
  };
  var LANGUAGE_ALIASES = {
    __proto__: null,
    iw: "he",
    in: "id",
    ji: "yi",
    jw: "jv",
    mo: "ro",
    tl: "fil",
    cmn: "zh",
    sh: "sr-Latn"
  };
  var SCRIPT_ALIASES = { __proto__: null, qaai: "Zinh" };
  var REGION_ALIASES = {
    __proto__: null,
    an: "CW", bu: "MM", cs: "RS", dd: "DE", fx: "FR", nh: "VU", pz: "PA",
    rh: "ZW", su: "RU", tp: "TL", uk: "GB", vd: "VN", yd: "YE", yu: "RS",
    zr: "CD"
  };
  var VARIANT_ALIASES = { __proto__: null, heploc: "alalc97" };

  function invalidTag(tag) {
    return new RangeError("invalid language tag: " + tag);
  }

  // Parses a Unicode BCP 47 language tag (structurally valid `langtag` form
  // only), rejects malformed structure, duplicate variants/extensions, and
  // private-use-only tags such as `x-test`, applies ECMA-402 alias
  // canonicalization, sorts variants, and returns the canonical form. Throws
  // RangeError on failure.
  function canonicalizeLocale(tag) {
    if (typeof tag !== "string") throw new TypeError("locale must be a string");
    if (tag.length > 256) throw new RangeError("invalid language tag");
    var lower = stringToLowerCaseB(tag);
    var mapped = FULL_TAG_ALIASES[lower];
    if (mapped !== undefined) tag = mapped;
    var parts = splitOnDash(tag);
    for (var p = 0; p < parts.length; p++) {
      if (parts[p].length === 0) throw invalidTag(tag);
    }

    // language: 2-3 or 5-8 alpha. UTS 35's `unicode_language_subtag` excludes
    // 4-letter values (reserved) and single letters (`x` starts private use,
    // which is not a standalone Unicode locale identifier).
    if (!regExpTestB(ALPHA, parts[0]) || parts[0].length === 1 || parts[0].length === 4 ||
        parts[0].length > 8) {
      throw invalidTag(tag);
    }
    var language = stringToLowerCaseB(parts[0]);
    var i = 1;

    // script: exactly 4 alpha
    var script;
    if (i < parts.length && regExpTestB(ALPHA, parts[i]) && parts[i].length === 4) {
      script = stringToUpperCaseB(stringSliceB(parts[i], 0, 1)) +
        stringToLowerCaseB(stringSliceB(parts[i], 1));
      i++;
    }

    // region: 2 alpha or 3 digits
    var region;
    if (i < parts.length &&
        ((regExpTestB(ALPHA, parts[i]) && parts[i].length === 2) ||
         regExpTestB(REGION_RE, parts[i]))) {
      region = stringToUpperCaseB(parts[i]);
      i++;
    }

    // variants: 5-8 alphanum, or 4 alphanum starting with a digit. Case
    // variants of the same subtag are duplicates and are rejected.
    // O(1) null-prototype seen-map (no O(N^2) linear scans).
    var variants = [];
    var variantSeen = objCreate(null);
    while (i < parts.length &&
           ((regExpTestB(ALPHANUM, parts[i]) && parts[i].length >= 5 && parts[i].length <= 8) ||
            regExpTestB(VARIANT4_RE, parts[i]))) {
      var variant = stringToLowerCaseB(parts[i]);
      if (objHasOwn(variantSeen, variant)) throw new RangeError("duplicate variant: " + parts[i]);
      defineVal(variantSeen, variant, true);
      arrDefine(variants, variant);
      i++;
    }

    // Apply deprecated aliases after structural parsing. A language alias may
    // carry a script (`sh` -> `sr-Latn`), but an explicit script wins.
    var languageAlias = LANGUAGE_ALIASES[language];
    if (languageAlias !== undefined) {
      var aliasParts = splitOnDash(languageAlias);
      language = aliasParts[0];
      if (aliasParts.length > 1 && script === undefined) script = aliasParts[1];
    }
    if (script !== undefined) {
      var scriptAlias = SCRIPT_ALIASES[stringToLowerCaseB(script)];
      if (scriptAlias !== undefined) script = scriptAlias;
    }
    if (region !== undefined) {
      var regionAlias = REGION_ALIASES[stringToLowerCaseB(region)];
      if (regionAlias !== undefined) region = regionAlias;
    }
    for (var v = 0; v < variants.length; v++) {
      var variantAlias = VARIANT_ALIASES[variants[v]];
      if (variantAlias !== undefined) variants[v] = variantAlias;
    }
    arraySortB(variants);

    var out = [];
    arrDefine(out, language);
    if (script !== undefined) arrDefine(out, script);
    if (region !== undefined) arrDefine(out, region);
    for (var w = 0; w < variants.length; w++) arrDefine(out, variants[w]);

    // extensions: singleton (alphanumeric except x/x) then 1+ subtags of 2-8
    var singletonSeen = objCreate(null);
    while (i < parts.length && parts[i].length === 1 && regExpTestB(ALPHANUM, parts[i]) &&
           stringToLowerCaseB(parts[i]) !== "x") {
      var singleton = stringToLowerCaseB(parts[i]);
      if (objHasOwn(singletonSeen, singleton)) {
        throw new RangeError("duplicate extension singleton: " + parts[i]);
      }
      defineVal(singletonSeen, singleton, true);
      arrDefine(out, singleton);
      i++;
      var extensionCount = 0;
      while (i < parts.length && regExpTestB(ALPHANUM, parts[i]) &&
             parts[i].length >= 2 && parts[i].length <= 8) {
        arrDefine(out, stringToLowerCaseB(parts[i]));
        i++;
        extensionCount++;
      }
      if (extensionCount === 0) throw invalidTag(tag);
    }

    // private-use section: x-<subtag>+
    if (i < parts.length && stringToLowerCaseB(parts[i]) === "x") {
      arrDefine(out, "x");
      i++;
      var privateCount = 0;
      while (i < parts.length && regExpTestB(ALPHANUM, parts[i]) &&
             parts[i].length >= 1 && parts[i].length <= 8) {
        arrDefine(out, stringToLowerCaseB(parts[i]));
        i++;
        privateCount++;
      }
      if (privateCount === 0) throw invalidTag(tag);
    }

    if (i !== parts.length) throw invalidTag(tag);
    var joined = out[0];
    for (var k = 1; k < out.length; k++) joined += "-" + out[k];
    return joined;
  }

  function validateLocaleMatcher(options) {
    var matcher = listReadOption(options, "localeMatcher");
    if (matcher === undefined) return;
    if (typeof matcher === "symbol") throw new TypeError("localeMatcher cannot be a symbol");
    matcher = stringCoerceB(matcher);
    if (matcher !== "lookup" && matcher !== "best fit") {
      throw new RangeError("invalid localeMatcher");
    }
  }

  // CanonicalizeLocaleList: coerce to a list of tags, validate + canonicalize
  // each one, and deduplicate by canonical form while preserving order.
  // Array-like `locales` are hardened: `.length` is read ONCE and must be a
  // non-negative integer <= 1024 (so `{ length: Infinity }` / `{ length:
  // 1e9 }` fails immediately instead of looping), each element is read once
  // and must be a string before anything is pushed, and duplicates are
  // detected through a null-prototype seen-map (O(1), no O(N^2) scans).
  var MAX_LOCALES = 1024;
  var MAX_LOCALE_TAG_CHARS = 256;

  function toLocaleList(locales) {
    if (locales === undefined) return [];
    var list = [];
    if (typeof locales === "string") {
      if (locales.length > MAX_LOCALE_TAG_CHARS) {
        throw new RangeError("invalid language tag");
      }
      arrDefine(list, locales);
    } else if (locales !== null && typeof locales === "object") {
      var len = locales.length;
      if (typeof len !== "number" || !numIsIntegerB(len)) {
        throw new TypeError("locales length must be a non-negative integer");
      }
      if (len < 0) {
        throw new TypeError("locales length must be a non-negative integer");
      }
      if (len > MAX_LOCALES) {
        throw new RangeError("locales list exceeds the maximum locale count");
      }
      for (var i = 0; i < len; i++) {
        var element = locales[i];
        if (typeof element !== "string") throw new TypeError("locale must be a string");
        if (element.length > MAX_LOCALE_TAG_CHARS) {
          throw new RangeError("invalid language tag");
        }
        arrDefine(list, element);
      }
    } else {
      throw new TypeError("locales must be a string or an array of strings");
    }
    var canonical = [];
    var seen = objCreate(null);
    for (var j = 0; j < list.length; j++) {
      var tag = canonicalizeLocale(list[j]);
      if (!objHasOwn(seen, tag)) {
        defineVal(seen, tag, true);
        arrDefine(canonical, tag);
      }
    }
    return canonical;
  }

  function makeSegment(granularity, input, entry) {
    // The host receives a well-formed surrogate-substituted copy. Slice the
    // original so segment text retains any unpaired UTF-16 code units.
    var value = { segment: stringSliceB(input, entry[0], entry[0] + entry[1].length), index: entry[0], input: input };
    if (granularity === "word") value.isWordLike = Boolean(entry[2]);
    return value;
  }

  function Segments(granularity, input, entries) {
    this._granularity = granularity;
    this._input = input;
    this._entries = entries;
  }

  objDefineProperty(Segments.prototype, symIteratorB, {
    configurable: true,
    writable: true,
    value: function* iterateSegments() {
      for (var i = 0; i < this._entries.length; i++) {
        yield makeSegment(this._granularity, this._input, this._entries[i]);
      }
    }
  });

  objDefineProperty(Segments.prototype, "containing", {
    configurable: true,
    writable: true,
    value: function containing(codeUnitIndex) {
      var index = +codeUnitIndex;
      if (numberIsNaNB(index)) index = 0;
      if (!globalIsFiniteB(index)) return undefined;
      index = mathTruncB(index);
      if (index < 0) return undefined;
      for (var i = 0; i < this._entries.length; i++) {
        var entry = this._entries[i];
        var start = entry[0];
        if (index >= start && index < start + entry[1].length) {
          return makeSegment(this._granularity, this._input, entry);
        }
      }
      return undefined;
    }
  });

  function Segmenter(locales, options) {
    if (!(this instanceof Segmenter)) {
      throw new TypeError("Constructor Intl.Segmenter requires 'new'");
    }
    var requested = toLocaleList(locales);
    var granularity = "grapheme";
    if (options !== undefined) {
      if (options === null) throw new TypeError("options must not be null");
      options = objCoerce(options);
      validateLocaleMatcher(options);
      var value = listReadOption(options, "granularity");
      if (value !== undefined) {
        if (typeof value === "symbol") throw new TypeError("granularity cannot be a symbol");
        value = stringCoerceB(value);
        if (value !== "grapheme" && value !== "word" && value !== "sentence") {
          throw new RangeError("granularity must be grapheme, word, or sentence");
        }
        granularity = value;
      }
    }
    this._granularity = granularity;
    this._locale = requested.length > 0 ? requested[0] : "en";
  }

  objDefineProperty(Segmenter.prototype, "resolvedOptions", {
    configurable: true,
    writable: true,
    value: function resolvedOptions() {
      return { locale: this._locale, granularity: this._granularity };
    }
  });

  objDefineProperty(Segmenter.prototype, "segment", {
    configurable: true,
    writable: true,
    value: function segment(input) {
      if (typeof input === "symbol") throw new TypeError("Cannot convert a Symbol value to a string");
      var text = stringCoerceB(input);
      // Segment valid Unicode runs independently and preserve each unpaired
      // UTF-16 code unit as its own segment. Replacing a lone surrogate with
      // U+FFFD would let an adjacent combining mark absorb it into a cluster.
      var entries = [];
      var run = "";
      var runStart = 0;
      var self = this;
      function appendRun() {
        if (run.length === 0) return;
        var runEntries = hostSegment(self._granularity, run);
        for (var j = 0; j < runEntries.length; j++) {
          var entry = runEntries[j];
          arrDefine(entries, [runStart + entry[0], entry[1], entry[2]]);
        }
        run = "";
      }
      for (var i = 0; i < text.length; i++) {
        var unit = stringCharCodeAtB(text, i);
        if (unit >= 0xD800 && unit <= 0xDBFF && i + 1 < text.length &&
            stringCharCodeAtB(text, i + 1) >= 0xDC00 && stringCharCodeAtB(text, i + 1) <= 0xDFFF) {
          run += stringSliceB(text, i, i + 1) + stringSliceB(text, i + 1, i + 2);
          i++;
        } else if (unit >= 0xD800 && unit <= 0xDFFF) {
          appendRun();
          arrDefine(entries, [i, stringSliceB(text, i, i + 1), false]);
          runStart = i + 1;
        } else {
          run += stringSliceB(text, i, i + 1);
        }
      }
      appendRun();
      return new Segments(this._granularity, text, entries);
    }
  });

  objDefineProperty(Segmenter, "supportedLocalesOf", {
    configurable: true,
    writable: true,
    value: function supportedLocalesOf(locales, options) {
      var requested = toLocaleList(locales);
      if (options !== undefined) {
        if (options === null) throw new TypeError("options must not be null");
        validateLocaleMatcher(objCoerce(options));
      }
      return requested;
    }
  });

  objDefineProperty(Segmenter.prototype, symToStringTagB, {
    configurable: true,
    value: "Intl.Segmenter"
  });

  if (typeof IntlObject.Segmenter !== "function") {
    objDefineProperty(IntlObject, "Segmenter", {
      configurable: true,
      writable: true,
      value: Segmenter
    });
  }

  // ---- Intl.ListFormat ---------------------------------------------------
  // ECMA-402 subset with CLDR patterns verified character-for-character
  // against Node's ICU output for exactly the locales claimed below
  // (`en` and `en-US` only — every type/style combination, two- and
  // three-item forms). Nothing else is reported as supported: an
  // unsupported requested locale (including `en-GB`, `fr`, `de`, `es`, or
  // `ja`) is omitted from `supportedLocalesOf` and resolves honestly to
  // `"en"` instead of silently substituting English punctuation under a
  // foreign locale name. State lives in a WeakMap
  // (never forgeable own properties), option reads walk the prototype
  // chain but stop before `Object.prototype` (see `listReadOption`), and
  // array writes go through `arrDefine` for the same reason.
  var listFormatState = new WeakMap();
  var MAX_LIST_ITEMS = 65536;
  var MAX_LIST_CHARS = 16 * 1024 * 1024;

  var LIST_SUPPORTED = {
    __proto__: null,
    en: true,
    "en-US": true
  };

  function listLanguageOf(locale) {
    var dash = stringIndexOfB(locale, "-");
    return dash === -1 ? locale : stringSliceB(locale, 0, dash);
  }

  function listIsSupported(locale) {
    // Strictly `en` / `en-US` (after canonicalization): other English
    // regions such as `en-GB` are NOT claimed, because only the
    // Oxford-comma English patterns above are verified verbatim.
    return objHasOwn(LIST_SUPPORTED, locale) && LIST_SUPPORTED[locale] === true;
  }

  function listResolveLocale(requested) {
    for (var i = 0; i < requested.length; i++) {
      if (listIsSupported(requested[i])) return requested[i];
    }
    return "en";
  }

  function listSupportedLocales(requested) {
    var out = [];
    for (var i = 0; i < requested.length; i++) {
      if (listIsSupported(requested[i])) arrDefine(out, requested[i]);
    }
    return out;
  }

  function makeSeps(start, middle, end, two) {
    return { __proto__: null, start: start, middle: middle, end: end, two: two };
  }

  function commaSeps() {
    return makeSeps(", ", ", ", ", ", ", ");
  }

  function spaceSeps() {
    return makeSeps(" ", " ", " ", " ");
  }

  function wordSeps(word, endPrefix) {
    return makeSeps(", ", ", ", endPrefix + word + " ", " " + word + " ");
  }

  // Exact CLDR separators per locale/type/style (Node-verified). Only
  // `en`/`en-US` are reachable (see `listIsSupported`); the other
  // branches are retained patterns, never claimed as supported locales.
  function listSeparators(locale, type, style) {
    var lang = listLanguageOf(locale);
    if (type === "unit") {
      if (lang === "fr") return style === "narrow" ? spaceSeps() : wordSeps("et", " ");
      if (lang === "de") return makeSeps(", ", ", ", " und ", ", ");
      if (lang === "es") {
        if (style === "long") return wordSeps("y", " ");
        return style === "short" ? commaSeps() : spaceSeps();
      }
      if (lang === "ja") {
        return style === "narrow"
          ? makeSeps("", "", "", "")
          : spaceSeps();
      }
      return style === "narrow" ? spaceSeps() : commaSeps();
    }
    if (lang === "ja") {
      if (type === "disjunction") {
        return makeSeps("\u3001", "\u3001", "\u3001\u307e\u305f\u306f", "\u307e\u305f\u306f");
      }
      return makeSeps("\u3001", "\u3001", "\u3001", "\u3001");
    }
    if (lang === "fr") {
      if (type === "conjunction" && style === "narrow") return commaSeps();
      return wordSeps(type === "conjunction" ? "et" : "ou", " ");
    }
    if (lang === "de") {
      return wordSeps(type === "conjunction" ? "und" : "oder", " ");
    }
    if (lang === "es") {
      return wordSeps(type === "conjunction" ? "y" : "o", " ");
    }
    // en
    if (type === "conjunction") {
      if (style === "narrow") return commaSeps();
      var cword = style === "short" ? "&" : "and";
      return makeSeps(", ", ", ", ", " + cword + " ", " " + cword + " ");
    }
    if (type === "disjunction") {
      return makeSeps(", ", ", ", ", or ", " or ");
    }
    return commaSeps();
  }

  function listTypeOption(options) {
    var value = listReadOption(options, "type");
    if (value === undefined) return "conjunction";
    if (typeof value === "symbol") throw new TypeError("type cannot be a symbol");
    value = stringCoerceB(value);
    if (value === "conjunction" || value === "disjunction" || value === "unit") {
      return value;
    }
    throw new RangeError("type must be one of: conjunction, disjunction, unit");
  }

  function listStyleOption(options) {
    var value = listReadOption(options, "style");
    if (value === undefined) return "long";
    if (typeof value === "symbol") throw new TypeError("style cannot be a symbol");
    value = stringCoerceB(value);
    if (value === "long" || value === "short" || value === "narrow") {
      return value;
    }
    throw new RangeError("style must be one of: long, short, narrow");
  }

  function closeListIterator(iterator) {
    try {
      var returnMethod = iterator.return;
      if (typeof returnMethod === "function") {
        reflectApplyB(returnMethod, iterator, []);
      }
    } catch (_ignored) {}
  }

  function listItemsOf(list) {
    if (list === null || list === undefined) {
      throw new TypeError("ListFormat format requires an iterable list");
    }
    var iteratorMethod = list[symIteratorB];
    if (typeof iteratorMethod !== "function") {
      throw new TypeError("ListFormat format requires an iterable list");
    }
    var iterator = reflectApplyB(iteratorMethod, list, []);
    if (iterator === null || (typeof iterator !== "object" && typeof iterator !== "function")) {
      throw new TypeError("ListFormat format requires an iterable list");
    }
    var nextMethod = iterator.next;
    if (typeof nextMethod !== "function") {
      closeListIterator(iterator);
      throw new TypeError("ListFormat format requires an iterable list");
    }
    var items = [];
    var totalChars = 0;
    try {
      for (;;) {
        var step = reflectApplyB(nextMethod, iterator, []);
        if (step === null || (typeof step !== "object" && typeof step !== "function")) {
          throw new TypeError("Iterator result must be an object");
        }
        if (step.done) break;
        var value = step.value;
        if (typeof value !== "string") {
          throw new TypeError("Iterable yielded a non-string element");
        }
        // Enforce BOTH budgets BEFORE appending (and close the iterator
        // through the catch below), so a hostile iterable can neither
        // grow the item list nor the character total without bound.
        if (items.length >= MAX_LIST_ITEMS) {
          throw new RangeError("ListFormat list exceeds the maximum item count");
        }
        if (totalChars + value.length > MAX_LIST_CHARS) {
          throw new RangeError("ListFormat list exceeds the maximum character count");
        }
        totalChars += value.length;
        arrDefine(items, value);
      }
    } catch (err) {
      closeListIterator(iterator);
      throw err;
    }
    return items;
  }

  function listPartsOf(state, items) {
    var parts = [];
    function pushPart(partType, value) {
      // CLDR patterns with an empty separator (ja unit narrow) produce
      // no literal part at all in Node's `formatToParts`.
      if (partType === "literal" && value === "") return;
      arrDefine(parts, { type: partType, value: value });
    }
    if (items.length === 0) return parts;
    if (items.length === 1) {
      pushPart("element", items[0]);
      return parts;
    }
    var seps = listSeparators(state.locale, state.type, state.style);
    if (items.length === 2) {
      pushPart("element", items[0]);
      pushPart("literal", seps.two);
      pushPart("element", items[1]);
      return parts;
    }
    for (var i = 0; i < items.length - 2; i++) {
      pushPart("element", items[i]);
      pushPart("literal", i === 0 ? seps.start : seps.middle);
    }
    pushPart("element", items[items.length - 2]);
    pushPart("literal", seps.end);
    pushPart("element", items[items.length - 1]);
    return parts;
  }

  // `format()` builds its string directly, without allocating the
  // 2*N part objects `formatToParts` would need.
  function listFormatString(state, items) {
    if (items.length === 0) return "";
    if (items.length === 1) return items[0];
    var seps = listSeparators(state.locale, state.type, state.style);
    if (items.length === 2) return items[0] + seps.two + items[1];
    var out = "";
    for (var i = 0; i < items.length - 2; i++) {
      out += items[i] + (i === 0 ? seps.start : seps.middle);
    }
    out += items[items.length - 2] + seps.end + items[items.length - 1];
    return out;
  }

  function listStateOf(receiver) {
    var state = weakMapGetB(listFormatState, receiver);
    if (state === undefined) {
      throw new TypeError("Intl.ListFormat method called on incompatible receiver");
    }
    return state;
  }

  function ListFormat(locales, options) {
    if (new.target === undefined) {
      throw new TypeError("Constructor Intl.ListFormat requires 'new'");
    }
    var requested = toLocaleList(locales);
    var opts = objCoerce({});
    if (options !== undefined) {
      if (options === null) throw new TypeError("options must not be null");
      opts = objCoerce(options);
      validateLocaleMatcher(opts);
    }
    var type = listTypeOption(opts);
    var style = listStyleOption(opts);
    weakMapSetB(listFormatState, this, {
      locale: listResolveLocale(requested),
      type: type,
      style: style
    });
  }

  objDefineProperty(ListFormat.prototype, "resolvedOptions", {
    configurable: true,
    writable: true,
    value: function resolvedOptions() {
      var state = listStateOf(this);
      return { locale: state.locale, type: state.type, style: state.style };
    }
  });

  objDefineProperty(ListFormat.prototype, "format", {
    configurable: true,
    writable: true,
    value: function format(list) {
      var state = listStateOf(this);
      // ECMA-402: an omitted/`undefined` list formats as the empty string.
      if (list === undefined) return "";
      return listFormatString(state, listItemsOf(list));
    }
  });

  objDefineProperty(ListFormat.prototype, "formatToParts", {
    configurable: true,
    writable: true,
    value: function formatToParts(list) {
      var state = listStateOf(this);
      // ECMA-402: an omitted/`undefined` list yields no parts.
      if (list === undefined) return [];
      return listPartsOf(state, listItemsOf(list));
    }
  });

  objDefineProperty(ListFormat, "supportedLocalesOf", {
    configurable: true,
    writable: true,
    value: function supportedLocalesOf(locales, options) {
      var requested = toLocaleList(locales);
      if (options !== undefined) {
        if (options === null) throw new TypeError("options must not be null");
        validateLocaleMatcher(objCoerce(options));
      }
      return listSupportedLocales(requested);
    }
  });

  objDefineProperty(ListFormat.prototype, symToStringTagB, {
    configurable: true,
    value: "Intl.ListFormat"
  });

  if (typeof IntlObject.ListFormat !== "function") {
    objDefineProperty(IntlObject, "ListFormat", {
      configurable: true,
      writable: true,
      value: ListFormat
    });
  }
})();"#;
