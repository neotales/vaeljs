//! Pure-Rust `Intl.Segmenter` for QuickJS.
//!
//! QuickJS-NG does not ship ECMA-402 `Intl`, so packages that only need
//! grapheme, word, or sentence segmentation (`string-width`, `wrap-ansi`,
//! `yargs`, `ora`, `boxen`, `cliui`, and `slice-ansi`) fail on `vjs-lite`.
//! Full `Intl` needs multi-megabyte CLDR tables; UAX #29 segmentation does not.
//! This module installs `globalThis.Intl.Segmenter` backed by the pure-Rust
//! `unicode-segmentation` crate, with no ICU, C dependency, or `wasm32`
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
         && typeof globalThis.Intl.Segmenter === 'function'",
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
  var global = globalThis;
  var hostSegment = __vaelIntlSegment;
  var IntlObject = global.Intl;
  if (typeof IntlObject !== "object" || IntlObject === null) {
    IntlObject = {};
    global.Intl = IntlObject;
  }
  if (typeof IntlObject.Segmenter === "function") return;

  var ALPHA = /^[A-Za-z]+$/;
  var ALPHANUM = /^[A-Za-z0-9]+$/;

  // Deprecated BCP 47 / CLDR aliases, verified against Node's
  // `Intl.getCanonicalLocales`. ECMA-402 canonicalization replaces aliases
  // before deduplication, so `["iw", "he"]` collapses to `["he"]`.
  var FULL_TAG_ALIASES = {
    "zh-guoyu": "zh",
    "zh-hakka": "hak",
    "zh-xiang": "hsn",
    "art-lojban": "jbo",
    "cel-gaulish": "xtg",
    "ja-latn-hepburn-heploc": "ja-latn-alalc97"
  };
  var LANGUAGE_ALIASES = {
    iw: "he",
    in: "id",
    ji: "yi",
    jw: "jv",
    mo: "ro",
    tl: "fil",
    cmn: "zh",
    sh: "sr-Latn"
  };
  var SCRIPT_ALIASES = { qaai: "Zinh" };
  var REGION_ALIASES = {
    an: "CW", bu: "MM", cs: "RS", dd: "DE", fx: "FR", nh: "VU", pz: "PA",
    rh: "ZW", su: "RU", tp: "TL", uk: "GB", vd: "VN", yd: "YE", yu: "RS",
    zr: "CD"
  };
  var VARIANT_ALIASES = { heploc: "alalc97" };

  function invalidTag(tag) {
    return new RangeError("invalid language tag: " + tag);
  }

  // Parses a Unicode BCP 47 language tag (structurally valid `langtag` form
  // only), rejects malformed structure, duplicate variants/extensions, and
  // private-use-only tags such as `x-test`, applies ECMA-402 alias
  // canonicalization, sorts variants, and returns the canonical form. Throws
  // RangeError on failure.
  function canonicalizeLocale(tag) {
    var lower = tag.toLowerCase();
    var mapped = FULL_TAG_ALIASES[lower];
    if (mapped !== undefined) tag = mapped;
    var parts = tag.split("-");
    for (var p = 0; p < parts.length; p++) {
      if (parts[p].length === 0) throw invalidTag(tag);
    }

    // language: 2-3 or 5-8 alpha. UTS 35's `unicode_language_subtag` excludes
    // 4-letter values (reserved) and single letters (`x` starts private use,
    // which is not a standalone Unicode locale identifier).
    if (!ALPHA.test(parts[0]) || parts[0].length === 1 || parts[0].length === 4 ||
        parts[0].length > 8) {
      throw invalidTag(tag);
    }
    var language = parts[0].toLowerCase();
    var i = 1;

    // script: exactly 4 alpha
    var script;
    if (i < parts.length && ALPHA.test(parts[i]) && parts[i].length === 4) {
      script = parts[i][0].toUpperCase() + parts[i].slice(1).toLowerCase();
      i++;
    }

    // region: 2 alpha or 3 digits
    var region;
    if (i < parts.length &&
        ((ALPHA.test(parts[i]) && parts[i].length === 2) ||
         (/^[0-9]{3}$/.test(parts[i])))) {
      region = parts[i].toUpperCase();
      i++;
    }

    // variants: 5-8 alphanum, or 4 alphanum starting with a digit. Case
    // variants of the same subtag are duplicates and are rejected.
    var variants = [];
    while (i < parts.length &&
           ((ALPHANUM.test(parts[i]) && parts[i].length >= 5 && parts[i].length <= 8) ||
            (/^[0-9][A-Za-z0-9]{3}$/.test(parts[i])))) {
      var variant = parts[i].toLowerCase();
      if (variants.indexOf(variant) !== -1) throw new RangeError("duplicate variant: " + parts[i]);
      variants.push(variant);
      i++;
    }

    // Apply deprecated aliases after structural parsing. A language alias may
    // carry a script (`sh` -> `sr-Latn`), but an explicit script wins.
    var languageAlias = LANGUAGE_ALIASES[language];
    if (languageAlias !== undefined) {
      var aliasParts = languageAlias.split("-");
      language = aliasParts[0];
      if (aliasParts.length > 1 && script === undefined) script = aliasParts[1];
    }
    if (script !== undefined) {
      var scriptAlias = SCRIPT_ALIASES[script.toLowerCase()];
      if (scriptAlias !== undefined) script = scriptAlias;
    }
    if (region !== undefined) {
      var regionAlias = REGION_ALIASES[region.toLowerCase()];
      if (regionAlias !== undefined) region = regionAlias;
    }
    for (var v = 0; v < variants.length; v++) {
      var variantAlias = VARIANT_ALIASES[variants[v]];
      if (variantAlias !== undefined) variants[v] = variantAlias;
    }
    variants.sort();

    var out = [language];
    if (script !== undefined) out.push(script);
    if (region !== undefined) out.push(region);
    for (var w = 0; w < variants.length; w++) out.push(variants[w]);

    // extensions: singleton (alphanumeric except x/x) then 1+ subtags of 2-8
    var singletons = [];
    while (i < parts.length && parts[i].length === 1 && ALPHANUM.test(parts[i]) &&
           parts[i].toLowerCase() !== "x") {
      var singleton = parts[i].toLowerCase();
      if (singletons.indexOf(singleton) !== -1) {
        throw new RangeError("duplicate extension singleton: " + parts[i]);
      }
      singletons.push(singleton);
      out.push(singleton);
      i++;
      var extensionCount = 0;
      while (i < parts.length && ALPHANUM.test(parts[i]) &&
             parts[i].length >= 2 && parts[i].length <= 8) {
        out.push(parts[i].toLowerCase());
        i++;
        extensionCount++;
      }
      if (extensionCount === 0) throw invalidTag(tag);
    }

    // private-use section: x-<subtag>+
    if (i < parts.length && parts[i].toLowerCase() === "x") {
      out.push("x");
      i++;
      var privateCount = 0;
      while (i < parts.length && ALPHANUM.test(parts[i]) &&
             parts[i].length >= 1 && parts[i].length <= 8) {
        out.push(parts[i].toLowerCase());
        i++;
        privateCount++;
      }
      if (privateCount === 0) throw invalidTag(tag);
    }

    if (i !== parts.length) throw invalidTag(tag);
    return out.join("-");
  }

  function validateLocaleMatcher(options) {
    var matcher = options.localeMatcher;
    if (matcher === undefined) return;
    if (typeof matcher === "symbol") throw new TypeError("localeMatcher cannot be a symbol");
    matcher = String(matcher);
    if (matcher !== "lookup" && matcher !== "best fit") {
      throw new RangeError("invalid localeMatcher");
    }
  }

  // CanonicalizeLocaleList: coerce to a list of tags, validate + canonicalize
  // each one, and deduplicate by canonical form while preserving order.
  function toLocaleList(locales) {
    if (locales === undefined) return [];
    var list;
    if (typeof locales === "string") {
      list = [locales];
    } else if (locales !== null && typeof locales === "object" && typeof locales.length === "number") {
      list = [];
      for (var i = 0; i < locales.length; i++) list.push(locales[i]);
    } else {
      throw new TypeError("locales must be a string or an array of strings");
    }
    var canonical = [];
    for (var j = 0; j < list.length; j++) {
      if (typeof list[j] !== "string") throw new TypeError("locale must be a string");
      var tag = canonicalizeLocale(list[j]);
      if (canonical.indexOf(tag) === -1) canonical.push(tag);
    }
    return canonical;
  }

  function makeSegment(granularity, input, entry) {
    // The host receives a well-formed surrogate-substituted copy. Slice the
    // original so segment text retains any unpaired UTF-16 code units.
    var value = { segment: input.slice(entry[0], entry[0] + entry[1].length), index: entry[0], input: input };
    if (granularity === "word") value.isWordLike = Boolean(entry[2]);
    return value;
  }

  function Segments(granularity, input, entries) {
    this._granularity = granularity;
    this._input = input;
    this._entries = entries;
  }

  Object.defineProperty(Segments.prototype, Symbol.iterator, {
    configurable: true,
    writable: true,
    value: function* iterateSegments() {
      for (var i = 0; i < this._entries.length; i++) {
        yield makeSegment(this._granularity, this._input, this._entries[i]);
      }
    }
  });

  Object.defineProperty(Segments.prototype, "containing", {
    configurable: true,
    writable: true,
    value: function containing(codeUnitIndex) {
      var index = +codeUnitIndex;
      if (Number.isNaN(index)) index = 0;
      if (!isFinite(index)) return undefined;
      index = Math.trunc(index);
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
      options = Object(options);
      validateLocaleMatcher(options);
      var value = options.granularity;
      if (value !== undefined) {
        if (typeof value === "symbol") throw new TypeError("granularity cannot be a symbol");
        value = String(value);
        if (value !== "grapheme" && value !== "word" && value !== "sentence") {
          throw new RangeError("granularity must be grapheme, word, or sentence");
        }
        granularity = value;
      }
    }
    this._granularity = granularity;
    this._locale = requested.length > 0 ? requested[0] : "en";
  }

  Object.defineProperty(Segmenter.prototype, "resolvedOptions", {
    configurable: true,
    writable: true,
    value: function resolvedOptions() {
      return { locale: this._locale, granularity: this._granularity };
    }
  });

  Object.defineProperty(Segmenter.prototype, "segment", {
    configurable: true,
    writable: true,
    value: function segment(input) {
      if (typeof input === "symbol") throw new TypeError("Cannot convert a Symbol value to a string");
      var text = String(input);
      // Segment valid Unicode runs independently and preserve each unpaired
      // UTF-16 code unit as its own segment. Replacing a lone surrogate with
      // U+FFFD would let an adjacent combining mark absorb it into a cluster.
      var entries = [];
      var run = "";
      var runStart = 0;
      function appendRun() {
        if (run.length === 0) return;
        var runEntries = hostSegment(this._granularity, run);
        for (var j = 0; j < runEntries.length; j++) {
          var entry = runEntries[j];
          entries.push([runStart + entry[0], entry[1], entry[2]]);
        }
        run = "";
      }
      for (var i = 0; i < text.length; i++) {
        var unit = text.charCodeAt(i);
        if (unit >= 0xD800 && unit <= 0xDBFF && i + 1 < text.length &&
            text.charCodeAt(i + 1) >= 0xDC00 && text.charCodeAt(i + 1) <= 0xDFFF) {
          run += text[i] + text[++i];
        } else if (unit >= 0xD800 && unit <= 0xDFFF) {
          appendRun.call(this);
          entries.push([i, text.slice(i, i + 1), false]);
          runStart = i + 1;
        } else {
          run += text[i];
        }
      }
      appendRun.call(this);
      return new Segments(this._granularity, text, entries);
    }
  });

  Object.defineProperty(Segmenter, "supportedLocalesOf", {
    configurable: true,
    writable: true,
    value: function supportedLocalesOf(locales, options) {
      var requested = toLocaleList(locales);
      if (options !== undefined) {
        if (options === null) throw new TypeError("options must not be null");
        validateLocaleMatcher(Object(options));
      }
      return requested;
    }
  });

  Object.defineProperty(Segmenter.prototype, Symbol.toStringTag, {
    configurable: true,
    value: "Intl.Segmenter"
  });

  Object.defineProperty(IntlObject, "Segmenter", {
    configurable: true,
    writable: true,
    value: Segmenter
  });
})();"#;
