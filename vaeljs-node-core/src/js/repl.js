    // -------------------------------------------------------------------------
    // node:repl (V8 + QuickJS, native only; node:vm is absent on wasm32)
    // -------------------------------------------------------------------------
    let replMod = null;

    {
        const readlineModRaw = deps._getBuiltin("node:readline");
        const vmMod = deps._getBuiltin("node:vm");
        // Guard blocked readline cleanly: construction (super()) then
        // fails with a coded ERR_ACCESS_DENIED instead of a raw
        // TypeError on reading `Interface` of undefined at load time.
        const readlineMod = readlineModRaw !== null && readlineModRaw !== undefined
            && typeof readlineModRaw.Interface === "function" ? readlineModRaw : null;
        const Interface = readlineMod !== null ? readlineMod.Interface : class {
            constructor() {
                throw makeNodeError(
                    makeError,
                    "ERR_ACCESS_DENIED",
                    "node:repl requires node:readline, which is blocked by policy",
                );
            }
        };
        const interfaceSetPrompt = Interface.prototype && typeof Interface.prototype.setPrompt === "function"
            ? Interface.prototype.setPrompt
            : null;
        const interfaceClose = Interface.prototype && typeof Interface.prototype.close === "function"
            ? Interface.prototype.close
            : null;
        const SyntaxErrorCtor = bootProtos.cloneErrorCtors.SyntaxError;
        const CONTINUATION_PROMPT = "| ";
        const DEFAULT_PROMPT = "> ";
        const MAX_HISTORY_FILE_BYTES = 8 * 1024 * 1024;
        const MAX_SCRIPT_BYTES = 1024 * 1024;
        // Buffered multiline/editor input is collected as lines; cap the
        // accumulated characters well above the VM's 1 MiB evaluation
        // limit so a paste cannot grow memory without bound (NREPL-10).
        const MAX_BUFFERED_BYTES = 16 * 1024 * 1024;
        // Byte budget for the in-memory `.save` line buffer (NREPL-14).
        const MAX_LINES_CHARS = 8 * 1024 * 1024;
        const replArrayUnshift = bootProtos.arrayUnshift;
        const replArrayPop = bootProtos.arrayPop;
        const replArraySplice = bootProtos.arraySpliceIntrinsic;
        // Boot-captured intrinsics for every array/string operation
        // repl runs after guest code: a poisoned Array.prototype,
        // String.prototype or Number.prototype must never intercept
        // host bookkeeping (push/indexOf/slice/concat-shaped copies,
        // join/sort, split/repeat, hex rendering).
        const replArrayPush = bootProtos.arrayPushIntrinsic;
        const replArrayIndexOf = bootProtos.arrayIndexOfIntrinsic;
        const replArraySlice = bootProtos.arraySliceIntrinsic;
        const replArrayJoin = bootProtos.arrayJoinIntrinsic;
        const replArraySort = bootArraySort;
        const replStringRepeat = bootProtos.stringRepeatIntrinsic;
        const replStringSplit = bootProtos.stringSplitIntrinsic;
        const replStringToLowerCase = stringToLowerCase;
        // Windows realpathSync returns verbatim extended-length paths
        // (`\\?\C:\...`, `\\?\UNC\server\share`) while resolve()
        // returns plain `C:\...`. Strip the verbatim prefix so
        // confinement comparisons see one canonical form (only
        // meaningful on win32; callers gate on the platform).
        function stripWinVerbatim(p) {
            if (typeof p !== "string") return p;
            if (stringStartsWith(p, "\\\\?\\UNC\\")) {
                return "\\\\" + stringSlice(p, 8);
            }
            if (stringStartsWith(p, "\\\\?\\") && p.length >= 6) {
                const letter = bootStringCharCodeAt(p, 4);
                const isLetter = (letter >= 65 && letter <= 90) || (letter >= 97 && letter <= 122);
                if (isLetter && bootStringCharCodeAt(p, 5) === 58
                    && p.length >= 7 && bootStringCharCodeAt(p, 6) === 92) {
                    return stringSlice(p, 4);
                }
            }
            return p;
        }
        const MAX_LINES = 100000;
        // Reserved words that can never be a persisted REPL binding.
        // `__proto__` is checked explicitly alongside this table:
        // assigning it through `obj[name] = ...` invokes the
        // Object.prototype setter instead of creating an own binding.
        const replReservedWords = {
            __proto__: null,
            break: true, case: true, catch: true, class: true, const: true,
            continue: true, debugger: true, default: true, delete: true,
            do: true, else: true, export: true, extends: true,
            false: true, finally: true, for: true, function: true,
            if: true, import: true, in: true, instanceof: true,
            new: true, null: true, return: true, super: true,
            switch: true, this: true, throw: true, true: true,
            try: true, typeof: true, var: true, void: true,
            while: true, with: true, yield: true, let: true,
            static: true, await: true, enum: true,
            implements: true, package: true, protected: true,
            interface: true, private: true, public: true,
            abstract: true, boolean: true, byte: true, char: true,
            double: true, final: true, float: true, goto: true,
            int: true, long: true, native: true, short: true,
            synchronized: true, transient: true, volatile: true,
            arguments: true, eval: true,
        };
        function isReservedBindingName(name) {
            return name === "__proto__" || replReservedWords[name] === true;
        }

        const REPL_MODE_SLOPPY = Symbol("repl-sloppy");
        const REPL_MODE_STRICT = Symbol("repl-strict");

        function writer(obj) {
            return inspectFn(obj, writer.options);
        }
        writer.options = {
            showHidden: false,
            depth: 2,
            colors: false,
            customInspect: true,
            showProxy: true,
            maxArrayLength: 100,
            maxStringLength: 10000,
            breakLength: 80,
            compact: 3,
            sorted: false,
            getters: false,
            numericSeparator: false,
        };

        function isObjectLiteral(code) {
            const trimmed = stringTrim(code);
            return stringStartsWith(trimmed, "{") && !stringEndsWith(trimmed, ";");
        }

        function checkSyntax(code) {
            if (vmMod === undefined) {
                throw makeNodeError(
                    makeError,
                    "ERR_ACCESS_DENIED",
                    "node:repl requires node:vm, which is blocked by policy",
                );
            }
            host.vmCheck(code, "<repl>", [0, 0, false]);
        }

        function containsAwait(code) {
            return stringIndexOf(code, "await") !== -1;
        }

        function isValidSyntax(input) {
            // Node stringifies non-string inputs for its `_=<code>` probe
            // (`isValidSyntax()` and `isValidSyntax(123)` are true there).
            let text = input;
            if (typeof text !== "string") {
                try {
                    text = String(text);
                } catch (_) {
                    return false;
                }
            }
            // Node rejects a bare `await` (it is not a valid REPL
            // expression even though sloppy scripts accept it as an
            // identifier) - NREPL-28.
            if (stringTrim(text) === "await") return false;
            try {
                checkSyntax(text);
                return true;
            } catch (_) {
                // Fall through to Node's `_=input` fallback.
            }
            try {
                checkSyntax("_=" + text);
                return true;
            } catch (_) {
                // Fall through to the top-level-await probe.
            }
            if (containsAwait(text)) {
                try {
                    checkSyntax("(async () => {\n" + text + "\n})");
                    return true;
                } catch (_) {
                    // Not valid syntax.
                }
            }
            return false;
        }

        const RECOVERABLE_MESSAGES = [
            "Unexpected end of input",
            "Unterminated template literal",
            "Unterminated comment",
            "Missing } in compound statement",
            "Missing ) in",
            "Missing ] after element list",
            "unexpected end of string",
            "unexpected end of comment",
            "unexpected token in expression: ''",
            "expecting '}'",
            "expecting ')'",
            "expecting ']'",
        ];

        function sourceBalance(code) {
            let depth = 0;
            let quote = 0;
            let blockComment = false;
            for (let index = 0; index < code.length; index++) {
                const unit = bootStringCharCodeAt(code, index);
                if (blockComment) {
                    if (unit === 42 && index + 1 < code.length && bootStringCharCodeAt(code, index + 1) === 47) {
                        blockComment = false;
                        index++;
                    }
                    continue;
                }
                if (quote !== 0) {
                    if (unit === 92) {
                        index++;
                    } else if (unit === quote) {
                        quote = 0;
                    }
                    continue;
                }
                if (unit === 47 && index + 1 < code.length) {
                    const next = bootStringCharCodeAt(code, index + 1);
                    if (next === 47) {
                        while (index < code.length && bootStringCharCodeAt(code, index) !== 10) index++;
                        continue;
                    }
                    if (next === 42) {
                        blockComment = true;
                        index++;
                        continue;
                    }
                }
                if (unit === 34 || unit === 39 || unit === 96) {
                    quote = unit;
                } else if (unit === 123 || unit === 40 || unit === 91) {
                    depth++;
                } else if (unit === 125 || unit === 41 || unit === 93) {
                    depth--;
                }
            }
            return { depth, blockComment, quote };
        }

        const RECOVERABLE_SUFFIXES = [
            "}", ")", "]", "})", ")]", "];", "}}", "0)", "0}", "0]", "0})", "0)]",
            "\"", "'", "`", "*/", "\n}", "\n0)",
            // Consequent-bearing completions (`if (0)0` parses; `if (0)` alone does not).
            "0)0", "0);", "0){}", "0;}", "0;", "\n0)0",
        ];

        function isRecoverableError(error, code) {
            let message = null;
            if (error !== null && (typeof error === "object" || typeof error === "function")) {
                try {
                    if (typeof error.message === "string") message = error.message;
                } catch (_) {
                    message = null;
                }
            }
            if (message !== null) {
                for (let index = 0; index < RECOVERABLE_MESSAGES.length; index++) {
                    if (stringIndexOf(message, RECOVERABLE_MESSAGES[index]) !== -1) {
                        return true;
                    }
                }
            }
            // Bracket depth alone must never classify an error as
            // recoverable (NREPL-20): `if (\n1 2` has an unclosed `(` but
            // no continuation can fix `1 2`. Require unbalanced source
            // *and* a suffix probe that makes the whole input parse
            // (compile-only checkSyntax; nothing executes). Object
            // literals starting with `{` are probed parenthesized so the
            // artificial parenthesis is always balanced.
            const trimmedCode = stringTrim(code);
            const balance = stringStartsWith(trimmedCode, "{")
                ? sourceBalance("(" + code + ")")
                : sourceBalance(code);
            if (!(balance.depth > 0 || balance.blockComment || balance.quote !== 0)) {
                return false;
            }
            const probeBase = stringStartsWith(trimmedCode, "{") ? "(" + code + ")" : code;
            for (let index = 0; index < RECOVERABLE_SUFFIXES.length; index++) {
                try {
                    checkSyntax(probeBase + RECOVERABLE_SUFFIXES[index]);
                    return true;
                } catch (_) {
                    // Try the next suffix.
                }
            }
            return false;
        }

        // ------------------------------------------------------------------
        // Top-level declaration scanner (NREPL-17/18). Collects names bound
        // by let/const/var/function/class/async-function declarations at
        // bracket depth 0, skipping strings, comments, template literals
        // and regex-like literals. This is a heuristic scanner for REPL
        // lines (not a parser): names that fail vmSimpleIdentifier are
        // filtered by callers, and exotic constructs degrade to "not
        // collected" rather than incorrect code generation.
        // ------------------------------------------------------------------
        function scanTopLevelDeclarations(code) {
            const names = [];
            const len = code.length;
            const isIdStart = (c) => (c >= 65 && c <= 90) || (c >= 97 && c <= 122)
                || c === 95 || c === 36 || c >= 128;
            const isIdChar = (c) => isIdStart(c) || (c >= 48 && c <= 57);
            const isWs = (c) => c === 32 || c === 9 || c === 10 || c === 13
                || c === 11 || c === 12 || c === 160 || c === 8232 || c === 8233;
            function skipWsComments(pos) {
                for (;;) {
                    while (pos < len && isWs(bootStringCharCodeAt(code, pos))) pos++;
                    if (pos + 1 < len && bootStringCharCodeAt(code, pos) === 47) {
                        const next = bootStringCharCodeAt(code, pos + 1);
                        if (next === 47) {
                            pos += 2;
                            while (pos < len && bootStringCharCodeAt(code, pos) !== 10) pos++;
                            continue;
                        }
                        if (next === 42) {
                            pos += 2;
                            while (pos < len && !(bootStringCharCodeAt(code, pos) === 42
                                && pos + 1 < len && bootStringCharCodeAt(code, pos + 1) === 47)) pos++;
                            pos = pos + 2 <= len ? pos + 2 : len;
                            continue;
                        }
                    }
                    return pos;
                }
            }
            function skipQuoted(pos) {
                const quote = bootStringCharCodeAt(code, pos);
                pos++;
                while (pos < len) {
                    const c = bootStringCharCodeAt(code, pos);
                    if (c === 92) { pos += 2; continue; }
                    if (c === quote) return pos + 1;
                    pos++;
                }
                return len;
            }
            function skipTemplate(pos) {
                pos++; // opening backtick
                while (pos < len) {
                    const c = bootStringCharCodeAt(code, pos);
                    if (c === 92) { pos += 2; continue; }
                    if (c === 96) return pos + 1;
                    if (c === 36 && pos + 1 < len && bootStringCharCodeAt(code, pos + 1) === 123) {
                        pos += 2;
                        let depth = 1;
                        while (pos < len && depth > 0) {
                            const ch = bootStringCharCodeAt(code, pos);
                            if (ch === 34 || ch === 39) { pos = skipQuoted(pos); continue; }
                            if (ch === 96) { pos = skipTemplate(pos); continue; }
                            if (ch === 47 && pos + 1 < len) { pos = skipWsCommentsFrom(pos); continue; }
                            if (ch === 123 || ch === 40 || ch === 91) depth++;
                            else if (ch === 125 || ch === 41 || ch === 93) depth--;
                            pos++;
                        }
                        continue;
                    }
                    pos++;
                }
                return len;
            }
            // Skip a // or /* comment starting at pos (pos points at '/');
            // returns pos unchanged when not a comment.
            function skipWsCommentsFrom(pos) {
                const after = skipWsComments(pos);
                return after === pos ? pos + 1 : after;
            }
            function skipRegex(pos) {
                pos++; // opening /
                let inClass = false;
                while (pos < len) {
                    const c = bootStringCharCodeAt(code, pos);
                    if (c === 92) { pos += 2; continue; }
                    if (c === 91) inClass = true;
                    else if (c === 93) inClass = false;
                    else if (c === 47 && !inClass) {
                        pos++;
                        while (pos < len && isIdChar(bootStringCharCodeAt(code, pos))) pos++;
                        return pos;
                    } else if (c === 10) {
                        return pos;
                    }
                    pos++;
                }
                return len;
            }
            function regexAllowedAfter(lastChar, lastWord) {
                if (lastChar === "") return true;
                if (lastWord === "return" || lastWord === "typeof" || lastWord === "case"
                    || lastWord === "delete" || lastWord === "void" || lastWord === "in"
                    || lastWord === "of" || lastWord === "instanceof" || lastWord === "new"
                    || lastWord === "yield" || lastWord === "await" || lastWord === "throw"
                    || lastWord === "do" || lastWord === "else") return true;
                return lastChar === "(" || lastChar === "," || lastChar === "="
                    || lastChar === ":" || lastChar === "[" || lastChar === "!"
                    || lastChar === "&" || lastChar === "|" || lastChar === "?"
                    || lastChar === ";" || lastChar === "{" || lastChar === "}"
                    || lastChar === "+" || lastChar === "-" || lastChar === "*"
                    || lastChar === "%" || lastChar === "~" || lastChar === "^"
                    || lastChar === "<" || lastChar === ">";
            }
            function readWord(pos) {
                if (pos >= len || !isIdStart(bootStringCharCodeAt(code, pos))) return null;
                let end = pos + 1;
                while (end < len && isIdChar(bootStringCharCodeAt(code, end))) end++;
                return { word: stringSlice(code, pos, end), end };
            }
            // Collect only binding identifiers from a destructuring
            // pattern: property keys, computed-property expressions
            // and default-value expressions (`= new Date()`, `= foo`)
            // contribute no names. This is a small recursive-descent
            // parser over the already-balanced pattern text.
            function patternNames(text) {
                const out = [];
                const plen = text.length;
                let p = 0;
                function pSkipWsComments(pos) {
                    for (;;) {
                        while (pos < plen && isWs(bootStringCharCodeAt(text, pos))) pos++;
                        if (pos + 1 < plen && bootStringCharCodeAt(text, pos) === 47) {
                            const next = bootStringCharCodeAt(text, pos + 1);
                            if (next === 47) {
                                pos += 2;
                                while (pos < plen && bootStringCharCodeAt(text, pos) !== 10) pos++;
                                continue;
                            }
                            if (next === 42) {
                                pos += 2;
                                while (pos < plen && !(bootStringCharCodeAt(text, pos) === 42
                                    && pos + 1 < plen && bootStringCharCodeAt(text, pos + 1) === 47)) pos++;
                                pos = pos + 2 <= plen ? pos + 2 : plen;
                                continue;
                            }
                        }
                        return pos;
                    }
                }
                function pSkipQuoted(pos) {
                    const quote = bootStringCharCodeAt(text, pos);
                    pos++;
                    while (pos < plen) {
                        const c = bootStringCharCodeAt(text, pos);
                        if (c === 92) { pos += 2; continue; }
                        if (c === quote) return pos + 1;
                        pos++;
                    }
                    return plen;
                }
                function pSkipTemplate(pos) {
                    pos++;
                    while (pos < plen) {
                        const c = bootStringCharCodeAt(text, pos);
                        if (c === 92) { pos += 2; continue; }
                        if (c === 96) return pos + 1;
                        if (c === 36 && pos + 1 < plen && bootStringCharCodeAt(text, pos + 1) === 123) {
                            pos += 2;
                            let depth = 1;
                            while (pos < plen && depth > 0) {
                                const ch = bootStringCharCodeAt(text, pos);
                                if (ch === 34 || ch === 39) { pos = pSkipQuoted(pos); continue; }
                                if (ch === 96) { pos = pSkipTemplate(pos); continue; }
                                if (ch === 47 && pos + 1 < plen) {
                                    const after = pSkipWsComments(pos);
                                    if (after !== pos) { pos = after; continue; }
                                }
                                if (ch === 123 || ch === 40 || ch === 91) depth++;
                                else if (ch === 125 || ch === 41 || ch === 93) depth--;
                                pos++;
                            }
                            continue;
                        }
                        pos++;
                    }
                    return plen;
                }
                function pSkipRegex(pos) {
                    pos++;
                    let inClass = false;
                    while (pos < plen) {
                        const c = bootStringCharCodeAt(text, pos);
                        if (c === 92) { pos += 2; continue; }
                        if (c === 91) inClass = true;
                        else if (c === 93) inClass = false;
                        else if (c === 47 && !inClass) {
                            pos++;
                            while (pos < plen && isIdChar(bootStringCharCodeAt(text, pos))) pos++;
                            return pos;
                        } else if (c === 10) {
                            return pos;
                        }
                        pos++;
                    }
                    return plen;
                }
                function pReadWord(pos) {
                    if (pos >= plen || !isIdStart(bootStringCharCodeAt(text, pos))) return null;
                    let endPos = pos + 1;
                    while (endPos < plen && isIdChar(bootStringCharCodeAt(text, endPos))) endPos++;
                    return { word: stringSlice(text, pos, endPos), end: endPos };
                }
                // Skip a default-value / initializer expression, stopping
                // before a depth-0 `,` `}` or `]` (none consumed).
                function pSkipExpression(pos) {
                    let depth = 0;
                    let lastCh = "";
                    while (pos < plen) {
                        const c = bootStringCharCodeAt(text, pos);
                        if (c === 34 || c === 39) { pos = pSkipQuoted(pos); lastCh = "\""; continue; }
                        if (c === 96) { pos = pSkipTemplate(pos); lastCh = "`"; continue; }
                        if (c === 47 && pos + 1 < plen) {
                            const nx = bootStringCharCodeAt(text, pos + 1);
                            if (nx === 47 || nx === 42) { pos = pSkipWsComments(pos); continue; }
                            if (regexAllowedAfter(lastCh, "")) { pos = pSkipRegex(pos); lastCh = "/"; continue; }
                        }
                        if (depth === 0 && (c === 44 || c === 125 || c === 93)) return pos;
                        if (c === 123 || c === 40 || c === 91) depth++;
                        else if (c === 125 || c === 41 || c === 93) depth--;
                        if (!isWs(c)) lastCh = stringSlice(text, pos, pos + 1);
                        pos++;
                    }
                    return pos;
                }
                function pSkipBalancedText(pos) {
                    const open = bootStringCharCodeAt(text, pos);
                    const closeCh = open === 123 ? 125 : open === 91 ? 93 : 41;
                    let depth = 0;
                    while (pos < plen) {
                        const c = bootStringCharCodeAt(text, pos);
                        if (c === 34 || c === 39) { pos = pSkipQuoted(pos); continue; }
                        if (c === 96) { pos = pSkipTemplate(pos); continue; }
                        if (c === 47 && pos + 1 < plen) {
                            const nx = bootStringCharCodeAt(text, pos + 1);
                            if (nx === 47 || nx === 42) { pos = pSkipWsComments(pos); continue; }
                        }
                        if (c === 123 || c === 40 || c === 91) depth++;
                        else if (c === closeCh) {
                            depth--;
                            if (depth === 0) return pos + 1;
                        } else if (c === 125 || c === 41 || c === 93) {
                            depth--;
                            if (depth <= 0) return pos + 1;
                        }
                        pos++;
                    }
                    return plen;
                }
                function pParseBindingElement() {
                    p = pSkipWsComments(p);
                    if (p >= plen) return;
                    const c = bootStringCharCodeAt(text, p);
                    if (c === 123) {
                        pParseObjectPattern();
                    } else if (c === 91) {
                        pParseArrayPattern();
                    } else if (isIdStart(c)) {
                        const w = pReadWord(p);
                        if (w !== null) {
                            replArrayPush(out, w.word);
                            p = w.end;
                        }
                    } else {
                        return;
                    }
                    p = pSkipWsComments(p);
                    if (p < plen && bootStringCharCodeAt(text, p) === 61) {
                        p++;
                        p = pSkipExpression(p);
                    }
                }
                function pParseObjectPattern() {
                    p++; // '{'
                    for (;;) {
                        p = pSkipWsComments(p);
                        if (p >= plen) return;
                        const c = bootStringCharCodeAt(text, p);
                        if (c === 125) { p++; return; }
                        if (c === 44) { p++; continue; }
                        if (c === 46 && p + 2 < plen
                            && bootStringCharCodeAt(text, p + 1) === 46
                            && bootStringCharCodeAt(text, p + 2) === 46) {
                            p += 3;
                            pParseBindingElementNoDefault();
                            p = pSkipWsComments(p);
                            if (p < plen && bootStringCharCodeAt(text, p) === 44) p++;
                            continue;
                        }
                        let shorthand = null;
                        if (c === 91) {
                            p = pSkipBalancedText(p); // computed key: no names
                        } else if (c === 34 || c === 39) {
                            p = pSkipQuoted(p);
                        } else if (c >= 48 && c <= 57) {
                            while (p < plen && isIdChar(bootStringCharCodeAt(text, p))) p++;
                        } else if (isIdStart(c)) {
                            const w = pReadWord(p);
                            shorthand = w.word;
                            p = w.end;
                        } else {
                            p++;
                            continue;
                        }
                        p = pSkipWsComments(p);
                        if (p < plen && bootStringCharCodeAt(text, p) === 58) {
                            p++;
                            pParseBindingElement();
                        } else if (shorthand !== null) {
                            replArrayPush(out, shorthand);
                            if (p < plen && bootStringCharCodeAt(text, p) === 61) {
                                p++;
                                p = pSkipExpression(p);
                            }
                        }
                        p = pSkipWsComments(p);
                        if (p < plen && bootStringCharCodeAt(text, p) === 44) p++;
                    }
                }
                function pParseBindingElementNoDefault() {
                    p = pSkipWsComments(p);
                    if (p >= plen) return;
                    const c = bootStringCharCodeAt(text, p);
                    if (c === 123) pParseObjectPattern();
                    else if (c === 91) pParseArrayPattern();
                    else if (isIdStart(c)) {
                        const w = pReadWord(p);
                        if (w !== null) {
                            replArrayPush(out, w.word);
                            p = w.end;
                        }
                    }
                }
                function pParseArrayPattern() {
                    p++; // '['
                    for (;;) {
                        p = pSkipWsComments(p);
                        if (p >= plen) return;
                        const c = bootStringCharCodeAt(text, p);
                        if (c === 93) { p++; return; }
                        if (c === 44) { p++; continue; }
                        if (c === 46 && p + 2 < plen
                            && bootStringCharCodeAt(text, p + 1) === 46
                            && bootStringCharCodeAt(text, p + 2) === 46) {
                            p += 3;
                            pParseBindingElementNoDefault();
                        } else {
                            pParseBindingElement();
                        }
                        p = pSkipWsComments(p);
                        if (p < plen && bootStringCharCodeAt(text, p) === 44) p++;
                    }
                }
                p = pSkipWsComments(p);
                if (p < plen && bootStringCharCodeAt(text, p) === 123) pParseObjectPattern();
                else if (p < plen && bootStringCharCodeAt(text, p) === 91) pParseArrayPattern();
                return out;
            }
            function skipBalanced(pos) {
                const open = bootStringCharCodeAt(code, pos);
                const closeCh = open === 123 ? 125 : open === 91 ? 93 : 41;
                let depth = 0;
                while (pos < len) {
                    const c = bootStringCharCodeAt(code, pos);
                    if (c === 34 || c === 39) { pos = skipQuoted(pos); continue; }
                    if (c === 96) { pos = skipTemplate(pos); continue; }
                    if (c === 47 && pos + 1 < len) {
                        const nx = bootStringCharCodeAt(code, pos + 1);
                        if (nx === 47 || nx === 42) { pos = skipWsComments(pos); continue; }
                    }
                    if (c === 123 || c === 40 || c === 91) depth++;
                    else if (c === closeCh) {
                        depth--;
                        if (depth === 0) return pos + 1;
                    } else if (c === 125 || c === 41 || c === 93) {
                        depth--;
                        if (depth <= 0) return pos + 1;
                    }
                    pos++;
                }
                return len;
            }
            // Parse a declarator list after let/const/var starting at pos
            // (just past the keyword). Returns the resume position.
            function parseDeclarators(pos) {
                for (;;) {
                    pos = skipWsComments(pos);
                    if (pos >= len) return pos;
                    const c = bootStringCharCodeAt(code, pos);
                    if (isIdStart(c)) {
                        const w = readWord(pos);
                        replArrayPush(names, w.word);
                        pos = w.end;
                    } else if (c === 123 || c === 91) {
                        const end = skipBalanced(pos);
                        const found = patternNames(stringSlice(code, pos, end));
                        for (let k = 0; k < found.length; k++) replArrayPush(names, found[k]);
                        pos = end;
                    } else {
                        return pos;
                    }
                    // Skip initializer up to , ; or newline at depth 0.
                    let depth = 0;
                    let lastCh = "";
                    let more = false;
                    while (pos < len) {
                        const ch = bootStringCharCodeAt(code, pos);
                        if (ch === 34 || ch === 39) { pos = skipQuoted(pos); lastCh = "\""; continue; }
                        if (ch === 96) { pos = skipTemplate(pos); lastCh = "`"; continue; }
                        if (ch === 47 && pos + 1 < len) {
                            const nx = bootStringCharCodeAt(code, pos + 1);
                            if (nx === 47 || nx === 42) { pos = skipWsComments(pos); continue; }
                            if (regexAllowedAfter(lastCh, "")) { pos = skipRegex(pos); lastCh = "/"; continue; }
                        }
                        if (depth === 0 && ch === 44) { pos++; more = true; break; }
                        if (depth === 0 && (ch === 59 || ch === 10)) break;
                        if (ch === 123 || ch === 40 || ch === 91) depth++;
                        else if (ch === 125 || ch === 41 || ch === 93) depth--;
                        if (!isWs(ch)) lastCh = stringSlice(code, pos, pos + 1);
                        pos++;
                    }
                    if (!more) return pos;
                }
            }
            let depth = 0;
            let lastChar = "";
            let lastWord = "";
            let pendingNewline = true;
            let pos = 0;
            while (pos < len) {
                const c = bootStringCharCodeAt(code, pos);
                if (isWs(c)) {
                    if (c === 10 && depth === 0) pendingNewline = true;
                    pos++;
                    continue;
                }
                if (c === 34 || c === 39) {
                    pos = skipQuoted(pos);
                    lastChar = "\""; lastWord = ""; pendingNewline = false;
                    continue;
                }
                if (c === 96) {
                    pos = skipTemplate(pos);
                    lastChar = "`"; lastWord = ""; pendingNewline = false;
                    continue;
                }
                if (c === 47 && pos + 1 < len) {
                    const nx = bootStringCharCodeAt(code, pos + 1);
                    if (nx === 47 || nx === 42) { pos = skipWsComments(pos); continue; }
                    if (regexAllowedAfter(lastChar, lastWord)) {
                        pos = skipRegex(pos);
                        lastChar = "/"; lastWord = ""; pendingNewline = false;
                        continue;
                    }
                }
                if (isIdStart(c)) {
                    const statementStart = depth === 0
                        && (lastChar === "" || lastChar === ";" || lastChar === "}"
                            || pendingNewline);
                    const w = readWord(pos);
                    if (statementStart && lastChar !== ".") {
                        if (w.word === "let" || w.word === "const" || w.word === "var") {
                            pos = parseDeclarators(w.end);
                            lastChar = ";"; lastWord = ""; pendingNewline = false;
                            continue;
                        }
                        if (w.word === "function" || w.word === "async") {
                            let p = skipWsComments(w.end);
                            let ok = w.word === "function";
                            if (!ok) {
                                const w2 = readWord(p);
                                if (w2 !== null && w2.word === "function") {
                                    ok = true;
                                    p = skipWsComments(w2.end);
                                }
                            }
                            if (ok) {
                                if (p < len && bootStringCharCodeAt(code, p) === 42) {
                                    p = skipWsComments(p + 1);
                                }
                                const nameWord = readWord(p);
                                if (nameWord !== null) {
                                    replArrayPush(names, nameWord.word);
                                    pos = nameWord.end;
                                } else {
                                    pos = p;
                                }
                                lastChar = ")"; lastWord = ""; pendingNewline = false;
                                continue;
                            }
                        }
                        if (w.word === "class") {
                            const p = skipWsComments(w.end);
                            const nameWord = readWord(p);
                            if (nameWord !== null && nameWord.word !== "extends") {
                                replArrayPush(names, nameWord.word);
                                pos = nameWord.end;
                                lastChar = ")"; lastWord = ""; pendingNewline = false;
                                continue;
                            }
                        }
                    }
                    lastWord = w.word;
                    lastChar = stringSlice(w.word, w.word.length - 1);
                    pendingNewline = false;
                    pos = w.end;
                    continue;
                }
                if (c === 123 || c === 40 || c === 91) depth++;
                else if (c === 125 || c === 41 || c === 93) { depth--; if (depth < 0) depth = 0; }
                lastChar = stringSlice(code, pos, pos + 1);
                lastWord = "";
                pendingNewline = false;
                pos++;
            }
            return names;
        }

        function validDeclaredNames(code) {
            const found = scanTopLevelDeclarations(code);
            const out = [];
            for (let index = 0; index < found.length; index++) {
                const name = found[index];
                if (!vmSimpleIdentifier(name)) continue;
                // Never persist reserved words or `__proto__` as
                // context bindings: generated `store[name] = name`
                // epilogues would be invalid code for the former and
                // would invoke the Object.prototype `__proto__`
                // setter (prototype mutation) for the latter.
                if (isReservedBindingName(name)) continue;
                if (replArrayIndexOf(out, name) === -1) replArrayPush(out, name);
            }
            return out;
        }

        class Recoverable extends SyntaxErrorCtor {
            constructor(err) {
                super();
                this.err = err;
            }
        }

        function normalizeWriterOptions(server) {
            if (server.writer === writer) {
                writer.options.colors = server.useColors;
            }
        }

        function parseHistoryOptions(config) {
            const options = typeof config === "string"
                ? { __proto__: null, filePath: config }
                : (config && typeof config === "object" ? config : { __proto__: null });
            const filePath = ownOpt(options, "filePath");
            if (filePath !== undefined && typeof filePath !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"filePath\" option must be of type string",
                );
            }
            let size = ownOpt(options, "size");
            if (size === undefined) size = 1000;
            if (typeof size !== "number" || !numberIsFinite(size) || size < 0) {
                // Match Node's ERR_OUT_OF_RANGE wording for negative
                // sizes (NREPL-32); the entry count is no longer silently
                // clamped (byte budgets below still bound retention).
                const received = typeof size === "number" ? String(size) : typeof size;
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "The value of \"size\" is out of range. It must be >= 0. Received " + received,
                );
            }
            size = mathTrunc(size);
            return {
                __proto__: null,
                filePath,
                size,
                removeHistoryDuplicates: Boolean(ownOpt(options, "removeHistoryDuplicates")),
                onHistoryFileLoaded: ownOpt(options, "onHistoryFileLoaded"),
            };
        }

        function resolveHistoryPath(filePath) {
            if (filePath !== undefined) return filePath;
            const fromEnv = ownOpt(processMod.env, "NODE_REPL_HISTORY");
            if (typeof fromEnv === "string") return fromEnv;
            return pathMod.join(osMod.homedir(), ".node_repl_history");
        }

        // Count the UTF-8 bytes `str` encodes to, bailing out once `limit` is
        // exceeded. History accounting must match what `writeFileSync` puts on
        // disk, so a multi-byte line can never smuggle more than its UTF-16
        // length past the file budget. `bootStringCharCodeAt` keeps the count
        // immune to `String.prototype` or prototype pollution.
        function utf8ByteLength(str, limit) {
            let bytes = 0;
            const length = str.length;
            for (let index = 0; index < length; index++) {
                const unit = bootStringCharCodeAt(str, index);
                if (unit < 0x80) {
                    bytes += 1;
                } else if (unit < 0x800) {
                    bytes += 2;
                } else if (unit >= 0xd800 && unit <= 0xdbff && index + 1 < length) {
                    const next = bootStringCharCodeAt(str, index + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        bytes += 4;
                        index++;
                    } else {
                        // A lone high surrogate is encoded as U+FFFD (3 bytes).
                        bytes += 3;
                    }
                } else {
                    bytes += 3;
                }
                if (bytes > limit) return bytes;
            }
            return bytes;
        }

        // The history file is written newest-first, matching `readline`'s
        // history layout. Keep newest lines until the UTF-8 byte budget is
        // spent so an oversized session can never clobber the file with more
        // than `MAX_HISTORY_FILE_BYTES` bytes; the oldest entries are dropped.
        function selectHistoryLines(history, size) {
            const selected = [];
            let bytes = 0;
            const max = history.length < size ? history.length : size;
            for (let index = 0; index < max; index++) {
                const line = history[index];
                if (typeof line !== "string") continue;
                const remaining = MAX_HISTORY_FILE_BYTES - bytes;
                const cost = utf8ByteLength(line, remaining) + 1;
                if (bytes + cost > MAX_HISTORY_FILE_BYTES) break;
                bytes += cost;
                replArrayPush(selected, line);
            }
            return selected;
        }

        // Escape C0/C1 controls (and DEL) plus Unicode line/bidi
        // controls so error headers and echoed file/command text can
        // never inject terminal sequences (NREPL-03, NREPL-35).
        // Hex digits come from a pure nibble lookup: neither
        // Number.prototype.toString nor String.prototype.toUpperCase
        // is consulted, so poisoning either cannot corrupt output.
        function escapeControlText(text) {
            const hexDigits = "0123456789ABCDEF";
            let out = "";
            for (let index = 0; index < text.length; index++) {
                const unit = bootStringCharCodeAt(text, index);
                if (unit === 10) out += "\\n";
                else if (unit === 13) out += "\\r";
                else if (unit === 9) out += "\\t";
                else if (unit === 8) out += "\\b";
                else if (unit === 11) out += "\\v";
                else if (unit === 12) out += "\\f";
                else if (unit < 0x20 || (unit >= 0x7f && unit <= 0x9f)) {
                    out += "\\x" + hexDigits[(unit >> 4) & 0xf] + hexDigits[unit & 0xf];
                } else if (unit === 0x2028 || unit === 0x2029 || unit === 0x061c
                    || unit === 0x200e || unit === 0x200f
                    || (unit >= 0x202a && unit <= 0x202e)
                    || (unit >= 0x2066 && unit <= 0x2069)) {
                    out += "\\u"
                        + hexDigits[(unit >> 12) & 0xf] + hexDigits[(unit >> 8) & 0xf]
                        + hexDigits[(unit >> 4) & 0xf] + hexDigits[unit & 0xf];
                } else {
                    out += stringSlice(text, index, index + 1);
                }
            }
            return out;
        }

        // `Name: message` header for Error-like values, or null when the
        // thrown value is not error-shaped (render it as a value).
        function errorHeaderText(error) {
            if (error === null || (typeof error !== "object" && typeof error !== "function")) {
                return null;
            }
            let name;
            let message;
            try {
                name = error.name;
                message = error.message;
            } catch (_) {
                return null;
            }
            if (typeof message !== "string") return null;
            if (typeof name !== "string" || name.length === 0) name = "Error";
            return escapeControlText(message.length > 0 ? name + ": " + message : name);
        }

        // Drop stack-frame lines that point at REPL/host internals
        // (`<anonymous>`, `<vaeljs:...>`, `eval_script`, `vael-vm:`), so
        // error output never leaks implementation paths (NREPL-35).
        function stripInternalFrames(text) {
            if (stringIndexOf(text, "\n") === -1) return text;
            const lines = bootProtos.stringSplitIntrinsic(text, "\n");
            const kept = [];
            for (let index = 0; index < lines.length; index++) {
                const line = lines[index];
                if (stringIndexOf(line, "(<anonymous>:") !== -1
                    || stringIndexOf(line, "(<vaeljs:") !== -1
                    || stringIndexOf(line, "(eval_script:") !== -1
                    || stringIndexOf(line, "eval_script:") !== -1
                    || stringIndexOf(line, "(vael-vm:") !== -1
                    || stringIndexOf(line, "<anonymous>:") !== -1) {
                    continue;
                }
                replArrayPush(kept, line);
            }
            // Trim trailing empty lines left by dropped frames.
            while (kept.length > 0 && kept[kept.length - 1] === "") replArrayPop(kept);
            return kept.length > 0 ? replArrayJoin(kept, "\n") : replStringSplit(text, "\n")[0];
        }

        function makeConsole(output) {
            const write = (prefix, args) => {
                if (typeof output.write !== "function") return;
                let line = prefix;
                for (let index = 0; index < args.length; index++) {
                    if (index > 0) line += " ";
                    const arg = args[index];
                    line += typeof arg === "string" ? arg : inspectFn(arg, writer.options);
                }
                output.write(line + "\n");
            };
            return {
                log: (...args) => write("", args),
                info: (...args) => write("", args),
                debug: (...args) => write("", args),
                warn: (...args) => write("", args),
                error: (...args) => write("", args),
                dir: (value, options) => {
                    if (typeof output.write === "function") {
                        output.write(inspectFn(value, options || writer.options) + "\n");
                    }
                },
                assert: (value, ...args) => {
                    if (value) return;
                    write("Assertion failed:", args);
                },
            };
        }

        class REPLServerImpl extends Interface {
            constructor(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode) {
                let options;
                if (prompt !== null && typeof prompt === "object") {
                    options = { __proto__: null, ...prompt };
                    stream = ownOpt(options, "stream") ?? ownOpt(options, "socket");
                    eval_ = ownOpt(options, "eval");
                    useGlobal = ownOpt(options, "useGlobal");
                    ignoreUndefined = ownOpt(options, "ignoreUndefined");
                    prompt = ownOpt(options, "prompt");
                    replMode = ownOpt(options, "replMode");
                } else {
                    options = { __proto__: null };
                    if (prompt !== undefined) options.prompt = prompt;
                }
                // Resolve each missing stream independently. With no explicit
                // `input`/`output` the legacy duplex `stream` (or `process`) is
                // the fallback; its own `stdin`/`stdout` are preferred only
                // when present, otherwise the duplex itself is used.
                let input = ownOpt(options, "input");
                let output = ownOpt(options, "output");
                if (input === undefined || output === undefined) {
                    const duplex = stream === undefined || stream === null ? processMod : stream;
                    if (input === undefined) input = ownOpt(duplex, "stdin") ?? duplex;
                    if (output === undefined) output = ownOpt(duplex, "stdout") ?? duplex;
                }
                options.input = input;
                options.output = output;
                if (!options.input || typeof options.input.on !== "function") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"input\" option must be a readable stream",
                    );
                }
                if (!options.output || typeof options.output.write !== "function") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"output\" option must be a writable stream",
                    );
                }
                let terminal = ownOpt(options, "terminal");
                if (terminal === undefined) {
                    terminal = Boolean(options.output.isTTY);
                }
                terminal = Boolean(terminal);
                options.terminal = terminal;
                if (terminal && ownOpt(options, "useColors") === undefined) {
                    options.useColors = typeof options.output.getColorDepth === "function"
                        ? options.output.getColorDepth(processMod.env) > 1
                        : false;
                }
                const optionPrompt = ownOpt(options, "prompt");
                const initialPrompt = prompt === undefined
                    ? (optionPrompt === undefined ? DEFAULT_PROMPT : String(optionPrompt))
                    : String(prompt);
                super({
                    input: options.input,
                    output: options.output,
                    completer: ownOpt(options, "completer"),
                    terminal,
                    historySize: ownOpt(options, "historySize"),
                    prompt: initialPrompt,
                });
                this._initialPrompt = initialPrompt;
                const completer = ownOpt(options, "completer");
                if (typeof completer !== "function") {
                    // Pass `text` unchanged: an explicit "" means "complete
                    // everything", not "complete the current line" (NREPL-31).
                    this.completer = (text, callback) => {
                        if (typeof callback !== "function") {
                            let syncResult;
                            reflectApplyIntrinsic(defaultCompleter, this, [text, (_err, result) => { syncResult = result; }]);
                            return syncResult;
                        }
                        return reflectApplyIntrinsic(defaultCompleter, this, [text, callback]);
                    };
                }
                this.allowBlockingCompletions = Boolean(ownOpt(options, "allowBlockingCompletions"));
                this.useColors = Boolean(ownOpt(options, "useColors"));
                this.useGlobal = Boolean(useGlobal);
                this.ignoreUndefined = Boolean(ignoreUndefined);
                this.replMode = replMode || REPL_MODE_SLOPPY;
                this.underscoreAssigned = false;
                this.last = undefined;
                this.underscoreErrAssigned = false;
                this.lastError = undefined;
                this.breakEvalOnSigint = Boolean(ownOpt(options, "breakEvalOnSigint"));
                this.editorMode = false;
                this._loadingFile = false;
                this._userErrorHandler = ownOpt(options, "handleError");
                this.lines = [];
                this.lines.level = [];
                this._linesChars = 0;
                this._bufferedCommand = "";
                this._bufferedLines = [];
                this._bufferedChars = 0;
                this._declaredNames = [];
                this._historyOptions = null;
                this._historyListener = null;
                this._historyFd = null;
                this._historyFilePath = null;
                this._historyTimer = null;
                this._historyChars = 0;
                this._closedEmitted = false;
                // .load/.save filesystem policy (NREPL-07): file commands
                // can be disabled entirely, or confined under a root.
                const allowFile = ownOpt(options, "allowFileCommands");
                this.allowFileCommands = allowFile === undefined ? true : Boolean(allowFile);
                const fileRoot = ownOpt(options, "fileCommandRoot");
                if (fileRoot !== undefined && fileRoot !== null && typeof fileRoot !== "string") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"fileCommandRoot\" option must be of type string",
                    );
                }
                this.fileCommandRoot = typeof fileRoot === "string" && fileRoot.length > 0
                    ? fileRoot
                    : null;
                // Canonicalize the root once: confinement checks then
                // compare against a symlink-free real path. A root
                // that cannot be canonicalized (missing, or node:fs
                // blocked) stays null here and fails closed in
                // _fileCommandError for every target.
                this._fileCommandRootCanonical = null;
                this._fileCommandRootLexical = null;
                if (this.fileCommandRoot !== null) {
                    // Lexical root: the root exactly as resolved from the
                    // caller's spelling. On macOS the canonical root is
                    // under /private/var while targets built from
                    // os.tmpdir() spell it /var (a symlink), and on
                    // Windows realpath expands 8.3 short names while
                    // resolve() keeps them; the lexical form lets a
                    // target that escapes the canonical spelling fall
                    // back to a purely lexical containment check before
                    // any filesystem probe (see _fileCommandRelative).
                    try {
                        this._fileCommandRootLexical = stripWinVerbatim(
                            pathMod.resolve(this.fileCommandRoot),
                        );
                    } catch (_) {
                        this._fileCommandRootLexical = null;
                    }
                    try {
                        const fsMod = deps._getBuiltin("node:fs");
                        if (fsMod && typeof fsMod.realpathSync === "function") {
                            const realRoot = fsMod.realpathSync(this.fileCommandRoot);
                            this._fileCommandRootCanonical = ownOpt(processMod, "platform") === "win32"
                                ? stripWinVerbatim(realRoot)
                                : realRoot;
                        }
                    } catch (_) {
                        this._fileCommandRootCanonical = null;
                    }
                }

                if (this.breakEvalOnSigint && typeof eval_ === "function") {
                    throw makeNodeError(
                        makeError,
                        "ERR_INVALID_REPL_EVAL_CONFIG",
                        "breakEvalOnSigint and eval options cannot be set at the same time",
                    );
                }

                this.commands = objectCreate(null);
                this.writer = ownOpt(options, "writer") || writer;
                normalizeWriterOptions(this);

                const self = this;
                this.eval = eval_ || function REPLEval(code, context, file, cb) {
                    defaultEval(self, code, context, file, cb);
                };
                this.clearBufferedCommand();
                this.resetContext();
                defineDefaultCommands(this);
                // An "error" event with no listener would throw out of
                // the input data handler and abort the host process
                // (NREPL-06); route it through the normal error display
                // without closing the session.
                this.on("error", (err) => {
                    try {
                        this._handleError(err);
                    } catch (handlerErr) {
                        // Error display itself failed (e.g. an invalid
                        // handleError return, NREPL-34): surface that
                        // failure directly instead of swallowing it.
                        try {
                            const message = handlerErr && handlerErr.message
                                ? handlerErr.message
                                : String(handlerErr);
                            writeIfOpen(this.output, "Uncaught " + escapeControlText(String(message)) + "\n");
                            if (!this.closed) this.displayPrompt();
                        } catch (_) {
                            // Stay alive even if the output is broken.
                        }
                    }
                });
                this.on("SIGINT", () => {
                    if (this.closed || this._loadingFile) return;
                    if (this.editorMode) {
                        this._onEditorLine("\x03");
                    } else if (this._bufferedLines.length > 0) {
                        this.clearBufferedCommand();
                        this.displayPrompt();
                    } else {
                        this.close();
                    }
                });

                this.on("line", (line) => this._onLine(line));
                this.on("close", () => {
                    if (this._closedEmitted) return;
                    this._closedEmitted = true;
                    this.emit("exit");
                });
                this.displayPrompt();
            }

            clearBufferedCommand() {
                this._bufferedCommand = "";
                this._bufferedLines = [];
                this._bufferedChars = 0;
            }

            // Multiline/editor input is collected as an array of lines
            // (NREPL-10) instead of repeated string concatenation, which
            // is quadratic on QuickJS. `_bufferedCommand` is kept as a
            // synced string view for compatibility, refreshed on read.
            _bufferedText() {
                if (this._bufferedLines.length === 0) {
                    this._bufferedCommand = "";
                    return "";
                }
                const text = bootProtos.arrayJoinIntrinsic(this._bufferedLines, "");
                this._bufferedCommand = text;
                return text;
            }

            _appendBufferedPrecheck(cmd) {
                return this._bufferedChars + cmd.length + 1 <= MAX_BUFFERED_BYTES;
            }

            _appendBuffered(cmd) {
                const entry = cmd + "\n";
                if (this._bufferedChars + entry.length > MAX_BUFFERED_BYTES) {
                    return false;
                }
                replArrayPush(this._bufferedLines, entry);
                this._bufferedChars += entry.length;
                return true;
            }

            _bufferedTooLarge() {
                const err = makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "REPL input exceeds the maximum buffered size of "
                        + MAX_BUFFERED_BYTES + " bytes",
                );
                this.clearBufferedCommand();
                this._handleError(err);
            }

            _handleError(error) {
                if (typeof this._userErrorHandler === "function") {
                    const state = this._userErrorHandler(error);
                    if (state !== "ignore" && state !== "print" && state !== "unhandled") {
                        throw makeNodeError(
                            makeError,
                            "ERR_INVALID_STATE",
                            "External REPL error handler must return \"ignore\", \"print\", or \"unhandled\"",
                        );
                    }
                    if (state === "ignore") return;
                    if (state === "unhandled") return "unhandled";
                }
                if (!this.underscoreErrAssigned) this.lastError = error;
                let text;
                if (this.writer === writer) {
                    // Node REPL prints `Uncaught Name: message` for
                    // errors, not a full internal stack (NREPL-35), and
                    // never the bracketed `[Error: ...]` form guest
                    // errors take through inspect (NREPL-19). Controls
                    // in the message are escaped (NREPL-03).
                    text = errorHeaderText(error);
                    if (text === null) {
                        try {
                            text = this.writer(error);
                        } catch (_) {
                            text = escapeControlText(String(error));
                        }
                    }
                } else {
                    try {
                        text = this.writer(error);
                    } catch (_) {
                        text = escapeControlText(String(error));
                    }
                }
                if (typeof text !== "string") text = escapeControlText(String(text));
                // Strip any remaining internal frames a custom/default
                // writer may have produced from a stack string.
                text = stripInternalFrames(text);
                this.output.write("Uncaught " + text + (stringEndsWith(text, "\n") ? "" : "\n"));
                if (!this.closed) this.displayPrompt();
            }

            createContext() {
                if (vmMod === undefined) {
                    // node:vm blocked by policy: fail with a coded error
                    // instead of a raw TypeError on undefined (NREPL-08).
                    throw makeNodeError(
                        makeError,
                        "ERR_ACCESS_DENIED",
                        "node:repl requires node:vm, which is blocked by policy",
                    );
                }
                let context;
                if (this.useGlobal) {
                    context = vmMod.runInThisContext("this", { filename: "<repl>" });
                    return context;
                }
                if (typeof host.vmCreate === "function") {
                    context = vmMod.createContext({});
                } else {
                    context = {};
                }
                context.global = context;
                context.console = makeConsole(this.output);
                context.process = processMod;
                context.module = { exports: {}, id: "<repl>", filename: null, loaded: false, children: [] };
                context.require = function require(_id) {
                    throw makeNodeError(
                        makeError,
                        "ERR_UNSUPPORTED",
                        "require() is not supported: VaelJS is an ESM-only runtime",
                    );
                };
                return context;
            }

            resetContext() {
                this.context = this.createContext();
                this.underscoreAssigned = false;
                this.underscoreErrAssigned = false;
                this._declaredNames = [];
                this.lines = [];
                this.lines.level = [];
                this._linesChars = 0;
                const define = (name, get, set) => {
                    try {
                        objectDefineProperty(this.context, name, {
                            __proto__: null,
                            configurable: true,
                            enumerable: false,
                            get,
                            set,
                        });
                    } catch (_) {
                        // Some exotic context objects reject accessors. The
                        // REPL still works without `_`/`_error` forwarding.
                    }
                };
                define("_", () => this.last, (value) => {
                    this.last = value;
                    if (!this.underscoreAssigned) {
                        this.underscoreAssigned = true;
                        writeIfOpen(this.output, "Expression assignment to _ now disabled.\n");
                    }
                });
                define("_error", () => this.lastError, (value) => {
                    this.lastError = value;
                    if (!this.underscoreErrAssigned) {
                        this.underscoreErrAssigned = true;
                        writeIfOpen(this.output, "Expression assignment to _error now disabled.\n");
                    }
                });
                this.emit("reset", this.context);
            }

            displayPrompt(preserveCursor) {
                if (this.closed) return;
                const prompt = this._bufferedLines.length > 0
                    ? CONTINUATION_PROMPT
                    : this._initialPrompt;
                reflectApplyIntrinsic(interfaceSetPrompt, this, [prompt]);
                this.prompt(preserveCursor);
            }

            setPrompt(prompt) {
                this._initialPrompt = String(prompt);
                reflectApplyIntrinsic(interfaceSetPrompt, this, [this._initialPrompt]);
            }

            complete(...args) {
                reflectApplyIntrinsic(this.completer, this, args);
            }

            completeOnEditorMode(callback) {
                return (err, results) => {
                    if (err) return callback(err);
                    const completions = results && results[0] ? results[0] : [];
                    const completeOn = results && results[1] !== undefined ? results[1] : "";
                    const filtered = [];
                    for (let index = 0; index < completions.length; index++) {
                        if (completions[index]) replArrayPush(filtered, completions[index]);
                    }
                    callback(null, [filtered, completeOn]);
                };
            }

            defineCommand(keyword, cmd) {
                // Node accepts leading-dot keywords (registered after
                // the invocation dot, so `.dot` binds to `..dot`) -
                // NREPL-30. Only emptiness/non-string is rejected.
                if (typeof keyword !== "string" || keyword.length === 0) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_VALUE",
                        "The command keyword must be a non-empty string",
                    );
                }
                let command;
                if (typeof cmd === "function") {
                    command = { action: cmd };
                } else if (cmd !== null && typeof cmd === "object" && typeof cmd.action === "function") {
                    command = cmd;
                } else {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "cmd.action must be a function",
                    );
                }
                this.commands[keyword] = command;
            }

            setupHistory(historyConfig, cb) {
                const options = parseHistoryOptions(historyConfig);
                if (typeof cb === "function") options.onHistoryFileLoaded = cb;
                const onLoaded = typeof options.onHistoryFileLoaded === "function"
                    ? options.onHistoryFileLoaded
                    : null;
                const filePath = resolveHistoryPath(options.filePath);
                if (filePath === "") {
                    // `setupHistory("")` disables persistence from any earlier
                    // call instead of leaving the previous listener attached.
                    if (this._historyListener !== null) {
                        this.removeListener("line", this._historyListener);
                        this._historyListener = null;
                    }
                    this._closeHistory();
                    this._historyFilePath = null;
                    this._historyOptions = null;
                    if (onLoaded) scheduleMicrotask(() => onLoaded(null, this));
                    return;
                }
                // Resolve once (filePath is a non-empty string here:
                // parseHistoryOptions rejects non-strings and the ""
                // disable case returned above) so the confinement
                // check, the Windows symlink probes, and every open
                // below all name the identical path — a getter-backed
                // or re-resolved spelling cannot swap the file between
                // check and open.
                let resolvedPath = pathMod.resolve(filePath);
                if (this.allowFileCommands === false) {
                    if (this._historyListener !== null) {
                        this.removeListener("line", this._historyListener);
                        this._historyListener = null;
                    }
                    this._closeHistory();
                    this._historyFilePath = null;
                    this._historyOptions = null;
                    const denied = makeNodeError(
                        makeError,
                        "ERR_ACCESS_DENIED",
                        "History persistence is disabled (allowFileCommands: false)",
                    );
                    if (onLoaded) scheduleMicrotask(() => onLoaded(denied, this));
                    return;
                }
                // Confinement FIRST, before any lstatSync/openSync on
                // the history path: an outside-root path must not
                // become an existence/size oracle, and no OS error
                // from outside the root may leak to the caller.
                if (this.fileCommandRoot !== null && this._fileCommandError(resolvedPath) !== null) {
                    if (this._historyListener !== null) {
                        this.removeListener("line", this._historyListener);
                        this._historyListener = null;
                    }
                    this._closeHistory();
                    this._historyFilePath = null;
                    this._historyOptions = null;
                    const deniedRoot = makeNodeError(
                        makeError,
                        "ERR_ACCESS_DENIED",
                        "The \"filePath\" option is outside the configured fileCommandRoot",
                    );
                    if (onLoaded) scheduleMicrotask(() => onLoaded(deniedRoot, this));
                    return;
                }
                // Open through the canonical-anchored spelling below so
                // there is no TOCTOU mismatch with a symlinked parent
                // spelling (macOS /var vs /private/var, Windows 8.3).
                if (this.fileCommandRoot !== null) {
                    resolvedPath = this._canonicalFileCommandPath(resolvedPath);
                }
                this.removeHistoryDuplicates = options.removeHistoryDuplicates;
                this.historySize = options.size;
                this._historyOptions = options;
                const lines = [];
                let error = null;
                // The history file is opened exactly once and kept
                // as a descriptor: a symlink, directory, oversized
                // file, or open failure never clobbers it, and flushes
                // write through this fd only (never a path fallback).
                let canPersist = options.size > 0;
                let historyFd = null;
                let historyFsMod = null;
                if (options.size > 0) {
                    try {
                        const fsMod = deps._getBuiltin("node:fs");
                        historyFsMod = fsMod;
                        if (!fsMod || typeof fsMod.openSync !== "function"
                            || typeof fsMod.fstatSync !== "function"
                            || typeof fsMod.readSync !== "function") {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "node:fs is blocked by policy");
                        }
                        const isWin = ownOpt(processMod, "platform") === "win32";
                        const constants = fsMod.constants && typeof fsMod.constants === "object"
                            ? fsMod.constants
                            : null;
                        const nofollow = !isWin && constants !== null
                            && typeof constants.O_NOFOLLOW === "number" ? constants.O_NOFOLLOW : null;
                        if (nofollow === null && typeof fsMod.lstatSync === "function") {
                            // Windows has no O_NOFOLLOW: refuse an
                            // existing (or dangling) symlink BEFORE any
                            // open follows it. ENOENT means the file
                            // will be created exclusively below; the
                            // post-open lstatSync/fstatSync checks after
                            // the open still run as a second barrier.
                            let preStats = null;
                            try {
                                preStats = fsMod.lstatSync(resolvedPath);
                            } catch (preErr) {
                                if (ownOpt(preErr, "code") !== "ENOENT") throw preErr;
                            }
                            if (preStats && typeof preStats.isSymbolicLink === "function"
                                && preStats.isSymbolicLink()) {
                                throw makeNodeError(
                                    makeTypeError,
                                    "ERR_INVALID_ARG_VALUE",
                                    "The \"filePath\" option must refer to a regular file, not a symbolic link",
                                );
                            }
                        }
                        let fd;
                        try {
                            if (nofollow !== null && typeof constants.O_CREAT === "number"
                                && typeof constants.O_RDWR === "number") {
                                fd = fsMod.openSync(
                                    resolvedPath,
                                    constants.O_RDWR | constants.O_CREAT | nofollow,
                                    0o600,
                                );
                            } else if (isWin) {
                                // Windows: never open the history file
                                // with "a+"/O_APPEND — FILE_APPEND_DATA
                                // breaks ftruncateSync(fd, 0) and the
                                // positional writeSync(fd, ..., 0) in
                                // _flushHistoryNow, so history would
                                // silently never persist. Open
                                // read+write without append instead,
                                // creating exclusively when missing.
                                try {
                                    fd = fsMod.openSync(resolvedPath, "r+", 0o600);
                                } catch (openErr) {
                                    if (ownOpt(openErr, "code") !== "ENOENT") throw openErr;
                                    try {
                                        fd = fsMod.openSync(resolvedPath, "wx+", 0o600);
                                    } catch (createErr) {
                                        if (ownOpt(createErr, "code") === "EEXIST") {
                                            fd = fsMod.openSync(resolvedPath, "r+", 0o600);
                                        } else {
                                            throw createErr;
                                        }
                                    }
                                }
                            } else {
                                fd = fsMod.openSync(resolvedPath, "a+", 0o600);
                            }
                        } catch (openError) {
                            const code = ownOpt(openError, "code");
                            if (code === "ELOOP") {
                                throw makeNodeError(
                                    makeTypeError,
                                    "ERR_INVALID_ARG_VALUE",
                                    "The \"filePath\" option must refer to a regular file, not a symbolic link",
                                );
                            }
                            if (code === "EISDIR") {
                                throw makeNodeError(
                                    makeTypeError,
                                    "ERR_INVALID_ARG_VALUE",
                                    "The \"filePath\" option must refer to a regular file",
                                );
                            }
                            throw openError;
                        }
                        historyFd = fd;
                        if (nofollow === null && typeof fsMod.lstatSync === "function") {
                            const linkStats = fsMod.lstatSync(resolvedPath);
                            if (linkStats && typeof linkStats.isSymbolicLink === "function"
                                && linkStats.isSymbolicLink()) {
                                throw makeNodeError(
                                    makeTypeError,
                                    "ERR_INVALID_ARG_VALUE",
                                    "The \"filePath\" option must refer to a regular file, not a symbolic link",
                                );
                            }
                        }
                        const stats = fsMod.fstatSync(fd);
                        if (!stats || typeof stats.isFile !== "function" || !stats.isFile()) {
                            throw makeNodeError(
                                makeTypeError,
                                "ERR_INVALID_ARG_VALUE",
                                "The \"filePath\" option must refer to a regular file",
                            );
                        }
                        if (typeof stats.size === "number" && stats.size > MAX_HISTORY_FILE_BYTES) {
                            throw makeNodeError(
                                makeRangeError,
                                "ERR_OUT_OF_RANGE",
                                "The history file exceeds the maximum allowed size of 8388608 bytes",
                            );
                        }
                        if (!isWin && typeof fsMod.fchmodSync === "function") {
                            fsMod.fchmodSync(fd, 0o600);
                        }
                        const text = this._readAllFromFd(
                            fd,
                            fsMod,
                            typeof stats.size === "number" ? stats.size : 0,
                        );
                        if (typeof text === "string" && text.length <= MAX_HISTORY_FILE_BYTES) {
                            // Scan line-by-line without materializing the
                            // whole split array (NREPL-16): stop after
                            // `size` entries or the byte budget.
                            let scanStart = 0;
                            let loadedChars = 0;
                            while (lines.length < options.size && scanStart < text.length) {
                                let idx = stringIndexOf(text, "\n", scanStart);
                                if (idx === -1) idx = text.length;
                                let lineEnd = idx;
                                if (lineEnd > scanStart && bootStringCharCodeAt(text, lineEnd - 1) === 13) {
                                    lineEnd--;
                                }
                                const line = stringSlice(text, scanStart, lineEnd);
                                if (line.length > 0) {
                                    if (loadedChars + line.length > MAX_HISTORY_FILE_BYTES) break;
                                    replArrayPush(lines, line);
                                    loadedChars += line.length;
                                }
                                scanStart = idx + 1;
                            }
                        }
                    } catch (readError) {
                        if (historyFd !== null && historyFsMod
                            && typeof historyFsMod.closeSync === "function") {
                            try { historyFsMod.closeSync(historyFd); } catch (_) { /* best effort */ }
                            historyFd = null;
                        }
                        if (ownOpt(readError, "code") === "ENOENT") {
                            // A missing parent directory: persistence is
                            // unavailable, but that is not a load error.
                            error = null;
                            canPersist = false;
                        } else {
                            error = readError;
                            canPersist = false;
                        }
                    }
                }
                if (lines.length > 0) {
                    const merged = replArraySlice(this.history, 0);
                    for (let li = 0; li < lines.length; li++) replArrayPush(merged, lines[li]);
                    this.history = replArraySlice(merged, 0, options.size);
                }
                // In-memory byte budget (NREPL-15): count once here;
                // the listener maintains the counter incrementally.
                this._historyChars = 0;
                for (let hi = 0; hi < this.history.length; hi++) {
                    this._historyChars += typeof this.history[hi] === "string"
                        ? this.history[hi].length
                        : 0;
                }
                while (this._historyChars > MAX_HISTORY_FILE_BYTES && this.history.length > 0) {
                    const lastEntry = replArrayPop(this.history);
                    if (typeof lastEntry === "string") this._historyChars -= lastEntry.length;
                }
                if (this._historyListener !== null) {
                    this.removeListener("line", this._historyListener);
                    this._historyListener = null;
                }
                this._closeHistory();
                this._historyFilePath = filePath;
                this._historyFd = historyFd;
                if (canPersist && error === null && historyFd !== null) {
                    this._historyListener = (line) => {
                        if (this._historyOptions === null) return;
                        // node:readline only records history in terminal
                        // mode; REPL history persistence must work for
                        // programmatic (non-terminal) servers too, so the
                        // listener maintains this.history itself and the
                        // already-recorded newest entry is not duplicated.
                        if (
                            typeof line === "string"
                            && line.length > 0
                            && line.length <= MAX_HISTORY_FILE_BYTES
                            && this.history[0] !== line
                        ) {
                            if (this.removeHistoryDuplicates) {
                                for (let hi = this.history.length - 1; hi >= 0; hi--) {
                                    if (this.history[hi] === line) {
                                        if (typeof this.history[hi] === "string") {
                                            this._historyChars -= this.history[hi].length;
                                        }
                                        replArraySplice(this.history, hi, 1);
                                    }
                                }
                            }
                            replArrayUnshift(this.history, line);
                            this._historyChars += line.length;
                            while (this.history.length > this._historyOptions.size) {
                                const popped = replArrayPop(this.history);
                                if (typeof popped === "string") this._historyChars -= popped.length;
                            }
                            // In-memory byte budget alongside the entry cap,
                            // matching the 8 MiB history-file budget. The
                            // counter is maintained incrementally (NREPL-09)
                            // instead of rescanning every entry per line.
                            while (this._historyChars > MAX_HISTORY_FILE_BYTES && this.history.length > 0) {
                                const lastEntry = replArrayPop(this.history);
                                if (typeof lastEntry === "string") {
                                    this._historyChars -= lastEntry.length;
                                }
                            }
                        } else if (this.history[0] === line) {
                            // Terminal readline already recorded the line;
                            // resync the counter (history is small here).
                            this._historyChars = 0;
                            for (let hi = 0; hi < this.history.length; hi++) {
                                this._historyChars += typeof this.history[hi] === "string"
                                    ? this.history[hi].length
                                    : 0;
                            }
                        }
                        // Debounced flush (NREPL-09): bursts of lines
                        // coalesce into one rewrite through the held fd.
                        this._scheduleHistoryFlush();
                    };
                    this.on("line", this._historyListener);
                }
                if (onLoaded) scheduleMicrotask(() => onLoaded(error, this));
            }

            // Relative path of `target` under canonical root `root`, or
            // null when the target escapes. When the canonical spelling
            // escapes (macOS `/var` vs `/private/var`, Windows 8.3 short
            // names or case differences), a purely lexical check against
            // `_fileCommandRootLexical` decides: only if BOTH escape is
            // the target outside. This is string-only -- it performs no
            // lstatSync, so an outside path is never probed (zero stat
            // oracle). Windows comparisons are case-insensitive.
            _fileCommandRelative(root, target, sep, isWin) {
                const escapes = (rel) => rel === ".."
                    || stringStartsWith(rel, ".." + sep)
                    || pathMod.isAbsolute(rel);
                const ciContained = (base) => {
                    const baseParts = replStringSplit(base, sep);
                    const targetParts = replStringSplit(target, sep);
                    let baseEnd = baseParts.length;
                    while (baseEnd > 1 && baseParts[baseEnd - 1] === "") baseEnd--;
                    if (targetParts.length < baseEnd) return null;
                    for (let i = 0; i < baseEnd; i++) {
                        if (replStringToLowerCase(baseParts[i])
                            !== replStringToLowerCase(targetParts[i])) {
                            return null;
                        }
                    }
                    const ciRel = replArrayJoin(replArraySlice(targetParts, baseEnd), sep);
                    return escapes(ciRel) ? null : ciRel;
                };
                const rel = pathMod.relative(root, target);
                if (!escapes(rel)) return rel;
                if (isWin) {
                    const ciRel = ciContained(root);
                    if (ciRel !== null && !escapes(ciRel)) return ciRel;
                }
                const lexical = this._fileCommandRootLexical;
                if (typeof lexical !== "string" || lexical.length === 0) return null;
                let relLex = pathMod.relative(lexical, target);
                if (isWin && escapes(relLex)) {
                    const ciRelLex = ciContained(lexical);
                    if (ciRelLex !== null) relLex = ciRelLex;
                }
                if (escapes(relLex)) return null;
                return relLex;
            }

            // Canonical-anchored spelling of a validated file-command
            // target: `join(canonicalRoot, rel)` where `rel` comes from
            // `_fileCommandRelative` (lexical fallback included), so
            // opens never re-resolve a symlinked parent spelling after
            // the confinement walk validated the canonical components.
            // Without a configured root this is plain resolve(); with
            // a configured root a denied target fails closed instead
            // of falling back to resolve().
            _canonicalFileCommandPath(file) {
                const isWin = ownOpt(processMod, "platform") === "win32";
                let target = pathMod.resolve(String(file));
                if (isWin) target = stripWinVerbatim(target);
                const root = this._fileCommandRootCanonical;
                if (this.fileCommandRoot === null
                    || typeof root !== "string" || root.length === 0) {
                    return target;
                }
                const sep = typeof pathMod.sep === "string" && pathMod.sep.length > 0
                    ? pathMod.sep
                    : "/";
                const rel = this._fileCommandRelative(root, target, sep, isWin);
                if (rel === null) {
                    throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file is outside the configured fileCommandRoot");
                }
                if (rel === "") return root;
                return pathMod.join(root, rel);
            }

            // Fail-closed confinement check: returns null only when
            // the target is provably inside the canonical
            // fileCommandRoot with no symlink on any existing path
            // component below the root. ANY exception, a missing or
            // uncanonicalizable root, or a target outside the root
            // yields "outside" -- never null. The lexical root check
            // runs before any lstatSync on the target, so probing an
            // outside path reveals nothing about its existence.
            _fileCommandError(file) {
                if (!this.allowFileCommands) return "disabled";
                if (this.fileCommandRoot === null) return null;
                try {
                    const root = this._fileCommandRootCanonical;
                    if (typeof root !== "string" || root.length === 0) return "outside";
                    const fsMod = deps._getBuiltin("node:fs");
                    if (!fsMod || typeof fsMod.lstatSync !== "function"
                        || typeof fsMod.realpathSync !== "function") {
                        return "outside";
                    }
                    const sep = typeof pathMod.sep === "string" && pathMod.sep.length > 0
                        ? pathMod.sep
                        : "/";
                    const isWin = ownOpt(processMod, "platform") === "win32";
                    let target = pathMod.resolve(String(file));
                    if (isWin) target = stripWinVerbatim(target);
                    // Canonical containment first; on escape, a lexical
                    // fallback against the as-resolved root spelling
                    // (macOS /var symlink, Windows 8.3) -- string-only,
                    // still zero lstatSync on outside paths. When the
                    // lexical relative is inside, the walk below starts
                    // from the canonical root and joins every lexical
                    // component under it, rejecting any symlink below
                    // the root and re-verifying realpath containment.
                    const rel = this._fileCommandRelative(root, target, sep, isWin);
                    if (rel === null) {
                        return "outside";
                    }
                    if (rel !== "") {
                        const parts = replStringSplit(rel, sep);
                        let cur = root;
                        let deepestExisting = root;
                        for (let pi = 0; pi < parts.length; pi++) {
                            const part = parts[pi];
                            if (part === "" || part === ".") continue;
                            cur = pathMod.join(cur, part);
                            let stats;
                            try {
                                stats = fsMod.lstatSync(cur);
                            } catch (statError) {
                                if (ownOpt(statError, "code") === "ENOENT") break;
                                return "outside";
                            }
                            if (stats && typeof stats.isSymbolicLink === "function"
                                && stats.isSymbolicLink()) {
                                return "outside";
                            }
                            deepestExisting = cur;
                        }
                        let canon;
                        try {
                            canon = fsMod.realpathSync(deepestExisting);
                        } catch (_) {
                            return "outside";
                        }
                        if (isWin) canon = stripWinVerbatim(canon);
                        const rootPrefix = stringEndsWith(root, sep) ? root : root + sep;
                        // Windows paths compare case-insensitively.
                        const canonCmp = isWin ? replStringToLowerCase(canon) : canon;
                        const rootCmp = isWin ? replStringToLowerCase(root) : root;
                        const rootPrefixCmp = isWin ? replStringToLowerCase(rootPrefix) : rootPrefix;
                        if (canonCmp !== rootCmp && !stringStartsWith(canonCmp, rootPrefixCmp)) {
                            return "outside";
                        }
                    }
                    return null;
                } catch (_) {
                    return "outside";
                }
            }

            // Open a .load/.save target exclusively through a file
            // descriptor: O_NOFOLLOW on Unix rejects a final-component
            // symlink (including dangling links) at open time, the
            // fstatSync on that fd must be a regular file, and all
            // I/O goes through the fd -- never a path-based
            // readFileSync/writeFileSync that could re-resolve a
            // swapped path. On Windows (no O_NOFOLLOW) the ancestor
            // walk in _fileCommandError plus an lstatSync final
            // symlink reject are the confinement mechanism; there is
            // no kernel-atomic fd anchoring (see repl.d.ts).
            _openFileCommandTarget(file, writable) {
                const fsMod = deps._getBuiltin("node:fs");
                if (!fsMod || typeof fsMod.openSync !== "function"
                    || typeof fsMod.fstatSync !== "function"
                    || typeof fsMod.closeSync !== "function") {
                    throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "node:fs is blocked by policy");
                }
                const isWin = ownOpt(processMod, "platform") === "win32";
                const constants = fsMod.constants && typeof fsMod.constants === "object"
                    ? fsMod.constants
                    : null;
                const nofollow = !isWin && constants !== null
                    && typeof constants.O_NOFOLLOW === "number" ? constants.O_NOFOLLOW : null;
                // Open the canonical-anchored spelling validated by
                // _fileCommandError, not a fresh resolve() of the
                // caller's spelling (symlinked-parent TOCTOU).
                const target = this._canonicalFileCommandPath(file);
                if (nofollow === null && typeof fsMod.lstatSync === "function") {
                    let stats = null;
                    try {
                        stats = fsMod.lstatSync(target);
                    } catch (statError) {
                        if (ownOpt(statError, "code") !== "ENOENT") {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file is outside the configured fileCommandRoot");
                        }
                    }
                    if (stats && typeof stats.isSymbolicLink === "function" && stats.isSymbolicLink()) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_VALUE",
                            "The \"file\" option must refer to a regular file, not a symbolic link",
                        );
                    }
                }
                let fd;
                try {
                    if (nofollow !== null && constants !== null
                        && typeof constants.O_CREAT === "number") {
                        const access = writable ? constants.O_WRONLY : constants.O_RDONLY;
                        let flags = access | nofollow;
                        if (writable) flags |= constants.O_CREAT;
                        fd = fsMod.openSync(target, flags, 0o666);
                    } else {
                        fd = fsMod.openSync(target, writable ? "w" : "r", 0o666);
                    }
                } catch (openError) {
                    if (ownOpt(openError, "code") === "ELOOP") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_VALUE",
                            "The \"file\" option must refer to a regular file, not a symbolic link",
                        );
                    }
                    if (ownOpt(openError, "code") === "EISDIR" || ownOpt(openError, "code") === "EPERM") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_VALUE",
                            "The \"file\" option must refer to a regular file",
                        );
                    }
                    throw openError;
                }
                let stats;
                try {
                    stats = fsMod.fstatSync(fd);
                } catch (statError) {
                    try { fsMod.closeSync(fd); } catch (_) { /* best effort */ }
                    throw statError;
                }
                if (!stats || typeof stats.isFile !== "function" || !stats.isFile()) {
                    try { fsMod.closeSync(fd); } catch (_) { /* best effort */ }
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_VALUE",
                        "The \"file\" option must refer to a regular file",
                    );
                }
                return { __proto__: null, fd, fsMod, stats };
            }

            _readAllFromFd(fd, fsMod, size) {
                const bytes = new makeUint8Array(size);
                let offset = 0;
                while (offset < size) {
                    const read = fsMod.readSync(fd, bytes, offset, size - offset, offset);
                    if (typeof read !== "number" || read <= 0) break;
                    offset += read;
                }
                const view = offset === size ? bytes : uint8ViewSlice(bytes, 0, offset);
                return host.bufferEncode(view, "utf8");
            }

            _writeAllToFd(fd, fsMod, text) {
                const bytes = host.bufferDecode(text, "utf8");
                let offset = 0;
                while (offset < bytes.length) {
                    const written = fsMod.writeSync(fd, bytes, offset, bytes.length - offset, offset);
                    if (typeof written !== "number" || written <= 0) {
                        throw makeNodeError(makeError, "ERR_IO", "Failed to write file contents");
                    }
                    offset += written;
                }
            }

            _closeHistory() {
                if (this._historyTimer !== null) {
                    try {
                        if (timersMod && typeof timersMod.clearTimeout === "function"
                            && typeof this._historyTimer !== "boolean") {
                            timersMod.clearTimeout(this._historyTimer);
                        }
                    } catch (_) { /* best effort */ }
                    this._historyTimer = null;
                }
                if (this._historyFd !== null) {
                    try {
                        const fsMod = deps._getBuiltin("node:fs");
                        if (fsMod && typeof fsMod.closeSync === "function") {
                            fsMod.closeSync(this._historyFd);
                        }
                    } catch (_) { /* best effort */ }
                    this._historyFd = null;
                }
            }

            _scheduleHistoryFlush() {
                if (this._historyTimer !== null || this._historyOptions === null) return;
                if (timersMod && typeof timersMod.setTimeout === "function") {
                    this._historyTimer = timersMod.setTimeout(() => {
                        this._historyTimer = null;
                        this._flushHistoryNow();
                    }, 10);
                    if (this._historyTimer && typeof this._historyTimer.unref === "function") {
                        this._historyTimer.unref();
                    }
                } else {
                    this._historyTimer = true;
                    scheduleMicrotask(() => {
                        this._historyTimer = null;
                        this._flushHistoryNow();
                    });
                }
            }

            _flushHistoryNow() {
                if (this._historyOptions === null) return;
                // Write exclusively through the descriptor opened at
                // setup: there is deliberately no path-based
                // writeFileSync fallback, so a symlink planted at the
                // path after setup is never followed and a failed
                // open simply disables persistence.
                if (this._historyFd === null) return;
                try {
                    const fsMod = deps._getBuiltin("node:fs");
                    if (!fsMod || typeof fsMod.ftruncateSync !== "function"
                        || typeof fsMod.writeSync !== "function") {
                        return;
                    }
                    const recent = selectHistoryLines(this.history, this._historyOptions.size);
                    const data = replArrayJoin(recent, "\n");
                    fsMod.ftruncateSync(this._historyFd, 0);
                    this._writeAllToFd(this._historyFd, fsMod, data);
                } catch (_) {
                    // A failed history flush must never break evaluation.
                }
            }

            close() {
                if (this.closed) return;
                // Flush pending history synchronously, release the fd,
                // and close synchronously so `closed`/exit are observable
                // immediately after close() returns (NREPL-33).
                const hadPendingTimer = this._historyTimer !== null;
                this._closeHistoryTimerOnly();
                if (hadPendingTimer) this._flushHistoryNow();
                this._closeHistory();
                reflectApplyIntrinsic(interfaceClose, this, []);
            }

            _closeHistoryTimerOnly() {
                if (this._historyTimer !== null) {
                    try {
                        if (timersMod && typeof timersMod.clearTimeout === "function"
                            && typeof this._historyTimer !== "boolean") {
                            timersMod.clearTimeout(this._historyTimer);
                        }
                    } catch (_) { /* best effort */ }
                    this._historyTimer = null;
                }
            }

            _onLine(raw) {
                let cmd = raw;
                if (typeof cmd !== "string") cmd = "";
                if (this.editorMode) {
                    this._onEditorLine(cmd);
                    return;
                }
                const trimmedCmd = stringTrim(cmd);
                if (trimmedCmd.length > 0 &&
                    stringStartsWith(trimmedCmd, ".") &&
                    bootNumberIsNaN(Number(trimmedCmd))) {
                    const space = stringIndexOf(trimmedCmd, " ");
                    const keyword = space === -1
                        ? stringSlice(trimmedCmd, 1)
                        : stringSlice(trimmedCmd, 1, space);
                    const rest = space === -1 ? "" : stringTrim(stringSlice(trimmedCmd, space + 1));
                    if (this._parseCommand(keyword, rest)) return;
                    // `..dot` only reaches here when no `.dot` command is
                    // registered; with an empty buffer that is an invalid
                    // keyword, otherwise the line is source (continuation).
                    if (this._bufferedLines.length === 0
                        && stringSlice(trimmedCmd, 0, 2) !== "..") {
                        writeIfOpen(this.output, "Invalid REPL keyword\n");
                        this.displayPrompt();
                        return;
                    }
                    if (this._bufferedLines.length === 0
                        && stringSlice(trimmedCmd, 0, 2) === ".."
                        && this.commands[keyword] === undefined) {
                        writeIfOpen(this.output, "Invalid REPL keyword\n");
                        this.displayPrompt();
                        return;
                    }
                }
                if (!this._appendBufferedPrecheck(cmd)) {
                    this._bufferedTooLarge();
                    return;
                }
                const evalCmd = this._bufferedText() + cmd + "\n";
                this._evaluateSource(evalCmd, cmd);
            }

            // Editor mode buffers every line until Ctrl+D (`\x04`) finishes or
            // Ctrl+C (`\x03`) cancels. `.finish` is accepted as a portable
            // alternative to Ctrl+D for non-TTY input.
            _onEditorLine(cmd) {
                // `.load` feeds whole files through editor mode. While a load
                // is in flight every line is source: `.finish`, Ctrl+C, and
                // Ctrl+D inside the file must never end the load early or run
                // dot commands before the whole file has been buffered.
                if (this._loadingFile) {
                    if (!this._appendBuffered(cmd)) {
                        this._bufferedTooLarge();
                        return;
                    }
                    if (cmd.length > 0) rememberLine(this, cmd);
                    return;
                }
                if (stringIndexOf(cmd, "\x03") !== -1) {
                    this.editorMode = false;
                    this.clearBufferedCommand();
                    reflectApplyIntrinsic(interfaceSetPrompt, this, [this._initialPrompt]);
                    this.displayPrompt();
                    return;
                }
                const ctrlD = stringIndexOf(cmd, "\x04");
                let finishing = ctrlD !== -1;
                if (ctrlD !== -1) cmd = stringSlice(cmd, 0, ctrlD);
                if (stringTrim(cmd) === ".finish") {
                    finishing = true;
                    cmd = "";
                }
                if (cmd.length > 0) {
                    if (!this._appendBuffered(cmd)) {
                        this.editorMode = false;
                        this._bufferedTooLarge();
                        reflectApplyIntrinsic(interfaceSetPrompt, this, [this._initialPrompt]);
                        return;
                    }
                    rememberLine(this, cmd);
                }
                if (!finishing) return;
                const code = this._bufferedText();
                this.editorMode = false;
                reflectApplyIntrinsic(interfaceSetPrompt, this, [this._initialPrompt]);
                writeIfOpen(this.output, "\n");
                if (stringTrim(code) === "") {
                    this.clearBufferedCommand();
                    this.displayPrompt();
                    return;
                }
                this._evaluateSource(code + "\n", null);
            }

            _evaluateSource(evalCmd, historyLine) {
                const self = this;
                let finished = false;
                const finish = (error, ...rest) => {
                    if (finished) return;
                    finished = true;
                    const hasResult = rest.length > 0;
                    const result = rest.length > 0 ? rest[0] : undefined;
                    if (historyLine !== null) rememberLine(self, historyLine);
                    if (error instanceof Recoverable) {
                        if (historyLine !== null) self._appendBuffered(historyLine);
                        self.displayPrompt();
                        return;
                    }
                    if (error) {
                        // Oversized scripts keep their buffered input with
                        // a clear message instead of silently discarding
                        // the user's pasted code (NREPL-23).
                        let errorCode;
                        try {
                            errorCode = (typeof error === "object" || typeof error === "function")
                                ? error.code
                                : undefined;
                        } catch (_) {
                            errorCode = undefined;
                        }
                        if (errorCode === "ERR_OUT_OF_RANGE") {
                            if (historyLine !== null) self._appendBuffered(historyLine);
                            self._handleError(makeNodeError(
                                makeRangeError,
                                "ERR_OUT_OF_RANGE",
                                "Script exceeds the VM size limit of " + MAX_SCRIPT_BYTES
                                    + " bytes; buffered input kept (use .break to discard)",
                            ));
                            return;
                        }
                        // Clear before reporting so the error prompt is the
                        // normal prompt, not a stale continuation prompt.
                        // Only Recoverable unwraps `.err` (above); arbitrary
                        // thrown objects render as values (NREPL-26).
                        self.clearBufferedCommand();
                        self._handleError(error);
                        return;
                    }
                    self.clearBufferedCommand();
                    if (hasResult && (!self.ignoreUndefined || result !== undefined)) {
                        if (!self.underscoreAssigned) self.last = result;
                        writeIfOpen(self.output, self.writer(result) + "\n");
                    }
                    if (!self.closed) self.displayPrompt();
                };
                try {
                    this.eval(evalCmd, this.context, "repl", finish);
                } catch (error) {
                    // Errors thrown *inside* finish (a throwing writer, or
                    // _handleError rejecting the handler's return value)
                    // must propagate to the caller instead of being
                    // swallowed by the finished guard (NREPL-34).
                    if (finished) throw error;
                    finish(error);
                }
            }

            _parseCommand(keyword, rest) {
                const command = this.commands[keyword];
                if (command === undefined) return false;
                reflectApplyIntrinsic(command.action, this, [rest]);
                return true;
            }
        }

        function writeIfOpen(stream, text) {
            if (stream && typeof stream.write === "function") {
                stream.write(text);
            }
        }

        function rememberLine(repl, cmd) {
            if (!arrayIsArray(repl.lines)) repl.lines = [];
            if (!arrayIsArray(repl.lines.level)) repl.lines.level = [];
            if (typeof repl._linesChars !== "number") repl._linesChars = 0;
            let entry;
            if (cmd) {
                const depth = repl.lines.level.length > 0 ? repl.lines.level.length - 1 : 0;
                entry = replStringRepeat("  ", depth) + cmd;
            } else {
                entry = "";
            }
            // A single entry larger than the whole budget is not
            // retained (the line was still evaluated) - NREPL-14.
            if (entry.length > MAX_LINES_CHARS) {
                if (!cmd) repl.lines.level = [];
                return;
            }
            // Drop oldest entries (adjusting level indices) to stay
            // within the byte budget and the entry cap.
            while (repl.lines.length > 0
                && (repl._linesChars + entry.length > MAX_LINES_CHARS
                    || repl.lines.length >= MAX_LINES)) {
                const dropped = repl.lines[0];
                replArraySplice(repl.lines, 0, 1);
                repl._linesChars -= dropped.length;
                for (let li = 0; li < repl.lines.level.length; li++) {
                    repl.lines.level[li].line--;
                }
                while (repl.lines.level.length > 0
                    && repl.lines.level[0].line < 0) {
                    replArraySplice(repl.lines.level, 0, 1);
                }
            }
            replArrayPush(repl.lines, entry);
            repl._linesChars += entry.length;
            if (!cmd) {
                repl.lines.level = [];
                return;
            }
            let down = 0;
            let up = 0;
            // Count brackets with native indexOf scans instead of a
            // per-character JS loop: editor lines can be megabytes
            // (NREPL-10), and a char-by-char scan costs seconds on
            // slow debug engines. Six passes stay strictly O(N).
            const bracketChars = ["{", "(", "[", "}", ")", "]"];
            for (let bi = 0; bi < bracketChars.length; bi++) {
                const bch = bracketChars[bi];
                let from = 0;
                let at = stringIndexOf(cmd, bch, from);
                while (at !== -1) {
                    if (bi < 3) down++;
                    else up++;
                    from = at + 1;
                    at = stringIndexOf(cmd, bch, from);
                }
            }
            let depth = down - up;
            if (depth > 0) {
                replArrayPush(repl.lines.level, { line: repl.lines.length - 1, depth });
            } else if (depth < 0) {
                while (depth < 0 && repl.lines.level.length > 0) {
                    const current = replArrayPop(repl.lines.level);
                    const remaining = current.depth + depth;
                    if (remaining < 0) {
                        depth = remaining;
                    } else {
                        if (remaining > 0) {
                            current.depth = remaining;
                            replArrayPush(repl.lines.level, current);
                        }
                        break;
                    }
                }
            }
        }

        function isSyntaxErrorLoose(err) {
            if (err instanceof SyntaxErrorCtor) return true;
            try {
                return err !== null
                    && (typeof err === "object" || typeof err === "function")
                    && err.name === "SyntaxError";
            } catch (_) {
                return false;
            }
        }

        function defaultEval(repl, code, context, file, cb) {
            if (vmMod === undefined) {
                cb(makeNodeError(
                    makeError,
                    "ERR_ACCESS_DENIED",
                    "node:repl requires node:vm, which is blocked by policy",
                ));
                return;
            }
            // Strip trailing newlines added by buffering/editor joins so
            // a maximal input at the VM byte limit still evaluates
            // (NREPL-23).
            let end = code.length;
            while (end > 0 && bootStringCharCodeAt(code, end - 1) === 10) end--;
            code = stringSlice(code, 0, end);
            if (stringTrim(code) === "") {
                cb(null);
                return;
            }

            const strict = repl.replMode === REPL_MODE_STRICT && stringTrim(code).length > 0;
            const statement = (source) => strict ? "'use strict'; void 0;\n" + source : source;
            const isV8Sandbox = !repl.useGlobal && typeof host.vmCreate !== "function";
            const runOpts = {
                __proto__: null,
                filename: file,
                breakOnSigint: repl.breakEvalOnSigint === true,
            };

            // Object-literal wrap is decided by a compile-only probe of
            // the parenthesized form (NREPL-22): runtime errors from the
            // wrapped form are never retried as a block statement.
            let evalCode = code;
            if (isObjectLiteral(code)) {
                const wrappedForm = "(" + stringTrim(code) + ")";
                try {
                    checkSyntax(wrappedForm);
                    evalCode = wrappedForm;
                } catch (_) {
                    // Block statement; run the original text.
                }
            }

            const declaredPrev = isV8Sandbox && arrayIsArray(repl._declaredNames)
                ? repl._declaredNames
                : [];
            const pickUnused = (base) => {
                let candidate = base;
                let suffix = 0;
                while (stringIndexOf(evalCode, candidate) !== -1
                    || replArrayIndexOf(declaredPrev, candidate) !== -1) {
                    suffix++;
                    candidate = base + "$" + suffix;
                }
                return candidate;
            };
            const storeName = pickUnused("__vaelReplStore");
            const retName = pickUnused("__vaelReplRet");
            const catchName = pickUnused("__vaelReplErr");
            const newDeclNames = validDeclaredNames(evalCode);
            const storeNames = [];
            for (let i = 0; i < declaredPrev.length; i++) {
                if (replArrayIndexOf(storeNames, declaredPrev[i]) === -1) replArrayPush(storeNames, declaredPrev[i]);
            }
            for (let i = 0; i < newDeclNames.length; i++) {
                if (replArrayIndexOf(storeNames, newDeclNames[i]) === -1) replArrayPush(storeNames, newDeclNames[i]);
            }
            const storeAssign = (names) => {
                const parts = [];
                for (let i = 0; i < names.length; i++) {
                    replArrayPush(parts, storeName + "[\"" + names[i] + "\"] = " + names[i] + ";");
                }
                return replArrayJoin(parts, "\n");
            };
            const epilogueAll = storeAssign(storeNames);
            const epiloguePrev = storeAssign(declaredPrev);

            // On V8 there is no guest realm, so undeclared assignments
            // would land on the host global object and leak between REPL
            // servers (NREPL-01). Move any global created during the line
            // into this server's context object afterwards. Intrinsic
            // tampering (Object.prototype etc.) cannot be undone without
            // a real realm and remains a documented V8 limitation.
            function snapshotGlobals() {
                try {
                    const keys = reflectOwnKeys(bootProtos.globalObject);
                    const seen = objectCreate(null);
                    for (let i = 0; i < keys.length; i++) seen[keys[i]] = true;
                    return seen;
                } catch (_) {
                    return null;
                }
            }
            function moveNewGlobals(before) {
                if (before === null) return;
                let keys;
                try {
                    keys = reflectOwnKeys(bootProtos.globalObject);
                } catch (_) {
                    return;
                }
                for (let i = 0; i < keys.length; i++) {
                    const key = keys[i];
                    if (before[key]) continue;
                    try {
                        // defineDataProp, never assignment: a key like
                        // `__proto__` must become an own binding on the
                        // context, not invoke a prototype setter.
                        defineDataProp(context, key, bootProtos.globalObject[key]);
                        delete bootProtos.globalObject[key];
                    } catch (_) {
                        // Non-configurable host globals stay put.
                    }
                }
            }

            // V8 sandbox execution with declaration persistence
            // (NREPL-17): previous declarations arrive as parameters,
            // this line's declarations are function-scoped locals, and
            // an epilogue stores every declared name back into the
            // context object (also on the throw path for previous
            // names). Form selection is compile-only: a runtime error
            // never falls back to a second execution (NREPL-02/22).
            //
            // Honest V8 limitation (documented in repl.d.ts): V8 has
            // no guest realm here, so a closure created in an earlier
            // turn captures that turn's lexical cells by value --
            // reassigning `let x` in a later turn updates the stored
            // context binding but not the earlier closure (`f()`
            // stays stale), unlike Node's real REPL realm and unlike
            // the QuickJS path, which has true lexical identity.
            // Past 255 persisted names the per-name parameters would
            // exceed MAX_PARAMETERS (256); instead of silently
            // dropping declarations, later turns resolve previous
            // bindings through the contextExtensions object (whose
            // properties the epilogues maintain) and keep persisting
            // new declarations by value.
            function runSandboxV8(source) {
                const before = snapshotGlobals();
                const useDeclaredParams = declaredPrev.length + 1 <= 256;
                const params = [];
                if (useDeclaredParams) {
                    for (let i = 0; i < declaredPrev.length; i++) {
                        replArrayPush(params, declaredPrev[i]);
                    }
                }
                replArrayPush(params, storeName);
                const values = [];
                if (useDeclaredParams) {
                    for (let i = 0; i < declaredPrev.length; i++) {
                        replArrayPush(values, context[declaredPrev[i]]);
                    }
                }
                replArrayPush(values, context);
                const callCompiled = (fn) => {
                    try {
                        if (repl.breakEvalOnSigint && typeof host.vmCall === "function") {
                            return host.vmCall(fn, values, true);
                        }
                        return reflectApplyIntrinsic(fn, undefined, values);
                    } finally {
                        moveNewGlobals(before);
                    }
                };
                const trimmed = stringTrim(source);
                // Manual prefix check (no RegExp.prototype.test
                // dispatch, which guest code could poison).
                let skipExpression = stringStartsWith(trimmed, "function")
                    || stringStartsWith(trimmed, "class ");
                if (!skipExpression && stringStartsWith(trimmed, "async")) {
                    const afterAsync = stringSlice(trimmed, 5);
                    if (afterAsync.length > 0) {
                        const sepCode = bootStringCharCodeAt(afterAsync, 0);
                        const isSep = sepCode === 32 || sepCode === 9 || sepCode === 10
                            || sepCode === 11 || sepCode === 12 || sepCode === 13
                            || sepCode === 160 || sepCode === 0x2028 || sepCode === 0x2029
                            || sepCode === 0xfeff;
                        skipExpression = isSep
                            && stringStartsWith(stringTrim(afterAsync), "function");
                    }
                }
                const errorCodeOf = (err) => {
                    try {
                        return err !== null && typeof err === "object" ? err.code : undefined;
                    } catch (_) {
                        return undefined;
                    }
                };
                // Maximal inputs can exceed the VM byte cap once the
                // persistence wrapper overhead is added; fall back to a
                // plain compile of the user source (sized within the cap)
                // rather than rejecting a line the plain path accepts.
                if (!skipExpression) {
                    const expressionBody = (strict ? "'use strict'; " : "")
                        + "try { const " + retName + " = (" + source + "\n); "
                        + epilogueAll
                        + " return " + retName + "; } catch (" + catchName + ") { "
                        + epiloguePrev + " throw " + catchName + "; }";
                    let expressionFn = null;
                    let compileErr = null;
                    try {
                        expressionFn = vmMod.compileFunction(expressionBody, params, {
                            filename: file,
                            contextExtensions: [context],
                        });
                    } catch (caught) {
                        compileErr = caught;
                    }
                    if (expressionFn !== null) {
                        const value = callCompiled(expressionFn);
                        repl._declaredNames = replArraySlice(storeNames);
                        return value;
                    }
                    if (compileErr !== null && errorCodeOf(compileErr) === "ERR_OUT_OF_RANGE") {
                        try {
                            return callCompiled(plainFallbackCompiled());
                        } catch (fallbackErr) {
                            if (errorCodeOf(fallbackErr) !== "ERR_OUT_OF_RANGE") throw fallbackErr;
                            throw compileErr;
                        }
                    }
                    if (compileErr !== null && !isSyntaxErrorLoose(compileErr)) {
                        moveNewGlobals(before);
                        throw compileErr;
                    }
                }
                function plainFallbackCompiled() {
                    // Compiles the plain statement form (no epilogue
                    // wrapper) for oversized inputs; see plainFallback.
                    return vmMod.compileFunction(statement(source), [], {
                        filename: file,
                        contextExtensions: [context],
                    });
                }
                const statementBody = (strict ? "'use strict'; void 0;\n" : "")
                    + "try {\n" + source + "\n" + epilogueAll
                    + "\n} catch (" + catchName + ") {\n" + epiloguePrev
                    + "\nthrow " + catchName + ";\n}";
                let statementFn;
                try {
                    statementFn = vmMod.compileFunction(statementBody, params, {
                        filename: file,
                        contextExtensions: [context],
                    });
                } catch (caught) {
                    if (errorCodeOf(caught) === "ERR_OUT_OF_RANGE") {
                        return callCompiled(plainFallbackCompiled());
                    }
                    throw caught;
                }
                const value = callCompiled(statementFn);
                repl._declaredNames = replArraySlice(storeNames);
                return value;
            }

            const run = (source) => {
                if (repl.useGlobal) {
                    return vmMod.runInThisContext(statement(source), runOpts);
                }
                if (typeof host.vmCreate === "function") {
                    return vmMod.runInContext(statement(source), context, runOpts);
                }
                return runSandboxV8(source);
            };

            const tlaExpressionSource = (source) =>
                "(async () => { return (" + stringTrim(source) + "\n); })()";
            const tlaStatementSource = (source, decls) => {
                let epilogue = "";
                if (decls.length > 0) {
                    const pairs = [];
                    for (let i = 0; i < decls.length; i++) {
                        replArrayPush(pairs, "\"" + decls[i] + "\": " + decls[i]);
                    }
                    epilogue = "\nreturn { \"__vaelReplDecls\": { " + replArrayJoin(pairs, ", ") + " } };";
                }
                return "(async () => {\n" + statement(source) + epilogue + "\n})()";
            };
            const runTla = (source, decls, isExpression) => {
                let wrapped = isExpression
                    ? tlaExpressionSource(source)
                    : tlaStatementSource(source, decls);
                // Strict mode is prepended OUTSIDE the TLA wrapper
                // (script level for runIn*Context, compileFunction
                // body level below), so no comma/paren breakout of
                // the async wrapper can execute sloppy code.
                if (repl.useGlobal) {
                    if (strict) wrapped = "'use strict';\n" + wrapped;
                    return vmMod.runInThisContext(wrapped, runOpts);
                }
                if (typeof host.vmCreate === "function") {
                    if (strict) wrapped = "'use strict';\n" + wrapped;
                    return vmMod.runInContext(wrapped, context, runOpts);
                }
                const body = (strict ? "'use strict'; " : "") + "return " + wrapped + ";";
                const useTlaParams = declaredPrev.length <= 256;
                const fn = vmMod.compileFunction(
                    body,
                    useTlaParams ? replArraySlice(declaredPrev) : [],
                    {
                        filename: file,
                        contextExtensions: [context],
                    },
                );
                const values = [];
                if (useTlaParams) {
                    for (let i = 0; i < declaredPrev.length; i++) {
                        replArrayPush(values, context[declaredPrev[i]]);
                    }
                }
                // The async function is only *created* here; globals it
                // creates are moved into this context when it settles.
                const before = snapshotGlobals();
                const promise = reflectApplyIntrinsic(fn, undefined, values);
                return promiseThen(promise,
                    (value) => { moveNewGlobals(before); return value; },
                    (rejection) => { moveNewGlobals(before); throw rejection; });
            };

            // Every form decision below is made with compile-only syntax
            // probes *before* any execution (NREPL-02/11/22): user code
            // runs at most once, and a runtime SyntaxError containing
            // "await" or a runtime throw from the object-literal wrap
            // can never trigger a second execution.
            let plainSyntaxValid = true;
            try {
                checkSyntax(evalCode);
            } catch (_) {
                plainSyntaxValid = false;
            }

            let result;
            let err = null;
            let awaitPromise = false;
            let tlaDeclNames = [];
            let tlaIsExpression = false;

            if (plainSyntaxValid) {
                try {
                    result = run(evalCode);
                } catch (caught) {
                    err = caught;
                }
            } else {
                const exprTla = tlaExpressionSource(evalCode);
                let exprValid = false;
                try {
                    checkSyntax(exprTla);
                    exprValid = true;
                } catch (_) { /* not an await expression */ }
                const decls = validDeclaredNames(evalCode);
                const stmtTla = tlaStatementSource(evalCode, decls);
                let stmtValid = false;
                try {
                    checkSyntax(stmtTla);
                    stmtValid = true;
                } catch (_) { /* not an await statement */ }
                if (exprValid && decls.length === 0) {
                    tlaIsExpression = true;
                    try {
                        result = runTla(evalCode, [], true);
                        awaitPromise = true;
                    } catch (caught) {
                        err = caught;
                    }
                } else if (stmtValid) {
                    // TLA declarations persist via the epilogue return
                    // (NREPL-18): the awaited marker object carries the
                    // declared values back to the host below.
                    tlaDeclNames = decls;
                    try {
                        result = runTla(evalCode, decls, false);
                        awaitPromise = true;
                    } catch (caught) {
                        err = caught;
                    }
                } else if (exprValid) {
                    tlaIsExpression = true;
                    try {
                        result = runTla(evalCode, [], true);
                        awaitPromise = true;
                    } catch (caught) {
                        err = caught;
                    }
                } else {
                    // Neither TLA form parses: run the plain form once
                    // to surface the original SyntaxError (a parse
                    // failure means no user code executed).
                    try {
                        result = run(evalCode);
                    } catch (caught) {
                        err = caught;
                    }
                }
            }

            if (err !== null && isSyntaxErrorLoose(err) && isRecoverableError(err, evalCode)) {
                err = new Recoverable(err);
            }

            if (awaitPromise) {
                promiseThen(result, (value) => {
                    let finalValue = value;
                    if (!tlaIsExpression && tlaDeclNames.length > 0
                        && value !== null && typeof value === "object") {
                        let declsObj;
                        try {
                            declsObj = value["__vaelReplDecls"];
                        } catch (_) {
                            declsObj = undefined;
                        }
                        if (declsObj !== null && typeof declsObj === "object") {
                            const target = repl.useGlobal ? bootProtos.globalObject : context;
                            for (let i = 0; i < tlaDeclNames.length; i++) {
                                try {
                                    defineDataProp(
                                        target,
                                        tlaDeclNames[i],
                                        declsObj[tlaDeclNames[i]],
                                    );
                                } catch (_) { /* readonly context slot */ }
                            }
                            if (isV8Sandbox) {
                                const merged = replArraySlice(declaredPrev);
                                for (let i = 0; i < tlaDeclNames.length; i++) {
                                    if (replArrayIndexOf(merged, tlaDeclNames[i]) === -1) {
                                        replArrayPush(merged, tlaDeclNames[i]);
                                    }
                                }
                                repl._declaredNames = merged;
                            }
                            finalValue = undefined;
                        }
                    }
                    cb(null, finalValue);
                }, (rejection) => cb(rejection));
                return;
            }
            cb(err, result);
        }

        function defineDefaultCommands(repl) {
            repl.defineCommand("break", {
                help: "Sometimes you get stuck, this gets you out",
                action() {
                    this.clearBufferedCommand();
                    this.displayPrompt();
                },
            });
            repl.defineCommand("clear", {
                help: repl.useGlobal ? "Alias for .break" : "Break, and also clear the local context",
                action() {
                    this.clearBufferedCommand();
                    if (!this.useGlobal) {
                        writeIfOpen(this.output, "Clearing context...\n");
                        this.resetContext();
                    }
                    this.displayPrompt();
                },
            });
            repl.defineCommand("exit", {
                help: "Exit the REPL",
                action() {
                    this.close();
                },
            });
            repl.defineCommand("help", {
                help: "Print this help message",
                action() {
                    const names = replArraySort(objectKeys(this.commands));
                    let longest = 0;
                    for (let index = 0; index < names.length; index++) {
                        if (names[index].length > longest) longest = names[index].length;
                    }
                    for (let index = 0; index < names.length; index++) {
                        const name = names[index];
                        const command = this.commands[name];
                        const spaces = replStringRepeat(" ", longest - name.length + 3);
                        writeIfOpen(
                            this.output,
                            "." + escapeControlText(name)
                                + (command.help ? spaces + escapeControlText(String(command.help)) : "") + "\n",
                        );
                    }
                    writeIfOpen(
                        this.output,
                        "\nPress Ctrl+C to abort current expression, Ctrl+D to exit the REPL\n",
                    );
                    this.displayPrompt();
                },
            });
            repl.defineCommand("save", {
                help: "Save all evaluated commands in this REPL session to a file",
                action(file) {
                    try {
                        if (file === "") {
                            throw makeNodeError(makeError, "ERR_MISSING_ARGS", "The \"file\" argument must be specified");
                        }
                        const fileStr = String(file);
                        const denied = this._fileCommandError(fileStr);
                        if (denied === "disabled") {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file commands are disabled (allowFileCommands: false)");
                        }
                        if (denied !== null) {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file is outside the configured fileCommandRoot");
                        }
                        const data = replArrayJoin(this.lines, "\n");
                        const opened = this._openFileCommandTarget(fileStr, true);
                        try {
                            if (typeof opened.fsMod.ftruncateSync === "function") {
                                opened.fsMod.ftruncateSync(opened.fd, 0);
                            }
                            this._writeAllToFd(opened.fd, opened.fsMod, data);
                        } finally {
                            try { opened.fsMod.closeSync(opened.fd); } catch (_) { /* best effort */ }
                        }
                        writeIfOpen(this.output, "Session saved to: " + escapeControlText(fileStr) + "\n");
                    } catch (error) {
                        if (ownOpt(error, "code") === "ERR_MISSING_ARGS") {
                            writeIfOpen(this.output, escapeControlText(String(error.message)) + "\n");
                        } else if (ownOpt(error, "code") === "ERR_ACCESS_DENIED") {
                            writeIfOpen(this.output, "Failed to save: " + escapeControlText(String(file)) + " (" + escapeControlText(String(error.message)) + ")\n");
                        } else {
                            writeIfOpen(this.output, "Failed to save: " + escapeControlText(String(file)) + "\n");
                        }
                    }
                    this.displayPrompt();
                },
            });
            repl.defineCommand("load", {
                help: "Load JS from a file into the REPL session",
                action(file) {
                    try {
                        if (file === "") {
                            throw makeNodeError(makeError, "ERR_MISSING_ARGS", "The \"file\" argument must be specified");
                        }
                        const fileStr = String(file);
                        const denied = this._fileCommandError(fileStr);
                        if (denied === "disabled") {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file commands are disabled (allowFileCommands: false)");
                        }
                        if (denied !== null) {
                            throw makeNodeError(makeError, "ERR_ACCESS_DENIED", "file is outside the configured fileCommandRoot");
                        }
                        const opened = this._openFileCommandTarget(fileStr, false);
                        let data;
                        try {
                            if (typeof opened.stats.size === "number"
                                && opened.stats.size > MAX_SCRIPT_BYTES) {
                                throw makeNodeError(
                                    makeRangeError,
                                    "ERR_OUT_OF_RANGE",
                                    "exceeds the maximum size of 1048576 bytes",
                                );
                            }
                            data = this._readAllFromFd(
                                opened.fd,
                                opened.fsMod,
                                typeof opened.stats.size === "number" ? opened.stats.size : 0,
                            );
                        } finally {
                            try { opened.fsMod.closeSync(opened.fd); } catch (_) { /* best effort */ }
                        }
                        if (typeof data !== "string") data = "";
                        // Feed the whole file, including an added
                        // trailing newline, while editor mode is on so
                        // `_onEditorLine` buffers it verbatim instead
                        // of parsing dot commands. `_loadingFile`
                        // keeps `.finish`/Ctrl+C/Ctrl+D inside the
                        // file from ending the load early. The empty
                        // write after the finally block flushes the
                        // buffered source for evaluation, and both
                        // flags are guaranteed false even if a write
                        // throws.
                        try {
                            this.editorMode = true;
                            this._loadingFile = true;
                            this.write(data + "\n");
                        } finally {
                            this._loadingFile = false;
                            this.editorMode = false;
                        }
                        this.write("\n");
                    } catch (error) {
                        if (ownOpt(error, "code") === "ERR_MISSING_ARGS") {
                            writeIfOpen(this.output, escapeControlText(String(error.message)) + "\n");
                        } else if (ownOpt(error, "code") === "ERR_ACCESS_DENIED") {
                            writeIfOpen(this.output, "Failed to load: " + escapeControlText(String(file)) + " (" + escapeControlText(String(error.message)) + ")\n");
                        } else if (ownOpt(error, "code") === "ERR_OUT_OF_RANGE") {
                            writeIfOpen(this.output, "Failed to load: " + escapeControlText(String(file)) + " exceeds the maximum size of 1048576 bytes\n");
                        } else if (ownOpt(error, "code") === "ERR_INVALID_ARG_VALUE") {
                            writeIfOpen(this.output, "Failed to load: " + escapeControlText(String(file)) + " is not a valid file\n");
                        } else {
                            writeIfOpen(this.output, "Failed to load: " + escapeControlText(String(file)) + "\n");
                        }
                    }
                    this.displayPrompt();
                },
            });
            if (repl.terminal) {
                repl.defineCommand("editor", {
                    help: "Enter editor mode",
                    action() {
                        this.editorMode = true;
                        reflectApplyIntrinsic(interfaceSetPrompt, this, [""]);
                        writeIfOpen(this.output, "// Entering editor mode (Ctrl+D to finish, Ctrl+C to cancel)\n");
                    },
                });
            }
        }

        function defaultCompleter(line, callback) {
            const text = typeof line === "string" ? line : "";
            const hits = [];
            // Dedupe with a null-prototype seen-set (O(1) per candidate)
            // instead of linear indexOf scans (NREPL-12).
            const seen = objectCreate(null);
            const pushKey = (key) => {
                if (typeof key !== "string" || seen[key]) return;
                seen[key] = true;
                if (stringStartsWith(key, text) && hits.length < 1000) replArrayPush(hits, key);
            };
            const pushKeys = (keys) => {
                if (!keys) return;
                for (let index = 0; index < keys.length; index++) pushKey(keys[index]);
            };
            // Command names first, then the effective evaluation scope
            // (NREPL-31): the VM guest realm's globals on Lite, or the
            // host globals that V8 sandbox code actually resolves
            // through the context-extension object.
            try {
                const commandNames = objectKeys(this.commands);
                for (let index = 0; index < commandNames.length; index++) {
                    pushKey("." + commandNames[index]);
                }
            } catch (_) { /* commands object unavailable */ }
            try {
                pushKeys(reflectOwnKeys(this.context));
            } catch (_) {
                // A proxy-backed context may reject enumeration.
            }
            try {
                if (!this.useGlobal && typeof host.vmCreate === "function" && vmMod) {
                    // Honor allowBlockingCompletions: unless blocking
                    // completions were explicitly allowed, evaluating
                    // the guest-global lookup gets a short VM deadline
                    // so a proxy/getter-backed context cannot stall
                    // tab completion indefinitely.
                    const completionOpts = this.allowBlockingCompletions
                        ? undefined
                        : { __proto__: null, timeout: 100 };
                    pushKeys(vmMod.runInContext("Reflect.ownKeys(this)", this.context, completionOpts));
                } else {
                    pushKeys(reflectOwnKeys(bootProtos.globalObject));
                }
            } catch (_) {
                // Guest/global enumeration is best-effort.
            }
            replArraySort(hits);
            callback(null, [hits, text]);
        }

        function start(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode) {
            return new REPLServerImpl(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode);
        }

        // Node's REPLServer is a real class: calling it without `new`
        // throws (NREPL-29). Subclass construction still works through
        // Reflect.construct with the derived new.target.
        function REPLServer(...args) {
            if (!new.target) {
                throw new makeTypeError("Class constructor REPLServer cannot be invoked without 'new'");
            }
            if (new.target !== REPLServer) {
                return reflectConstruct(REPLServerImpl, args, new.target);
            }
            return reflectConstruct(REPLServerImpl, args, REPLServerImpl);
        }
        REPLServer.prototype = REPLServerImpl.prototype;
        Object.setPrototypeOf(REPLServer, Interface);
        objectDefineProperty(REPLServerImpl.prototype, "constructor", {
            value: REPLServer,
            writable: true,
            configurable: true,
            enumerable: false,
        });

        let replBuiltinLibs = null;
        function getReplBuiltinLibs() {
            if (replBuiltinLibs === null) {
                const moduleMod = deps._getBuiltin("node:module");
                if (moduleMod === undefined || moduleMod === null
                    || !arrayIsArray(moduleMod.builtinModules)) {
                    replBuiltinLibs = [];
                    return replBuiltinLibs;
                }
                const all = moduleMod.builtinModules;
                replBuiltinLibs = [];
                for (let index = 0; index < all.length; index++) {
                    const name = all[index];
                    if (typeof name !== "string") continue;
                    if (stringStartsWith(name, "node:") || stringStartsWith(name, "_")) continue;
                    replArrayPush(replBuiltinLibs, name);
                }
            }
            return replBuiltinLibs;
        }
        function setReplBuiltinLibs(value) {
            replBuiltinLibs = value;
        }

        const replModObj = {
            start,
            writer,
            REPLServer,
            REPL_MODE_SLOPPY,
            REPL_MODE_STRICT,
            Recoverable,
            isValidSyntax,
        };
        objectDefineProperty(replModObj, "builtinModules", {
            __proto__: null,
            configurable: true,
            enumerable: false,
            get: getReplBuiltinLibs,
            set: setReplBuiltinLibs,
        });
        objectDefineProperty(replModObj, "_builtinLibs", {
            __proto__: null,
            configurable: true,
            enumerable: false,
            get: getReplBuiltinLibs,
            set: setReplBuiltinLibs,
        });
        replMod = objectFreeze(replModObj);
    }
