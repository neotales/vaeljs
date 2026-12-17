function installVaelAnsi(host) {
    "use strict";

    const hostObject = host !== null && typeof host === "object" ? host : null;
    const hostIntrinsics =
        hostObject !== null &&
        hostObject.intrinsics !== null &&
        typeof hostObject.intrinsics === "object"
            ? hostObject.intrinsics
            : null;
    function bindCall(fn) {
        return Function.prototype.call.bind(fn);
    }
    // The fallback is a thunk: it must never touch a mutable prototype unless
    // the bootstrap-captured intrinsic bag is actually missing the entry.
    function pick(name, fallback) {
        if (hostIntrinsics !== null) {
            const value = hostIntrinsics[name];
            if (value !== undefined) return value;
        }
        return fallback();
    }
    const NativeTypeError = pick("NativeTypeError", () => TypeError);
    const NativeRangeError = pick("NativeRangeError", () => RangeError);
    const freeze = pick("freeze", () => Object.freeze);
    const create = pick("create", () => Object.create);
    const getPrototypeOf = pick("getPrototypeOf", () => Object.getPrototypeOf);
    const getOwnPropertyDescriptor = pick("getOwnPropertyDescriptor", () => Object.getOwnPropertyDescriptor);
    const objectPrototype = pick("objectPrototype", () => Object.prototype);
    const ownKeys = pick("ownKeys", () => Reflect.ownKeys);
    const hasOwn = pick("hasOwn", () => bindCall(Object.prototype.hasOwnProperty));
    const isArray = pick("isArray", () => Array.isArray);
    const isInteger = pick("isInteger", () => Number.isInteger);
    const fnCall = pick("fnCall", () => bindCall(Function.prototype.call));
    const charCodeAt = pick("charCodeAt", () => bindCall(String.prototype.charCodeAt));
    const codePointAt = pick("codePointAt", () => bindCall(String.prototype.codePointAt));
    const strSlice = pick("strSlice", () => bindCall(String.prototype.slice));
    const strIndexOf = pick("strIndexOf", () => bindCall(String.prototype.indexOf));
    const strIncludes = pick("strIncludes", () => bindCall(String.prototype.includes));
    const strRepeat = pick("strRepeat", () => bindCall(String.prototype.repeat));
    const strToLowerCase = pick("strToLowerCase", () => bindCall(String.prototype.toLowerCase));
    // Null-prototype integer-indexed lists avoid Array.prototype numeric
    // setters while keeping indexed reads and captured join calls generic.
    function newList() {
        const list = create(null);
        list.length = 0;
        return list;
    }
    function listPush(list, value) {
        const index = list.length;
        list[index] = value;
        list.length = index + 1;
    }

    const common = createAnsiCommon(charCodeAt, codePointAt, strSlice);
    const newAnsiScanState = common.newScanState;
    const matchAnsiAt = common.matchAnsiAt;
    const unterminatedDropLength = common.unterminatedDropLength;
    const isAnsiOpenerCode = common.isAnsiOpenerCode;
    const commonStrip = common.strip;
    const codePointWidth = common.codePointWidth;
    const nextCluster = common.nextCluster;
    const isSgrSequence = common.isSgrSequence;
    const newSgrState = common.newSgrState;
    const updateSgrState = common.updateSgrState;
    const hasActiveSgr = common.hasActiveSgr;
    const sgrStateString = common.sgrStateString;
    const newOsc8State = common.newOsc8State;
    const updateOsc8State = common.updateOsc8State;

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

    let colorLevelOverride = undefined;
    let detectedColorLevel = undefined;

    function setColorLevel(level) {
        if (level === undefined) {
            colorLevelOverride = undefined;
            detectedColorLevel = undefined;
            return;
        }
        if (typeof level !== "number") {
            throw new NativeTypeError("level must be a number or undefined");
        }
        if (!isInteger(level) || level < 0 || level > 3) {
            throw new NativeRangeError("level must be an integer between 0 and 3");
        }
        colorLevelOverride = level;
        detectedColorLevel = undefined;
    }

    function computeColorLevel() {
        const forceColor = readEnv("FORCE_COLOR");
        if (forceColor !== undefined && forceColor !== "") {
            const lower = strToLowerCase(forceColor);
            if (forceColor === "0" || lower === "false") return ColorLevel.NONE;
            if (forceColor === "1") return ColorLevel.BASIC;
            if (forceColor === "2") return ColorLevel.ANSI256;
            if (forceColor === "3") return ColorLevel.TRUECOLOR;
            return ColorLevel.BASIC;
        }

        const clicolorForce = readEnv("CLICOLOR_FORCE");
        if (clicolorForce !== undefined && clicolorForce !== "" && clicolorForce !== "0") {
            return ColorLevel.BASIC;
        }

        const noColor = readEnv("NO_COLOR");
        if (noColor !== undefined && noColor !== "") {
            return ColorLevel.NONE;
        }

        const clicolor = readEnv("CLICOLOR");
        if (clicolor === "0") {
            return ColorLevel.NONE;
        }

        const term = readEnv("TERM");
        if (term !== undefined && strToLowerCase(term) === "dumb") {
            return ColorLevel.NONE;
        }

        const ansicon = readEnv("ANSICON");
        if (ansicon !== undefined && ansicon !== "") {
            return ColorLevel.BASIC;
        }
        const conEmu = readEnv("ConEmuANSI");
        if (conEmu !== undefined && strToLowerCase(conEmu) === "on") {
            return ColorLevel.BASIC;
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

    function detectColorLevel() {
        if (colorLevelOverride !== undefined) return colorLevelOverride;
        if (detectedColorLevel === undefined) {
            detectedColorLevel = computeColorLevel();
        }
        return detectedColorLevel;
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
        return open + replaceAllLiteral(text, close, close + open) + close;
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

    // Existing `ansi.test.js` TOCTOU tests require one own getter invocation to
    // supply the value, so a present own accessor is called once with the
    // receiver as `this`; a setter-only or non-callable accessor is treated as
    // absent (undefined). Option descriptors are snapshotted by `style` before
    // any getter runs so reentrant mutation cannot change later reads.
    function descriptorValue(descriptor, receiver) {
        if (descriptor === undefined) return undefined;
        if (hasOwn(descriptor, "get") || hasOwn(descriptor, "set")) {
            const getter = hasOwn(descriptor, "get") ? descriptor.get : undefined;
            if (typeof getter !== "function") return undefined;
            return fnCall(getter, receiver);
        }
        return hasOwn(descriptor, "value") ? descriptor.value : undefined;
    }

    function readOption(options, key) {
        return descriptorValue(getOwnPropertyDescriptor(options, key), options);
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
            const d0 = getOwnPropertyDescriptor(spec, 0);
            const d1 = getOwnPropertyDescriptor(spec, 1);
            const d2 = getOwnPropertyDescriptor(spec, 2);
            if (d0 === undefined || d1 === undefined || d2 === undefined) {
                throw new NativeTypeError(label + " RGB tuple elements must be own properties");
            }
            const r = descriptorValue(d0, spec);
            const g = descriptorValue(d1, spec);
            const b = descriptorValue(d2, spec);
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

        // Snapshot every option descriptor before invoking any own getter so a
        // reentrant getter cannot change the fields later reads observe.
        const modifierDescriptors = newList();
        for (let i = 0; i < STYLE_MODIFIERS.length; i++) {
            listPush(
                modifierDescriptors,
                getOwnPropertyDescriptor(options, STYLE_MODIFIERS[i][0]),
            );
        }
        const fgDescriptor = getOwnPropertyDescriptor(options, "fg");
        const bgDescriptor = getOwnPropertyDescriptor(options, "bg");

        const activeModifiers = newList();
        for (let i = 0; i < STYLE_MODIFIERS.length; i++) {
            const entry = STYLE_MODIFIERS[i];
            const name = entry[0];
            const value = descriptorValue(modifierDescriptors[i], options);
            if (value !== undefined) {
                if (typeof value !== "boolean") {
                    throw new NativeTypeError(name + " option must be a boolean");
                }
                if (value) {
                    listPush(activeModifiers, entry[1]);
                }
            }
        }

        let fgPair = null;
        const fg = descriptorValue(fgDescriptor, options);
        if (fg !== undefined) {
            fgPair = resolveColorSpec(fg, false);
        }
        let bgPair = null;
        const bg = descriptorValue(bgDescriptor, options);
        if (bg !== undefined) {
            bgPair = resolveColorSpec(bg, true);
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

    function fg(color, text) {
        const pair = resolveColorSpec(color, false);
        return applySgr(pair[0], pair[1], text);
    }

    function bg(color, text) {
        const pair = resolveColorSpec(color, true);
        return applySgr(pair[0], pair[1], text);
    }

    function rgb(spec, text) {
        if (spec === null || typeof spec !== "object" || isArray(spec)) {
            throw new NativeTypeError("rgb spec must be an object with r, g, b");
        }
        const r = spec.r;
        const g = spec.g;
        const b = spec.b;
        assertByte(r, "r");
        assertByte(g, "g");
        assertByte(b, "b");
        assertString(text, "text");
        if (text.length === 0) return "";
        return applySgr(CSI + "38;2;" + r + ";" + g + ";" + b + "m", CSI + "39m", text);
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
        assertNonNegInt(count, "count");
        if (count === 0) return "";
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
        for (let i = 0; i < stripped.length; ) {
            const codePoint = codePointAt(stripped, i);
            const width = codePoint > 0xffff ? 2 : 1;
            const code = charCodeAt(stripped, i);
            if (
                code <= 0x1f ||
                (code >= 0x7f && code <= 0x9f) ||
                common.isFormatControl(codePoint)
            ) {
                if (i > start) out += strSlice(stripped, start, i);
                start = i + width;
            }
            i += width;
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

    function hyperlink(text, url, id, options) {
        assertString(text, "text");
        assertString(url, "url");
        let rawLabel = false;
        if (options !== undefined) {
            assertPlainOptions(options, "options");
            const raw = readOption(options, "rawLabel");
            if (raw !== undefined) {
                if (typeof raw !== "boolean") {
                    throw new NativeTypeError("options.rawLabel must be a boolean");
                }
                rawLabel = raw;
            }
        }
        let params = "";
        if (id !== undefined) {
            assertString(id, "id");
            const cleanId = sanitizeOscParamValue(id);
            if (cleanId.length > 0) {
                params = "id=" + cleanId;
            }
        }
        const cleanUrl = sanitizeOscText(url);
        const label = rawLabel ? text : sanitizeOscText(text);
        return OSC + "8;" + params + ";" + cleanUrl + ST + label + OSC + "8;;" + ST;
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

    function stripAnsi(input) {
        assertString(input, "input");
        return commonStrip(input);
    }

    // A positive match can still be an incomplete CSI/intermediate sequence
    // when the scanner yields to a following ESC without a final byte.
    function isYieldedAnsiMatch(input, i, matched, c) {
        const end = i + matched;
        if (end >= input.length) return false;
        const last = charCodeAt(input, end - 1);
        if (last === 0x18 || last === 0x1a) return false;
        if (c === 0x9b || (c === 0x1b && charCodeAt(input, i + 1) === 0x5b)) {
            if (c === 0x1b && matched === 2) return true;
            return last < 0x40 || last > 0x7e;
        }
        if (
            c === 0x1b &&
            charCodeAt(input, i + 1) >= 0x20 &&
            charCodeAt(input, i + 1) <= 0x2f
        ) {
            return last < 0x30 || last > 0x7e;
        }
        return false;
    }

    // Removes aborted control-string prefixes (negative-length scanOsc/scanDcs
    // results) and unmatched/incomplete escape introducers in a single O(N)
    // forward pass. Complete sequences stay in the retained chunks; dropping
    // an aborted prefix can therefore never splice a preceding unmatched ESC
    // into a newly formed control sequence. Returns the original string
    // unchanged when nothing was dropped so callers keep a true fast path.
    function dropAbortedControlStrings(input) {
        const scanState = newAnsiScanState();
        let out = "";
        let chunkStart = 0;
        let changed = false;
        for (let i = 0; i < input.length; ) {
            const c = charCodeAt(input, i);
            if (!isAnsiOpenerCode(c)) {
                i++;
                continue;
            }
            const matched = matchAnsiAt(input, i, scanState);
            if (matched > 0 && !isYieldedAnsiMatch(input, i, matched, c)) {
                i += matched;
                continue;
            }
            if (i > chunkStart) out += strSlice(input, chunkStart, i);
            changed = true;
            if (matched < 0) {
                i += -matched;
            } else {
                // Bare/unmatched ESC, incomplete introducer, or a CSI cut off
                // by a following ESC: drop only the introducer and keep any
                // following bytes as literal text.
                i += unterminatedDropLength(input, i, c);
            }
            chunkStart = i;
        }
        if (!changed) return input;
        if (chunkStart < input.length) out += strSlice(input, chunkStart, input.length);
        return out;
    }

    function visibleWidth(input) {
        assertString(input, "input");
        const plain = stripAnsi(input);
        let width = 0;
        for (let i = 0; i < plain.length; ) {
            const cluster = nextCluster(plain, i);
            width += cluster.width;
            i = cluster.end;
        }
        return width;
    }

    const OSC8_CLOSE = OSC + "8;;" + ST;
    const MAX_WRAP_OUTPUT_CHARS = 4 * 1024 * 1024;

    function sliceByVisibleWidth(str, maxWidth) {
        let out = "";
        let width = 0;
        let sawSgr = false;
        const active = newSgrState();
        const scanState = newAnsiScanState();
        const pendingScanState = newAnsiScanState();
        let pendingAnsi = "";
        const osc8 = newOsc8State();
        for (let i = 0; i < str.length; ) {
            const c = charCodeAt(str, i);
            if (isAnsiOpenerCode(c)) {
                const matched = matchAnsiAt(str, i, scanState);
                if (matched !== 0) {
                    if (matched < 0) {
                        // Drop an aborted control-string prefix so a later
                        // terminator can never complete it in the output.
                        i += -matched;
                        continue;
                    }
                    const seqLen = matched;
                    const seq = strSlice(str, i, i + seqLen);
                    pendingAnsi += seq;
                    i += seqLen;
                    continue;
                }
                i += unterminatedDropLength(str, i, c);
                continue;
            }
            const cluster = nextCluster(str, i);
            if (maxWidth === 0 || width + cluster.width > maxWidth) {
                break;
            }
            if (pendingAnsi.length > 0) {
                out += pendingAnsi;
                for (let p = 0; p < pendingAnsi.length; ) {
                    const pc = charCodeAt(pendingAnsi, p);
                    if (isAnsiOpenerCode(pc)) {
                        const pm = matchAnsiAt(pendingAnsi, p, pendingScanState);
                        if (pm > 0) {
                            const pseq = strSlice(pendingAnsi, p, p + pm);
                            if (isSgrSequence(pseq)) {
                                sawSgr = true;
                                updateSgrState(active, pseq);
                            }
                            updateOsc8State(osc8, pseq);
                            p += pm;
                            continue;
                        }
                        p += unterminatedDropLength(pendingAnsi, p, pc);
                        continue;
                    }
                    p++;
                }
                pendingAnsi = "";
            }
            out += strSlice(str, i, cluster.end);
            width += cluster.width;
            i = cluster.end;
        }
        return {
            text: out,
            activeCount: hasActiveSgr(active) ? 1 : 0,
            sawSgr,
            osc8Open: osc8.open,
        };
    }

    function truncate(input, maxWidth, options) {
        assertString(input, "input");
        assertNonNegInt(maxWidth, "maxWidth");

        let ellipsis = "…";
        if (options !== undefined) {
            assertPlainOptions(options, "options");
            const rawEllipsis = readOption(options, "ellipsis");
            if (rawEllipsis !== undefined) {
                assertString(rawEllipsis, "options.ellipsis");
                ellipsis = rawEllipsis;
            }
        }

        if (visibleWidth(input) <= maxWidth) {
            return dropAbortedControlStrings(input);
        }

        const ellipsisWidth = visibleWidth(ellipsis);
        if (maxWidth <= ellipsisWidth) {
            // Degenerate slot: clip the input instead of discarding it for an
            // ellipsis that cannot fit.
            const sliced = sliceByVisibleWidth(input, maxWidth);
            let result = sliced.text;
            if (sliced.osc8Open) result += OSC8_CLOSE;
            if (sliced.activeCount > 0) result += RESET;
            return result;
        }

        const targetWidth = maxWidth - ellipsisWidth;
        const prefix = sliceByVisibleWidth(input, targetWidth);
        let result = prefix.text;
        if (prefix.osc8Open) result += OSC8_CLOSE;
        result += ellipsis;
        if (prefix.activeCount > 0) {
            result += RESET;
        }
        return result;
    }

    const WRAP_OUTPUT_CHUNK_CHARS = 64 * 1024;

    function wrap(input, maxWidth, options) {
        assertString(input, "input");
        assertPosInt(maxWidth, "maxWidth");

        let hard = true;
        if (options !== undefined) {
            assertPlainOptions(options, "options");
            const rawHard = readOption(options, "hard");
            if (rawHard !== undefined) {
                if (typeof rawHard !== "boolean") {
                    throw new NativeTypeError("options.hard must be a boolean");
                }
                hard = rawHard;
            }
        }

        // Reject inputs that can never fit the output budget before parsing
        // tokens or control strings.
        if (input.length > MAX_WRAP_OUTPUT_CHARS) {
            throw new NativeRangeError("wrapped output exceeds the maximum length");
        }

        const activeSgr = newSgrState();
        const activeOsc8 = newOsc8State();
        let totalChars = 0;
        let lineCount = 0;
        let output = "";
        let outputChunk = "";
        let curLine = "";
        let curWidth = 0;

        function reserveChars(count) {
            if (count <= 0) return;
            if (totalChars > MAX_WRAP_OUTPUT_CHARS - count) {
                throw new NativeRangeError("wrapped output exceeds the maximum length");
            }
            totalChars += count;
        }

        function reopenText() {
            return (
                sgrStateString(activeSgr) +
                (activeOsc8.opener !== null ? activeOsc8.opener : "")
            );
        }

        function appendLine(piece) {
            if (piece.length === 0) return;
            reserveChars(piece.length);
            curLine += piece;
        }

        function sealLine() {
            if (lineCount > 0) {
                reserveChars(1);
                outputChunk += "\n";
            }
            outputChunk += curLine;
            if (outputChunk.length >= WRAP_OUTPUT_CHUNK_CHARS) {
                output += outputChunk;
                outputChunk = "";
            }
            lineCount++;
            curWidth = 0;
        }

        function endLine() {
            if (activeOsc8.open) {
                appendLine(OSC8_CLOSE);
                // An opener too long to replay is closed once at the break
                // and not carried onto later lines.
                if (activeOsc8.opener === null) activeOsc8.open = false;
            }
            if (hasActiveSgr(activeSgr)) appendLine(RESET);
            sealLine();
            curLine = "";
            curWidth = 0;
        }

        function closeLine() {
            endLine();
            appendLine(reopenText());
        }

        // Streaming paragraph processor: only the current whitespace run and
        // the current word's pieces are retained, so separator-heavy
        // paragraphs need O(1) working set beyond the chunked output string.
        let mode = 0; // 0 idle, 1 space run, 2 word
        let paragraphStarted = false;
        let paragraphTokenCount = 0;
        let pendingSpace = false;
        let spaceRaw = "";
        let spaceWidth = 0;
        let spaceAnsi = newList();
        let wordKinds = newList();
        let wordValues = newList();
        let wordWidths = newList();
        let wordPieceCount = 0;
        let wordWidth = 0;

        function ensureParagraph() {
            if (!paragraphStarted) {
                appendLine(reopenText());
                paragraphStarted = true;
            }
        }

        function addWordPiece(kind, pieceValue, pieceWidth) {
            const index = wordPieceCount;
            wordKinds[index] = kind;
            wordValues[index] = pieceValue;
            wordWidths[index] = pieceWidth;
            wordPieceCount = index + 1;
            wordWidth += pieceWidth;
        }

        function startWord(pieceValue, pieceWidth) {
            wordPieceCount = 0;
            wordWidth = 0;
            addWordPiece(0, pieceValue, pieceWidth);
        }

        function applySpaceAnsi() {
            for (let a = 0; a < spaceAnsi.length; a++) {
                updateSgrState(activeSgr, spaceAnsi[a]);
                updateOsc8State(activeOsc8, spaceAnsi[a]);
            }
        }

        function processSpaceRun(raw, runWidth, hasNext, nextWordWidth) {
            if (curWidth === 0) {
                if (runWidth <= maxWidth) {
                    appendLine(raw);
                    curWidth += runWidth;
                    applySpaceAnsi();
                } else {
                    for (let a = 0; a < spaceAnsi.length; a++) {
                        appendLine(spaceAnsi[a]);
                        updateSgrState(activeSgr, spaceAnsi[a]);
                        updateOsc8State(activeOsc8, spaceAnsi[a]);
                    }
                }
            } else if (
                hasNext &&
                curWidth + runWidth + nextWordWidth <= maxWidth
            ) {
                appendLine(raw);
                curWidth += runWidth;
                applySpaceAnsi();
            } else if (!hasNext) {
                if (curWidth + runWidth <= maxWidth) {
                    appendLine(raw);
                    curWidth += runWidth;
                    applySpaceAnsi();
                } else {
                    for (let a = 0; a < spaceAnsi.length; a++) {
                        appendLine(spaceAnsi[a]);
                        updateSgrState(activeSgr, spaceAnsi[a]);
                        updateOsc8State(activeOsc8, spaceAnsi[a]);
                    }
                }
            } else {
                endLine();
                applySpaceAnsi();
                appendLine(reopenText());
            }
        }

        function processWordRun() {
            if (curWidth > 0 && curWidth + wordWidth > maxWidth) {
                closeLine();
            }
            if (!hard || wordWidth <= maxWidth) {
                for (let w = 0; w < wordPieceCount; w++) {
                    const value = wordValues[w];
                    appendLine(value);
                    curWidth += wordWidths[w];
                    if (wordKinds[w] === 1) {
                        updateSgrState(activeSgr, value);
                        updateOsc8State(activeOsc8, value);
                    }
                }
                return;
            }
            for (let w = 0; w < wordPieceCount; w++) {
                const value = wordValues[w];
                if (wordKinds[w] === 1) {
                    appendLine(value);
                    updateSgrState(activeSgr, value);
                    updateOsc8State(activeOsc8, value);
                    continue;
                }
                const text = value;
                let offset = 0;
                while (offset < text.length) {
                    const cluster = nextCluster(text, offset);
                    if (curWidth > 0 && curWidth + cluster.width > maxWidth) {
                        closeLine();
                    }
                    appendLine(strSlice(text, offset, cluster.end));
                    curWidth += cluster.width;
                    offset = cluster.end;
                }
            }
        }

        function finishWord() {
            if (pendingSpace) {
                processSpaceRun(spaceRaw, spaceWidth, true, wordWidth);
                pendingSpace = false;
                spaceRaw = "";
                spaceWidth = 0;
                spaceAnsi = newList();
            }
            processWordRun();
            wordKinds = newList();
            wordValues = newList();
            wordWidths = newList();
            wordPieceCount = 0;
            wordWidth = 0;
            mode = 0;
        }

        function startSpaceRun(pieceValue, pieceWidth) {
            spaceRaw = pieceValue;
            spaceWidth = pieceWidth;
            spaceAnsi = newList();
            mode = 1;
        }

        function finishTrailingSpace() {
            processSpaceRun(spaceRaw, spaceWidth, false, 0);
            spaceRaw = "";
            spaceWidth = 0;
            spaceAnsi = newList();
            mode = 0;
        }

        function feedAnsi(value) {
            paragraphTokenCount++;
            ensureParagraph();
            if (mode === 0) {
                appendLine(value);
                updateSgrState(activeSgr, value);
                updateOsc8State(activeOsc8, value);
            } else if (mode === 1) {
                spaceRaw += value;
                listPush(spaceAnsi, value);
            } else {
                addWordPiece(1, value, 0);
            }
        }

        function feedSpace(value, width) {
            paragraphTokenCount++;
            ensureParagraph();
            if (mode === 2) {
                finishWord();
                startSpaceRun(value, width);
            } else if (mode === 1) {
                spaceRaw += value;
                spaceWidth += width;
            } else {
                startSpaceRun(value, width);
            }
        }

        function feedText(value, width) {
            paragraphTokenCount++;
            ensureParagraph();
            if (mode === 2) {
                addWordPiece(0, value, width);
            } else if (mode === 1) {
                pendingSpace = true;
                mode = 2;
                startWord(value, width);
            } else {
                pendingSpace = false;
                mode = 2;
                startWord(value, width);
            }
        }

        function flushParagraph() {
            ensureParagraph();
            if (mode === 2) {
                finishWord();
            } else if (mode === 1) {
                finishTrailingSpace();
            }
            endLine();
            paragraphStarted = false;
            paragraphTokenCount = 0;
            pendingSpace = false;
            mode = 0;
            wordKinds = newList();
            wordValues = newList();
            wordWidths = newList();
            wordPieceCount = 0;
            wordWidth = 0;
            spaceRaw = "";
            spaceWidth = 0;
            spaceAnsi = newList();
        }

        const scanState = newAnsiScanState();
        const length = input.length;
        let i = 0;
        while (i < length) {
            const c = charCodeAt(input, i);
            if (isAnsiOpenerCode(c)) {
                const matched = matchAnsiAt(input, i, scanState);
                if (matched !== 0) {
                    if (matched < 0) {
                        // Drop aborted control-string prefixes entirely.
                        i += -matched;
                        continue;
                    }
                    const seqLen = matched;
                    feedAnsi(strSlice(input, i, i + seqLen));
                    i += seqLen;
                    continue;
                }
                i += unterminatedDropLength(input, i, c);
                continue;
            }
            if (c === 0x0a) {
                if (
                    paragraphTokenCount === 0 &&
                    !hasActiveSgr(activeSgr) &&
                    !activeOsc8.open &&
                    curLine.length === 0
                ) {
                    let run = 0;
                    while (i < length && charCodeAt(input, i) === 0x0a) {
                        i++;
                        run++;
                    }
                    const newlines = lineCount === 0 ? run - 1 : run;
                    lineCount += run;
                    if (newlines > 0) {
                        reserveChars(newlines);
                        let remainingNewlines = newlines;
                        while (remainingNewlines > 0) {
                            const take =
                                remainingNewlines > WRAP_OUTPUT_CHUNK_CHARS
                                    ? WRAP_OUTPUT_CHUNK_CHARS
                                    : remainingNewlines;
                            outputChunk += strRepeat("\n", take);
                            remainingNewlines -= take;
                            if (outputChunk.length >= WRAP_OUTPUT_CHUNK_CHARS) {
                                output += outputChunk;
                                outputChunk = "";
                            }
                        }
                    }
                    continue;
                }
                i++;
                flushParagraph();
                continue;
            }
            if (c === 0x20 || c === 0x09) {
                const start = i;
                let width = 0;
                while (i < length) {
                    const sc = charCodeAt(input, i);
                    if (sc !== 0x20 && sc !== 0x09) break;
                    width += codePointWidth(sc);
                    i++;
                }
                feedSpace(strSlice(input, start, i), width);
                continue;
            }
            const start = i;
            let width = 0;
            while (i < length) {
                const tc = charCodeAt(input, i);
                if (tc === 0x0a || tc === 0x20 || tc === 0x09 || isAnsiOpenerCode(tc)) break;
                const cluster = nextCluster(input, i);
                width += cluster.width;
                i = cluster.end;
            }
            if (i === start) {
                // Unterminated introducer byte not handled above (defensive).
                i++;
                continue;
            }
            feedText(strSlice(input, start, i), width);
        }
        flushParagraph();
        output += outputChunk;
        return output;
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
    mod.setColorLevel = freeze(setColorLevel);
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
    mod.fg = freeze(fg);
    mod.bg = freeze(bg);
    mod.rgb = freeze(rgb);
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
