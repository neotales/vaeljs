function installVaelAnsi(host) {
    "use strict";

    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const freeze = Object.freeze;
    const create = Object.create;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectPrototype = Object.prototype;
    const ownKeys = Reflect.ownKeys;
    const hasOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const isArray = Array.isArray;
    const isInteger = Number.isInteger;
    const charCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const codePointAt = Function.prototype.call.bind(String.prototype.codePointAt);
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strIncludes = Function.prototype.call.bind(String.prototype.includes);
    const strToLowerCase = Function.prototype.call.bind(String.prototype.toLowerCase);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);

    if (host !== undefined && host !== null && typeof host !== "object") {
        throw new NativeTypeError("vael:ansi host must be an object when provided");
    }
    const rawGetEnv = host == null ? undefined : host.getEnv;
    if (rawGetEnv !== undefined && typeof rawGetEnv !== "function") {
        throw new NativeTypeError("vael:ansi host.getEnv must be a function");
    }
    const rawIsStdoutTty = host == null ? undefined : host.isStdoutTty;
    if (rawIsStdoutTty !== undefined && typeof rawIsStdoutTty !== "function") {
        throw new NativeTypeError("vael:ansi host.isStdoutTty must be a function");
    }

    const getEnv = rawGetEnv === undefined ? () => undefined : rawGetEnv;
    const isStdoutTty = rawIsStdoutTty === undefined ? () => false : rawIsStdoutTty;

    const ESC = "\x1b";
    const CSI = "\x1b[";
    const OSC = "\x1b]";
    const ST = "\x1b\\";
    const BEL = "\x07";
    const RESET = "\x1b[0m";

    const ColorLevel = freeze(
        assignNull({
            NONE: 0,
            BASIC: 1,
            ANSI256: 2,
            TRUECOLOR: 3,
        }),
    );

    const CursorShape = freeze(
        assignNull({
            DEFAULT: 0,
            BLOCK_BLINK: 1,
            BLOCK: 2,
            UNDERLINE_BLINK: 3,
            UNDERLINE: 4,
            BAR_BLINK: 5,
            BAR: 6,
        }),
    );

    function assignNull(source) {
        const target = create(null);
        const keys = ownKeys(source);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            target[key] = source[key];
        }
        return target;
    }

    function readEnv(name) {
        const value = getEnv(name);
        return typeof value === "string" ? value : undefined;
    }

    function detectColorLevel() {
        const forceColor = readEnv("FORCE_COLOR");
        if (forceColor !== undefined && forceColor !== "") {
            const lower = strToLowerCase(forceColor);
            if (forceColor === "0" || lower === "false") return ColorLevel.NONE;
            if (forceColor === "1") return ColorLevel.BASIC;
            if (forceColor === "2") return ColorLevel.ANSI256;
            if (forceColor === "3") return ColorLevel.TRUECOLOR;
            return ColorLevel.BASIC;
        }

        const noColor = readEnv("NO_COLOR");
        if (noColor !== undefined && noColor !== "") {
            return ColorLevel.NONE;
        }

        const term = readEnv("TERM");
        if (term === "dumb") {
            return ColorLevel.NONE;
        }

        if (!isStdoutTty()) {
            return ColorLevel.NONE;
        }

        const colorterm = readEnv("COLORTERM");
        if (colorterm !== undefined) {
            const lower = strToLowerCase(colorterm);
            if (lower === "truecolor" || lower === "24bit") {
                return ColorLevel.TRUECOLOR;
            }
        }

        const wtSession = readEnv("WT_SESSION");
        if (wtSession !== undefined && wtSession !== "") {
            return ColorLevel.TRUECOLOR;
        }

        if (term !== undefined && strIncludes(strToLowerCase(term), "256color")) {
            return ColorLevel.ANSI256;
        }

        return ColorLevel.BASIC;
    }

    function isColorEnabled() {
        return detectColorLevel() > ColorLevel.NONE;
    }

    function assertString(value, name) {
        if (typeof value !== "string") {
            throw new NativeTypeError(name + " must be a string");
        }
    }

    function assertByte(value, name) {
        if (typeof value !== "number") {
            throw new NativeTypeError(name + " must be a number");
        }
        if (!isInteger(value) || value < 0 || value > 255) {
            throw new NativeRangeError(name + " must be an integer between 0 and 255");
        }
    }

    function assertNonNegInt(value, name) {
        if (typeof value !== "number") {
            throw new NativeTypeError(name + " must be a number");
        }
        if (!isInteger(value) || value < 0) {
            throw new NativeRangeError(name + " must be a non-negative integer");
        }
    }

    function assertPosInt(value, name) {
        if (typeof value !== "number") {
            throw new NativeTypeError(name + " must be a number");
        }
        if (!isInteger(value) || value < 1) {
            throw new NativeRangeError(name + " must be a positive integer");
        }
    }

    function assertInt(value, name) {
        if (typeof value !== "number") {
            throw new NativeTypeError(name + " must be a number");
        }
        if (!isInteger(value)) {
            throw new NativeRangeError(name + " must be an integer");
        }
    }

    function replaceAllLiteral(str, search, replacement) {
        let idx = strIndexOf(str, search);
        if (idx === -1) return str;
        const searchLen = search.length;
        let out = "";
        let last = 0;
        while (idx !== -1) {
            out += strSlice(str, last, idx) + replacement;
            last = idx + searchLen;
            idx = strIndexOf(str, search, last);
        }
        out += strSlice(str, last, str.length);
        return out;
    }

    function applySgr(open, close, text) {
        assertString(text, "text");
        if (text.length === 0) return "";
        return open + replaceAllLiteral(text, close, open) + close;
    }

    function makeSgr(openCode, closeCode) {
        const open = CSI + openCode + "m";
        const close = CSI + closeCode + "m";
        return function sgrStyle(text) {
            return applySgr(open, close, text);
        };
    }

    const bold = makeSgr(1, 22);
    const dim = makeSgr(2, 22);
    const italic = makeSgr(3, 23);
    const underline = makeSgr(4, 24);
    const blink = makeSgr(5, 25);
    const inverse = makeSgr(7, 27);
    const hidden = makeSgr(8, 28);
    const strikethrough = makeSgr(9, 29);
    const overline = makeSgr(53, 55);
    const reset = makeSgr(0, 0);

    const black = makeSgr(30, 39);
    const red = makeSgr(31, 39);
    const green = makeSgr(32, 39);
    const yellow = makeSgr(33, 39);
    const blue = makeSgr(34, 39);
    const magenta = makeSgr(35, 39);
    const cyan = makeSgr(36, 39);
    const white = makeSgr(37, 39);
    const gray = makeSgr(90, 39);
    const brightBlack = makeSgr(90, 39);
    const brightRed = makeSgr(91, 39);
    const brightGreen = makeSgr(92, 39);
    const brightYellow = makeSgr(93, 39);
    const brightBlue = makeSgr(94, 39);
    const brightMagenta = makeSgr(95, 39);
    const brightCyan = makeSgr(96, 39);
    const brightWhite = makeSgr(97, 39);

    const bgBlack = makeSgr(40, 49);
    const bgRed = makeSgr(41, 49);
    const bgGreen = makeSgr(42, 49);
    const bgYellow = makeSgr(43, 49);
    const bgBlue = makeSgr(44, 49);
    const bgMagenta = makeSgr(45, 49);
    const bgCyan = makeSgr(46, 49);
    const bgWhite = makeSgr(47, 49);
    const bgBrightBlack = makeSgr(100, 49);
    const bgBrightRed = makeSgr(101, 49);
    const bgBrightGreen = makeSgr(102, 49);
    const bgBrightYellow = makeSgr(103, 49);
    const bgBrightBlue = makeSgr(104, 49);
    const bgBrightMagenta = makeSgr(105, 49);
    const bgBrightCyan = makeSgr(106, 49);
    const bgBrightWhite = makeSgr(107, 49);

    function rgb256(code, text) {
        assertByte(code, "code");
        assertString(text, "text");
        if (text.length === 0) return "";
        return applySgr(CSI + "38;5;" + code + "m", CSI + "39m", text);
    }

    function bgRgb256(code, text) {
        assertByte(code, "code");
        assertString(text, "text");
        if (text.length === 0) return "";
        return applySgr(CSI + "48;5;" + code + "m", CSI + "49m", text);
    }

    function rgb24(r, g, b, text) {
        assertByte(r, "r");
        assertByte(g, "g");
        assertByte(b, "b");
        assertString(text, "text");
        if (text.length === 0) return "";
        return applySgr(CSI + "38;2;" + r + ";" + g + ";" + b + "m", CSI + "39m", text);
    }

    function bgRgb24(r, g, b, text) {
        assertByte(r, "r");
        assertByte(g, "g");
        assertByte(b, "b");
        assertString(text, "text");
        if (text.length === 0) return "";
        return applySgr(CSI + "48;2;" + r + ";" + g + ";" + b + "m", CSI + "49m", text);
    }

    function hexDigit(code) {
        if (code >= 48 && code <= 57) return code - 48;
        if (code >= 65 && code <= 70) return code - 55;
        if (code >= 97 && code <= 102) return code - 87;
        return -1;
    }

    function parseHex(color) {
        assertString(color, "color");
        const raw = color.length > 0 && charCodeAt(color, 0) === 35 ? strSlice(color, 1) : color;
        if (raw.length === 3) {
            const d0 = hexDigit(charCodeAt(raw, 0));
            const d1 = hexDigit(charCodeAt(raw, 1));
            const d2 = hexDigit(charCodeAt(raw, 2));
            if (d0 === -1 || d1 === -1 || d2 === -1) {
                throw new NativeRangeError("invalid hex color");
            }
            return [(d0 << 4) | d0, (d1 << 4) | d1, (d2 << 4) | d2];
        }
        if (raw.length === 6) {
            const d0 = hexDigit(charCodeAt(raw, 0));
            const d1 = hexDigit(charCodeAt(raw, 1));
            const d2 = hexDigit(charCodeAt(raw, 2));
            const d3 = hexDigit(charCodeAt(raw, 3));
            const d4 = hexDigit(charCodeAt(raw, 4));
            const d5 = hexDigit(charCodeAt(raw, 5));
            if (d0 === -1 || d1 === -1 || d2 === -1 || d3 === -1 || d4 === -1 || d5 === -1) {
                throw new NativeRangeError("invalid hex color");
            }
            return [(d0 << 4) | d1, (d2 << 4) | d3, (d4 << 4) | d5];
        }
        throw new NativeRangeError("invalid hex color");
    }

    function hex(color, text) {
        const rgb = parseHex(color);
        return rgb24(rgb[0], rgb[1], rgb[2], text);
    }

    function bgHex(color, text) {
        const rgb = parseHex(color);
        return bgRgb24(rgb[0], rgb[1], rgb[2], text);
    }

    const FG_NAMED = assignNull({
        black: 30,
        red: 31,
        green: 32,
        yellow: 33,
        blue: 34,
        magenta: 35,
        cyan: 36,
        white: 37,
        gray: 90,
        brightBlack: 90,
        brightRed: 91,
        brightGreen: 92,
        brightYellow: 93,
        brightBlue: 94,
        brightMagenta: 95,
        brightCyan: 96,
        brightWhite: 97,
    });

    const BG_NAMED = assignNull({
        black: 40,
        red: 41,
        green: 42,
        yellow: 43,
        blue: 44,
        magenta: 45,
        cyan: 46,
        white: 47,
        gray: 100,
        brightBlack: 100,
        brightRed: 101,
        brightGreen: 102,
        brightYellow: 103,
        brightBlue: 104,
        brightMagenta: 105,
        brightCyan: 106,
        brightWhite: 107,
    });

    const STYLE_ALLOWED_KEYS = assignNull({
        bold: true,
        dim: true,
        italic: true,
        underline: true,
        blink: true,
        inverse: true,
        hidden: true,
        strikethrough: true,
        overline: true,
        fg: true,
        bg: true,
    });

    const STYLE_MODIFIERS = [
        ["bold", bold],
        ["dim", dim],
        ["italic", italic],
        ["underline", underline],
        ["blink", blink],
        ["inverse", inverse],
        ["hidden", hidden],
        ["strikethrough", strikethrough],
        ["overline", overline],
    ];

    function assertPlainOptions(options, name) {
        if (options === null || typeof options !== "object" || isArray(options)) {
            throw new NativeTypeError(name + " must be a plain object");
        }
        const proto = getPrototypeOf(options);
        if (proto !== null && proto !== objectPrototype) {
            throw new NativeTypeError(name + " must be a plain object");
        }
    }

    function resolveColorSpec(spec, isBg) {
        const label = isBg ? "bg" : "fg";
        if (typeof spec === "string") {
            if (spec.length > 0 && charCodeAt(spec, 0) === 35) {
                const rgb = parseHex(spec);
                const open = CSI + (isBg ? "48" : "38") + ";2;" + rgb[0] + ";" + rgb[1] + ";" + rgb[2] + "m";
                const close = CSI + (isBg ? "49" : "39") + "m";
                return [open, close];
            }
            const table = isBg ? BG_NAMED : FG_NAMED;
            if (hasOwn(table, spec)) {
                return [CSI + table[spec] + "m", CSI + (isBg ? "49" : "39") + "m"];
            }
            throw new NativeRangeError("unknown " + label + " color: " + spec);
        }
        if (typeof spec === "number") {
            assertByte(spec, label);
            return [CSI + (isBg ? "48" : "38") + ";5;" + spec + "m", CSI + (isBg ? "49" : "39") + "m"];
        }
        if (isArray(spec)) {
            if (spec.length !== 3) {
                throw new NativeRangeError(label + " RGB tuple must have 3 elements");
            }
            if (!hasOwn(spec, 0) || !hasOwn(spec, 1) || !hasOwn(spec, 2)) {
                throw new NativeTypeError(label + " RGB tuple elements must be own properties");
            }
            const r = spec[0];
            const g = spec[1];
            const b = spec[2];
            assertByte(r, label + "[0]");
            assertByte(g, label + "[1]");
            assertByte(b, label + "[2]");
            return [
                CSI + (isBg ? "48" : "38") + ";2;" + r + ";" + g + ";" + b + "m",
                CSI + (isBg ? "49" : "39") + "m",
            ];
        }
        throw new NativeTypeError(label + " must be a color name, hex string, 0..255 number, or [r, g, b] tuple");
    }

    function style(text, options) {
        assertString(text, "text");
        if (options === undefined) return text;
        assertPlainOptions(options, "options");

        const keys = ownKeys(options);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            if (typeof key !== "string" || !hasOwn(STYLE_ALLOWED_KEYS, key)) {
                throw new NativeTypeError("unknown style option");
            }
        }

        const activeModifiers = [];
        for (let i = 0; i < STYLE_MODIFIERS.length; i++) {
            const entry = STYLE_MODIFIERS[i];
            const name = entry[0];
            if (hasOwn(options, name)) {
                const value = options[name];
                if (value !== undefined) {
                    if (typeof value !== "boolean") {
                        throw new NativeTypeError(name + " option must be a boolean");
                    }
                    if (value) {
                        arrayPush(activeModifiers, entry[1]);
                    }
                }
            }
        }

        let fgPair = null;
        if (hasOwn(options, "fg")) {
            const fg = options.fg;
            if (fg !== undefined) {
                fgPair = resolveColorSpec(fg, false);
            }
        }
        let bgPair = null;
        if (hasOwn(options, "bg")) {
            const bg = options.bg;
            if (bg !== undefined) {
                bgPair = resolveColorSpec(bg, true);
            }
        }

        if (text.length === 0) return "";

        let result = text;
        if (fgPair !== null) {
            result = applySgr(fgPair[0], fgPair[1], result);
        }
        if (bgPair !== null) {
            result = applySgr(bgPair[0], bgPair[1], result);
        }
        for (let i = activeModifiers.length - 1; i >= 0; i--) {
            result = activeModifiers[i](result);
        }
        return result;
    }

    function cursorUp(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "A";
    }

    function cursorDown(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "B";
    }

    function cursorForward(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "C";
    }

    function cursorBack(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "D";
    }

    function cursorNextLine(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "E";
    }

    function cursorPrevLine(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "F";
    }

    function cursorHorizontalAbsolute(col) {
        const c = col === undefined ? 1 : col;
        assertPosInt(c, "col");
        return CSI + c + "G";
    }

    function cursorTo(col, row) {
        assertPosInt(col, "col");
        if (row === undefined) {
            return CSI + col + "G";
        }
        assertPosInt(row, "row");
        return CSI + row + ";" + col + "H";
    }

    function cursorMove(dx, dy) {
        assertInt(dx, "dx");
        const y = dy === undefined ? 0 : dy;
        assertInt(y, "dy");
        let out = "";
        if (dx > 0) out += CSI + dx + "C";
        else if (dx < 0) out += CSI + (-dx) + "D";
        if (y > 0) out += CSI + y + "B";
        else if (y < 0) out += CSI + (-y) + "A";
        return out;
    }

    function cursorHome() {
        return CSI + "H";
    }

    function cursorSave() {
        return ESC + "7";
    }

    function cursorRestore() {
        return ESC + "8";
    }

    function cursorHide() {
        return CSI + "?25l";
    }

    function cursorShow() {
        return CSI + "?25h";
    }

    function cursorShape(shape) {
        const value = shape === undefined ? CursorShape.DEFAULT : shape;
        assertInt(value, "shape");
        if (value < 0 || value > 6) {
            throw new NativeRangeError("shape must be between 0 and 6");
        }
        return CSI + value + " q";
    }

    function eraseScreen() {
        return CSI + "2J";
    }

    function eraseScreenToEnd() {
        return CSI + "0J";
    }

    function eraseScreenToStart() {
        return CSI + "1J";
    }

    function eraseScrollback() {
        return CSI + "3J";
    }

    function clearScreen() {
        return CSI + "2J" + CSI + "3J" + CSI + "H";
    }

    function eraseLine() {
        return CSI + "2K";
    }

    function eraseLineToEnd() {
        return CSI + "0K";
    }

    function eraseLineToStart() {
        return CSI + "1K";
    }

    function eraseLines(count) {
        assertInt(count, "count");
        if (count <= 0) return "";
        let out = "";
        for (let i = 0; i < count; i++) {
            if (i > 0) out += CSI + "1A";
            out += CSI + "2K";
        }
        return out + CSI + "G";
    }

    function scrollUp(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "S";
    }

    function scrollDown(n) {
        const count = n === undefined ? 1 : n;
        assertNonNegInt(count, "n");
        return count === 0 ? "" : CSI + count + "T";
    }

    function enterAltScreen() {
        return CSI + "?1049h";
    }

    function exitAltScreen() {
        return CSI + "?1049l";
    }

    function enableLineWrap() {
        return CSI + "?7h";
    }

    function disableLineWrap() {
        return CSI + "?7l";
    }

    function sanitizeOscText(str) {
        const stripped = stripAnsi(str);
        let out = "";
        let start = 0;
        for (let i = 0; i < stripped.length; i++) {
            const code = charCodeAt(stripped, i);
            if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
                if (i > start) out += strSlice(stripped, start, i);
                start = i + 1;
            }
        }
        if (start === 0) return stripped;
        if (start < stripped.length) out += strSlice(stripped, start, stripped.length);
        return out;
    }

    function sanitizeOscParamValue(str) {
        const clean = sanitizeOscText(str);
        let out = "";
        let start = 0;
        for (let i = 0; i < clean.length; i++) {
            const code = charCodeAt(clean, i);
            if (code === 0x3b || code === 0x3a) {
                if (i > start) out += strSlice(clean, start, i);
                start = i + 1;
            }
        }
        if (start === 0) return clean;
        if (start < clean.length) out += strSlice(clean, start, clean.length);
        return out;
    }

    function setTitle(title) {
        assertString(title, "title");
        return OSC + "0;" + sanitizeOscText(title) + BEL;
    }

    function hyperlink(text, url, id) {
        assertString(text, "text");
        assertString(url, "url");
        let params = "";
        if (id !== undefined) {
            assertString(id, "id");
            const cleanId = sanitizeOscParamValue(id);
            if (cleanId.length > 0) {
                params = "id=" + cleanId;
            }
        }
        const cleanUrl = sanitizeOscText(url);
        return OSC + "8;" + params + ";" + cleanUrl + ST + text + OSC + "8;;" + ST;
    }

    function syncOutputStart() {
        return CSI + "?2026h";
    }

    function syncOutputEnd() {
        return CSI + "?2026l";
    }

    function syncOutput(content) {
        assertString(content, "content");
        return CSI + "?2026h" + content + CSI + "?2026l";
    }

    function beep() {
        return BEL;
    }

    function newAnsiScanState() {
        return { oscFrom: -1, dcsFrom: -1 };
    }

    function matchAnsiAt(str, idx, scanState) {
        const len = str.length;
        const first = charCodeAt(str, idx);
        if (first === 0x9b) {
            let j = idx + 1;
            while (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x3f) j++;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x40 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (first !== 0x1b || idx + 1 >= len) return 0;

        const next = charCodeAt(str, idx + 1);
        if (next === 0x5b) {
            // CSI
            let j = idx + 2;
            while (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x3f) j++;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x40 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (next === 0x5d) {
            // OSC terminated by BEL, ST (ESC \), or 8-bit ST (0x9C)
            if (scanState !== undefined && scanState.oscFrom !== -1 && idx >= scanState.oscFrom) {
                return 0;
            }
            let j = idx + 2;
            while (j < len) {
                const c = charCodeAt(str, j);
                if (c === 0x07 || c === 0x9c) return j + 1 - idx;
                if (c === 0x1b && j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                j++;
            }
            if (scanState !== undefined && scanState.oscFrom === -1) scanState.oscFrom = idx;
            return 0;
        }
        if (next === 0x50 || next === 0x58 || next === 0x5e || next === 0x5f) {
            // DCS / SOS / PM / APC terminated by ST (ESC \) or 8-bit ST (0x9C)
            if (scanState !== undefined && scanState.dcsFrom !== -1 && idx >= scanState.dcsFrom) {
                return 0;
            }
            let j = idx + 2;
            while (j < len) {
                const c = charCodeAt(str, j);
                if (c === 0x9c) return j + 1 - idx;
                if (c === 0x1b && j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                j++;
            }
            if (scanState !== undefined && scanState.dcsFrom === -1) scanState.dcsFrom = idx;
            return 0;
        }
        if (next >= 0x20 && next <= 0x2f) {
            // nF escape sequence (e.g. ESC ( B)
            let j = idx + 2;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (next >= 0x30 && next <= 0x7e) {
            // 2-byte ESC sequence
            return 2;
        }
        return 0;
    }

    function stripAnsi(input) {
        assertString(input, "input");
        let out = "";
        let last = 0;
        const scanState = newAnsiScanState();
        for (let i = 0; i < input.length; ) {
            const c = charCodeAt(input, i);
            if (c === 0x1b || c === 0x9b) {
                const seqLen = matchAnsiAt(input, i, scanState);
                if (seqLen > 0) {
                    if (i > last) out += strSlice(input, last, i);
                    i += seqLen;
                    last = i;
                    continue;
                }
            }
            i++;
        }
        if (last === 0) return input;
        if (last < input.length) out += strSlice(input, last, input.length);
        return out;
    }

    function codePointWidth(cp) {
        // C0, DEL, C1 control characters
        if (cp < 0x20 || (cp >= 0x7f && cp <= 0x9f)) return 0;
        // Combining & zero-width ranges
        if (
            (cp >= 0x0300 && cp <= 0x036f) ||
            (cp >= 0x1ab0 && cp <= 0x1aff) ||
            (cp >= 0x1dc0 && cp <= 0x1dff) ||
            (cp >= 0x200b && cp <= 0x200f) ||
            (cp >= 0x2060 && cp <= 0x206f) ||
            (cp >= 0x20d0 && cp <= 0x20ff) ||
            (cp >= 0xfe00 && cp <= 0xfe0f) ||
            (cp >= 0xfe20 && cp <= 0xfe2f) ||
            cp === 0xfeff ||
            (cp >= 0xe0100 && cp <= 0xe01ef)
        ) {
            return 0;
        }
        // East Asian Wide / Fullwidth and Emoji presentation blocks
        if (
            (cp >= 0x1100 && cp <= 0x115f) ||
            cp === 0x2329 ||
            cp === 0x232a ||
            (cp >= 0x2e80 && cp <= 0x303e) ||
            (cp >= 0x3040 && cp <= 0xa4cf) ||
            (cp >= 0xac00 && cp <= 0xd7a3) ||
            (cp >= 0xf900 && cp <= 0xfaff) ||
            (cp >= 0xfe10 && cp <= 0xfe19) ||
            (cp >= 0xfe30 && cp <= 0xfe6f) ||
            (cp >= 0xff00 && cp <= 0xff60) ||
            (cp >= 0xffe0 && cp <= 0xffe6) ||
            (cp >= 0x1f300 && cp <= 0x1faff) ||
            (cp >= 0x20000 && cp <= 0x3fffd)
        ) {
            return 2;
        }
        return 1;
    }

    function visibleWidth(input) {
        assertString(input, "input");
        const plain = stripAnsi(input);
        let width = 0;
        for (let i = 0; i < plain.length; ) {
            const cp = codePointAt(plain, i);
            width += codePointWidth(cp);
            i += cp > 0xffff ? 2 : 1;
        }
        return width;
    }

    function isSgrSequence(seq) {
        return seq.length >= 3 &&
            charCodeAt(seq, 0) === 0x1b &&
            charCodeAt(seq, 1) === 0x5b &&
            charCodeAt(seq, seq.length - 1) === 0x6d;
    }

    function parseSgrCodes(seq) {
        const inner = strSlice(seq, 2, seq.length - 1);
        if (inner.length === 0) return [0];
        const parts = [];
        let start = 0;
        for (let i = 0; i <= inner.length; i++) {
            if (i === inner.length || charCodeAt(inner, i) === 59) {
                const token = strSlice(inner, start, i);
                if (token.length === 0) {
                    arrayPush(parts, 0);
                } else {
                    let val = 0;
                    let valid = true;
                    for (let k = 0; k < token.length; k++) {
                        const d = charCodeAt(token, k) - 48;
                        if (d < 0 || d > 9) {
                            valid = false;
                            break;
                        }
                        val = val * 10 + d;
                    }
                    if (!valid) return null;
                    arrayPush(parts, val);
                }
                start = i + 1;
            }
        }
        return parts;
    }

    function updateSgrState(active, seq) {
        if (!isSgrSequence(seq)) return;
        const codes = parseSgrCodes(seq);
        if (codes === null) {
            arrayPush(active, seq);
            return;
        }
        for (let i = 0; i < codes.length; i++) {
            const c = codes[i];
            if (c === 0) {
                active.length = 0;
            } else if (c === 22) {
                removeSgrByCode(active, 1);
                removeSgrByCode(active, 2);
            } else if (c === 23) {
                removeSgrByCode(active, 3);
            } else if (c === 24) {
                removeSgrByCode(active, 4);
            } else if (c === 25) {
                removeSgrByCode(active, 5);
            } else if (c === 27) {
                removeSgrByCode(active, 7);
            } else if (c === 28) {
                removeSgrByCode(active, 8);
            } else if (c === 29) {
                removeSgrByCode(active, 9);
            } else if (c === 55) {
                removeSgrByCode(active, 53);
            } else if (c === 39) {
                removeSgrForeground(active);
            } else if (c === 49) {
                removeSgrBackground(active);
            } else if (c === 38) {
                removeSgrForeground(active);
                if (i + 2 < codes.length && codes[i + 1] === 5) {
                    arrayPush(active, CSI + "38;5;" + codes[i + 2] + "m");
                    i += 2;
                } else if (i + 4 < codes.length && codes[i + 1] === 2) {
                    arrayPush(
                        active,
                        CSI + "38;2;" + codes[i + 2] + ";" + codes[i + 3] + ";" + codes[i + 4] + "m",
                    );
                    i += 4;
                }
            } else if (c === 48) {
                removeSgrBackground(active);
                if (i + 2 < codes.length && codes[i + 1] === 5) {
                    arrayPush(active, CSI + "48;5;" + codes[i + 2] + "m");
                    i += 2;
                } else if (i + 4 < codes.length && codes[i + 1] === 2) {
                    arrayPush(
                        active,
                        CSI + "48;2;" + codes[i + 2] + ";" + codes[i + 3] + ";" + codes[i + 4] + "m",
                    );
                    i += 4;
                }
            } else if ((c >= 30 && c <= 37) || (c >= 90 && c <= 97)) {
                removeSgrForeground(active);
                arrayPush(active, CSI + c + "m");
            } else if ((c >= 40 && c <= 47) || (c >= 100 && c <= 107)) {
                removeSgrBackground(active);
                arrayPush(active, CSI + c + "m");
            } else {
                arrayPush(active, CSI + c + "m");
            }
        }
    }

    function removeSgrByCode(active, code) {
        const target = CSI + code + "m";
        let write = 0;
        for (let i = 0; i < active.length; i++) {
            if (active[i] !== target) {
                active[write++] = active[i];
            }
        }
        active.length = write;
    }

    function removeSgrForeground(active) {
        let write = 0;
        for (let i = 0; i < active.length; i++) {
            const seq = active[i];
            const codes = parseSgrCodes(seq);
            const c = codes !== null && codes.length > 0 ? codes[0] : -1;
            const isFg = c === 38 || (c >= 30 && c <= 37) || (c >= 90 && c <= 97);
            if (!isFg) {
                active[write++] = seq;
            }
        }
        active.length = write;
    }

    function removeSgrBackground(active) {
        let write = 0;
        for (let i = 0; i < active.length; i++) {
            const seq = active[i];
            const codes = parseSgrCodes(seq);
            const c = codes !== null && codes.length > 0 ? codes[0] : -1;
            const isBg = c === 48 || (c >= 40 && c <= 47) || (c >= 100 && c <= 107);
            if (!isBg) {
                active[write++] = seq;
            }
        }
        active.length = write;
    }

    function sliceByVisibleWidth(str, maxWidth) {
        let out = "";
        let width = 0;
        let sawSgr = false;
        const active = [];
        const scanState = newAnsiScanState();
        let pendingAnsi = "";
        const pendingSeqs = [];
        for (let i = 0; i < str.length; ) {
            const c = charCodeAt(str, i);
            if (c === 0x1b || c === 0x9b) {
                const seqLen = matchAnsiAt(str, i, scanState);
                if (seqLen > 0) {
                    const seq = strSlice(str, i, i + seqLen);
                    pendingAnsi += seq;
                    arrayPush(pendingSeqs, seq);
                    i += seqLen;
                    continue;
                }
            }
            const cp = codePointAt(str, i);
            const charLen = cp > 0xffff ? 2 : 1;
            const w = codePointWidth(cp);
            if (maxWidth === 0 || width + w > maxWidth) {
                break;
            }
            if (pendingAnsi.length > 0) {
                out += pendingAnsi;
                for (let p = 0; p < pendingSeqs.length; p++) {
                    if (isSgrSequence(pendingSeqs[p])) {
                        sawSgr = true;
                        updateSgrState(active, pendingSeqs[p]);
                    }
                }
                pendingAnsi = "";
                pendingSeqs.length = 0;
            }
            out += strSlice(str, i, i + charLen);
            width += w;
            i += charLen;
        }
        return { text: out, activeCount: active.length, sawSgr };
    }

    function truncate(input, maxWidth, options) {
        assertString(input, "input");
        assertNonNegInt(maxWidth, "maxWidth");

        let ellipsis = "…";
        if (options !== undefined) {
            assertPlainOptions(options, "options");
            if (hasOwn(options, "ellipsis")) {
                const rawEllipsis = options.ellipsis;
                if (rawEllipsis !== undefined) {
                    assertString(rawEllipsis, "options.ellipsis");
                    ellipsis = rawEllipsis;
                }
            }
        }

        if (visibleWidth(input) <= maxWidth) {
            return input;
        }

        const ellipsisWidth = visibleWidth(ellipsis);
        if (maxWidth <= ellipsisWidth) {
            const sliced = sliceByVisibleWidth(ellipsis, maxWidth);
            return sliced.activeCount > 0 ? sliced.text + RESET : sliced.text;
        }

        const targetWidth = maxWidth - ellipsisWidth;
        const prefix = sliceByVisibleWidth(input, targetWidth);
        let result = prefix.text + ellipsis;
        if (prefix.activeCount > 0) {
            result += RESET;
        }
        return result;
    }

    function tokenizeLine(line) {
        const tokens = [];
        const scanState = newAnsiScanState();
        let i = 0;
        while (i < line.length) {
            const c = charCodeAt(line, i);
            if (c === 0x1b || c === 0x9b) {
                const seqLen = matchAnsiAt(line, i, scanState);
                if (seqLen > 0) {
                    arrayPush(tokens, { type: "ansi", value: strSlice(line, i, i + seqLen), width: 0 });
                    i += seqLen;
                    continue;
                }
            }
            if (c === 0x20 || c === 0x09) {
                arrayPush(tokens, {
                    type: "space",
                    value: strSlice(line, i, i + 1),
                    width: codePointWidth(c),
                });
                i += 1;
                continue;
            }
            const cp = codePointAt(line, i);
            const charLen = cp > 0xffff ? 2 : 1;
            arrayPush(tokens, {
                type: "char",
                value: strSlice(line, i, i + charLen),
                width: codePointWidth(cp),
            });
            i += charLen;
        }
        return tokens;
    }

    function splitLines(str) {
        const lines = [];
        let start = 0;
        let idx = strIndexOf(str, "\n");
        while (idx !== -1) {
            arrayPush(lines, strSlice(str, start, idx));
            start = idx + 1;
            idx = strIndexOf(str, "\n", start);
        }
        arrayPush(lines, strSlice(str, start, str.length));
        return lines;
    }

    function wrap(input, maxWidth, options) {
        assertString(input, "input");
        assertPosInt(maxWidth, "maxWidth");

        let hard = false;
        if (options !== undefined) {
            assertPlainOptions(options, "options");
            if (hasOwn(options, "hard")) {
                const rawHard = options.hard;
                if (rawHard !== undefined) {
                    if (typeof rawHard !== "boolean") {
                        throw new NativeTypeError("options.hard must be a boolean");
                    }
                    hard = rawHard;
                }
            }
        }

        const paragraphs = splitLines(input);
        const outLines = [];
        const activeSgr = [];

        for (let p = 0; p < paragraphs.length; p++) {
            const tokens = tokenizeLine(paragraphs[p]);
            let curLine = arrayJoin(activeSgr, "");
            let curWidth = 0;

            let idx = 0;
            while (idx < tokens.length) {
                const tok = tokens[idx];
                if (tok.type === "ansi") {
                    curLine += tok.value;
                    updateSgrState(activeSgr, tok.value);
                    idx++;
                    continue;
                }

                if (tok.type === "space") {
                    // Collect contiguous spaces and any inline ANSI sequences inside them
                    let spaceRaw = "";
                    let spaceWidth = 0;
                    const spaceAnsi = [];
                    while (idx < tokens.length && (tokens[idx].type === "space" || tokens[idx].type === "ansi")) {
                        if (tokens[idx].type === "space") {
                            spaceRaw += tokens[idx].value;
                            spaceWidth += tokens[idx].width;
                        } else {
                            spaceRaw += tokens[idx].value;
                            arrayPush(spaceAnsi, tokens[idx].value);
                        }
                        idx++;
                    }

                    // Peek next word width
                    let nextWordWidth = 0;
                    let k = idx;
                    while (k < tokens.length && tokens[k].type !== "space") {
                        nextWordWidth += tokens[k].width;
                        k++;
                    }

                    if (curWidth === 0) {
                        // Leading spaces on a line
                        if (spaceWidth <= maxWidth) {
                            curLine += spaceRaw;
                            curWidth += spaceWidth;
                            for (let a = 0; a < spaceAnsi.length; a++) {
                                updateSgrState(activeSgr, spaceAnsi[a]);
                            }
                        } else {
                            // Drop overflowing spaces while keeping inline ANSI/SGR balanced
                            for (let a = 0; a < spaceAnsi.length; a++) {
                                curLine += spaceAnsi[a];
                                updateSgrState(activeSgr, spaceAnsi[a]);
                            }
                        }
                    } else if (idx < tokens.length && curWidth + spaceWidth + nextWordWidth <= maxWidth) {
                        curLine += spaceRaw;
                        curWidth += spaceWidth;
                        for (let a = 0; a < spaceAnsi.length; a++) {
                            updateSgrState(activeSgr, spaceAnsi[a]);
                        }
                    } else if (idx === tokens.length) {
                        // Trailing spaces at end of paragraph: keep if they fit, otherwise keep ANSI balanced
                        if (curWidth + spaceWidth <= maxWidth) {
                            curLine += spaceRaw;
                            curWidth += spaceWidth;
                            for (let a = 0; a < spaceAnsi.length; a++) {
                                updateSgrState(activeSgr, spaceAnsi[a]);
                            }
                        } else {
                            for (let a = 0; a < spaceAnsi.length; a++) {
                                curLine += spaceAnsi[a];
                                updateSgrState(activeSgr, spaceAnsi[a]);
                            }
                        }
                    } else {
                        // Wrap at this whitespace boundary
                        if (activeSgr.length > 0) {
                            curLine += RESET;
                        }
                        arrayPush(outLines, curLine);
                        for (let a = 0; a < spaceAnsi.length; a++) {
                            updateSgrState(activeSgr, spaceAnsi[a]);
                        }
                        curLine = arrayJoin(activeSgr, "");
                        curWidth = 0;
                    }
                    continue;
                }

                // Collect word (char + ansi tokens up to next space)
                const wordStart = idx;
                let wordWidth = 0;
                while (idx < tokens.length && tokens[idx].type !== "space") {
                    wordWidth += tokens[idx].width;
                    idx++;
                }
                const wordTokens = arraySlice(tokens, wordStart, idx);

                if (curWidth > 0 && curWidth + wordWidth > maxWidth) {
                    if (activeSgr.length > 0) {
                        curLine += RESET;
                    }
                    arrayPush(outLines, curLine);
                    curLine = arrayJoin(activeSgr, "");
                    curWidth = 0;
                }

                if (!hard || wordWidth <= maxWidth) {
                    for (let w = 0; w < wordTokens.length; w++) {
                        const wt = wordTokens[w];
                        curLine += wt.value;
                        curWidth += wt.width;
                        if (wt.type === "ansi") {
                            updateSgrState(activeSgr, wt.value);
                        }
                    }
                } else {
                    for (let w = 0; w < wordTokens.length; w++) {
                        const wt = wordTokens[w];
                        if (wt.type === "ansi") {
                            curLine += wt.value;
                            updateSgrState(activeSgr, wt.value);
                            continue;
                        }
                        if (curWidth > 0 && curWidth + wt.width > maxWidth) {
                            if (activeSgr.length > 0) {
                                curLine += RESET;
                            }
                            arrayPush(outLines, curLine);
                            curLine = arrayJoin(activeSgr, "");
                            curWidth = 0;
                        }
                        curLine += wt.value;
                        curWidth += wt.width;
                    }
                }
            }

            if (activeSgr.length > 0) {
                curLine += RESET;
            }
            arrayPush(outLines, curLine);
        }

        return arrayJoin(outLines, "\n");
    }

    const mod = create(null);
    mod.BEL = BEL;
    mod.CSI = CSI;
    mod.ColorLevel = ColorLevel;
    mod.CursorShape = CursorShape;
    mod.ESC = ESC;
    mod.OSC = OSC;
    mod.RESET = RESET;
    mod.ST = ST;
    mod.beep = freeze(beep);
    mod.bgBlack = freeze(bgBlack);
    mod.bgBlue = freeze(bgBlue);
    mod.bgBrightBlack = freeze(bgBrightBlack);
    mod.bgBrightBlue = freeze(bgBrightBlue);
    mod.bgBrightCyan = freeze(bgBrightCyan);
    mod.bgBrightGreen = freeze(bgBrightGreen);
    mod.bgBrightMagenta = freeze(bgBrightMagenta);
    mod.bgBrightRed = freeze(bgBrightRed);
    mod.bgBrightWhite = freeze(bgBrightWhite);
    mod.bgBrightYellow = freeze(bgBrightYellow);
    mod.bgCyan = freeze(bgCyan);
    mod.bgGreen = freeze(bgGreen);
    mod.bgHex = freeze(bgHex);
    mod.bgMagenta = freeze(bgMagenta);
    mod.bgRed = freeze(bgRed);
    mod.bgRgb24 = freeze(bgRgb24);
    mod.bgRgb256 = freeze(bgRgb256);
    mod.bgWhite = freeze(bgWhite);
    mod.bgYellow = freeze(bgYellow);
    mod.black = freeze(black);
    mod.blink = freeze(blink);
    mod.blue = freeze(blue);
    mod.bold = freeze(bold);
    mod.brightBlack = freeze(brightBlack);
    mod.brightBlue = freeze(brightBlue);
    mod.brightCyan = freeze(brightCyan);
    mod.brightGreen = freeze(brightGreen);
    mod.brightMagenta = freeze(brightMagenta);
    mod.brightRed = freeze(brightRed);
    mod.brightWhite = freeze(brightWhite);
    mod.brightYellow = freeze(brightYellow);
    mod.clearScreen = freeze(clearScreen);
    mod.cursorBack = freeze(cursorBack);
    mod.cursorDown = freeze(cursorDown);
    mod.cursorForward = freeze(cursorForward);
    mod.cursorHide = freeze(cursorHide);
    mod.cursorHome = freeze(cursorHome);
    mod.cursorHorizontalAbsolute = freeze(cursorHorizontalAbsolute);
    mod.cursorMove = freeze(cursorMove);
    mod.cursorNextLine = freeze(cursorNextLine);
    mod.cursorPrevLine = freeze(cursorPrevLine);
    mod.cursorRestore = freeze(cursorRestore);
    mod.cursorSave = freeze(cursorSave);
    mod.cursorShape = freeze(cursorShape);
    mod.cursorShow = freeze(cursorShow);
    mod.cursorTo = freeze(cursorTo);
    mod.cursorUp = freeze(cursorUp);
    mod.cyan = freeze(cyan);
    mod.detectColorLevel = freeze(detectColorLevel);
    mod.dim = freeze(dim);
    mod.disableLineWrap = freeze(disableLineWrap);
    mod.enableLineWrap = freeze(enableLineWrap);
    mod.enterAltScreen = freeze(enterAltScreen);
    mod.eraseLine = freeze(eraseLine);
    mod.eraseLineToEnd = freeze(eraseLineToEnd);
    mod.eraseLineToStart = freeze(eraseLineToStart);
    mod.eraseLines = freeze(eraseLines);
    mod.eraseScreen = freeze(eraseScreen);
    mod.eraseScreenToEnd = freeze(eraseScreenToEnd);
    mod.eraseScreenToStart = freeze(eraseScreenToStart);
    mod.eraseScrollback = freeze(eraseScrollback);
    mod.exitAltScreen = freeze(exitAltScreen);
    mod.gray = freeze(gray);
    mod.green = freeze(green);
    mod.hex = freeze(hex);
    mod.hidden = freeze(hidden);
    mod.hyperlink = freeze(hyperlink);
    mod.inverse = freeze(inverse);
    mod.isColorEnabled = freeze(isColorEnabled);
    mod.italic = freeze(italic);
    mod.magenta = freeze(magenta);
    mod.overline = freeze(overline);
    mod.red = freeze(red);
    mod.reset = freeze(reset);
    mod.rgb24 = freeze(rgb24);
    mod.rgb256 = freeze(rgb256);
    mod.scrollDown = freeze(scrollDown);
    mod.scrollUp = freeze(scrollUp);
    mod.setTitle = freeze(setTitle);
    mod.strikethrough = freeze(strikethrough);
    mod.stripAnsi = freeze(stripAnsi);
    mod.style = freeze(style);
    mod.syncOutput = freeze(syncOutput);
    mod.syncOutputEnd = freeze(syncOutputEnd);
    mod.syncOutputStart = freeze(syncOutputStart);
    mod.truncate = freeze(truncate);
    mod.underline = freeze(underline);
    mod.visibleWidth = freeze(visibleWidth);
    mod.white = freeze(white);
    mod.wrap = freeze(wrap);
    mod.yellow = freeze(yellow);

    return freeze(mod);
}
