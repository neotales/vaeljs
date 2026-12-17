import test from "vael:test";
import assert from "vael:assert";
import * as ansi from "vael:ansi";
import {
    BEL,
    CSI,
    ColorLevel,
    CursorShape,
    ESC,
    OSC,
    RESET,
    ST,
    beep,
    bgBlack,
    bgBlue,
    bgBrightBlack,
    bgBrightBlue,
    bgBrightCyan,
    bgBrightGreen,
    bgBrightMagenta,
    bgBrightRed,
    bgBrightWhite,
    bgBrightYellow,
    bgCyan,
    bgGreen,
    bgHex,
    bgMagenta,
    bgRed,
    bgRgb24,
    bgRgb256,
    bgWhite,
    bgYellow,
    black,
    blink,
    blue,
    bold,
    brightBlack,
    brightBlue,
    brightCyan,
    brightGreen,
    brightMagenta,
    brightRed,
    brightWhite,
    brightYellow,
    clearScreen,
    cursorBack,
    cursorDown,
    cursorForward,
    cursorHide,
    cursorHome,
    cursorHorizontalAbsolute,
    cursorMove,
    cursorNextLine,
    cursorPrevLine,
    cursorRestore,
    cursorSave,
    cursorShape,
    cursorShow,
    cursorTo,
    cursorUp,
    cyan,
    detectColorLevel,
    dim,
    disableLineWrap,
    enableLineWrap,
    enterAltScreen,
    eraseLine,
    eraseLineToEnd,
    eraseLineToStart,
    eraseLines,
    eraseScreen,
    eraseScreenToEnd,
    eraseScreenToStart,
    eraseScrollback,
    exitAltScreen,
    gray,
    green,
    hex,
    hidden,
    hyperlink,
    inverse,
    isColorEnabled,
    italic,
    magenta,
    overline,
    red,
    reset,
    rgb24,
    rgb256,
    scrollDown,
    scrollUp,
    setTitle,
    strikethrough,
    stripAnsi,
    style,
    syncOutput,
    syncOutputEnd,
    syncOutputStart,
    truncate,
    underline,
    visibleWidth,
    white,
    wrap,
    yellow,
} from "vael:ansi";

const EXPECTED_EXPORTS = [
    "BEL",
    "CSI",
    "ColorLevel",
    "CursorShape",
    "ESC",
    "OSC",
    "RESET",
    "ST",
    "beep",
    "bg",
    "bgBlack",
    "bgBlue",
    "bgBrightBlack",
    "bgBrightBlue",
    "bgBrightCyan",
    "bgBrightGreen",
    "bgBrightMagenta",
    "bgBrightRed",
    "bgBrightWhite",
    "bgBrightYellow",
    "bgCyan",
    "bgGreen",
    "bgHex",
    "bgMagenta",
    "bgRed",
    "bgRgb24",
    "bgRgb256",
    "bgWhite",
    "bgYellow",
    "black",
    "blink",
    "blue",
    "bold",
    "brightBlack",
    "brightBlue",
    "brightCyan",
    "brightGreen",
    "brightMagenta",
    "brightRed",
    "brightWhite",
    "brightYellow",
    "clearScreen",
    "cursorBack",
    "cursorDown",
    "cursorForward",
    "cursorHide",
    "cursorHome",
    "cursorHorizontalAbsolute",
    "cursorMove",
    "cursorNextLine",
    "cursorPrevLine",
    "cursorRestore",
    "cursorSave",
    "cursorShape",
    "cursorShow",
    "cursorTo",
    "cursorUp",
    "cyan",
    "detectColorLevel",
    "dim",
    "disableLineWrap",
    "enableLineWrap",
    "enterAltScreen",
    "eraseLine",
    "eraseLineToEnd",
    "eraseLineToStart",
    "eraseLines",
    "eraseScreen",
    "eraseScreenToEnd",
    "eraseScreenToStart",
    "eraseScrollback",
    "exitAltScreen",
    "fg",
    "gray",
    "green",
    "hex",
    "hidden",
    "hyperlink",
    "inverse",
    "isColorEnabled",
    "italic",
    "magenta",
    "overline",
    "red",
    "reset",
    "rgb",
    "rgb24",
    "rgb256",
    "scrollDown",
    "scrollUp",
    "setColorLevel",
    "setTitle",
    "strikethrough",
    "stripAnsi",
    "style",
    "syncOutput",
    "syncOutputEnd",
    "syncOutputStart",
    "truncate",
    "underline",
    "visibleWidth",
    "white",
    "wrap",
    "yellow",
];

test("vael:ansi registry, module namespace, and frozen exports match contract", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:ansi"), "vael:ansi missing from Vael.getBuiltInModulesList()");
    assert.ok(!list.includes("ansi"), "bare ansi specifier must not be listed");

    const reg = Vael.getBuiltInModule("vael:ansi");
    const dyn = await import("vael:ansi");

    assert.ok(reg !== undefined && typeof reg === "object");
    assert.strictEquals(Vael.getBuiltInModule("vael:ansi"), reg);
    assert.strictEquals(Vael.getBuiltInModule("ansi"), undefined);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(ansi), false);
    assert.ok(ansi !== reg, "module namespace must be distinct from registry");
    assert.strictEquals(dyn, ansi);
    assert.ok(!("default" in ansi), "vael:ansi must not have a default export");
    assert.ok(!("default" in reg), "registry vael:ansi must not have a default export");

    assert.equals(Object.keys(ansi).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    for (const name of EXPECTED_EXPORTS) {
        assert.strictEquals(ansi[name], reg[name], `${name} mismatch between ESM and registry`);
        assert.strictEquals(dyn[name], reg[name], `${name} mismatch in dynamic import`);
    }

    assert.throws(() => {
        ansi.bold = () => "hijacked";
    }, TypeError);
    assert.throws(() => {
        reg.bold = () => "hijacked";
    }, TypeError);
});

test("vael:ansi constants and enum objects have exact values and are frozen", () => {
    assert.strictEquals(ESC, "\x1b");
    assert.strictEquals(CSI, "\x1b[");
    assert.strictEquals(OSC, "\x1b]");
    assert.strictEquals(ST, "\x1b\\");
    assert.strictEquals(BEL, "\x07");
    assert.strictEquals(RESET, "\x1b[0m");

    assert.strictEquals(Object.isFrozen(ColorLevel), true);
    assert.strictEquals(Object.getPrototypeOf(ColorLevel), null);
    assert.equals({ ...ColorLevel }, {
        NONE: 0,
        BASIC: 1,
        ANSI256: 2,
        TRUECOLOR: 3,
    });

    assert.strictEquals(Object.isFrozen(CursorShape), true);
    assert.strictEquals(Object.getPrototypeOf(CursorShape), null);
    assert.equals({ ...CursorShape }, {
        DEFAULT: 0,
        BLOCK_BLINK: 1,
        BLOCK: 2,
        UNDERLINE_BLINK: 3,
        UNDERLINE: 4,
        BAR_BLINK: 5,
        BAR: 6,
    });
});

test("SGR text styles and nested style restoration", () => {
    assert.strictEquals(bold("hi"), "\x1b[1mhi\x1b[22m");
    assert.strictEquals(dim("hi"), "\x1b[2mhi\x1b[22m");
    assert.strictEquals(italic("hi"), "\x1b[3mhi\x1b[23m");
    assert.strictEquals(underline("hi"), "\x1b[4mhi\x1b[24m");
    assert.strictEquals(blink("hi"), "\x1b[5mhi\x1b[25m");
    assert.strictEquals(inverse("hi"), "\x1b[7mhi\x1b[27m");
    assert.strictEquals(hidden("hi"), "\x1b[8mhi\x1b[28m");
    assert.strictEquals(strikethrough("hi"), "\x1b[9mhi\x1b[29m");
    assert.strictEquals(overline("hi"), "\x1b[53mhi\x1b[55m");
    assert.strictEquals(reset("hi"), "\x1b[0mhi\x1b[0m");

    const nestedBold = bold("a " + bold("b") + " c");
    assert.strictEquals(stripAnsi(nestedBold), "a b c");
    assert.ok(nestedBold.startsWith("\x1b[1ma "));
    assert.ok(nestedBold.endsWith("\x1b[22m"));
    assert.ok(
        nestedBold.slice(nestedBold.indexOf("b")).includes("\x1b[1m"),
        `expected bold to resume after inner reset: ${JSON.stringify(nestedBold)}`,
    );

    const nestedColors = red("a " + blue("b") + " c");
    assert.strictEquals(stripAnsi(nestedColors), "a b c");
    assert.ok(nestedColors.startsWith("\x1b[31ma "));
    assert.ok(nestedColors.includes("\x1b[34mb"));
    assert.ok(nestedColors.endsWith("\x1b[39m"));
    assert.ok(
        nestedColors.slice(nestedColors.indexOf("b")).includes("\x1b[31m"),
        `expected red to resume before " c": ${JSON.stringify(nestedColors)}`,
    );
});

test("16-color foreground and background wrappers", () => {
    const fgCases = [
        [black, 30],
        [red, 31],
        [green, 32],
        [yellow, 33],
        [blue, 34],
        [magenta, 35],
        [cyan, 36],
        [white, 37],
        [gray, 90],
        [brightBlack, 90],
        [brightRed, 91],
        [brightGreen, 92],
        [brightYellow, 93],
        [brightBlue, 94],
        [brightMagenta, 95],
        [brightCyan, 96],
        [brightWhite, 97],
    ];
    for (const [fn, code] of fgCases) {
        assert.strictEquals(fn("x"), `\x1b[${code}mx\x1b[39m`);
    }

    const bgCases = [
        [bgBlack, 40],
        [bgRed, 41],
        [bgGreen, 42],
        [bgYellow, 43],
        [bgBlue, 44],
        [bgMagenta, 45],
        [bgCyan, 46],
        [bgWhite, 47],
        [bgBrightBlack, 100],
        [bgBrightRed, 101],
        [bgBrightGreen, 102],
        [bgBrightYellow, 103],
        [bgBrightBlue, 104],
        [bgBrightMagenta, 105],
        [bgBrightCyan, 106],
        [bgBrightWhite, 107],
    ];
    for (const [fn, code] of bgCases) {
        assert.strictEquals(fn("x"), `\x1b[${code}mx\x1b[49m`);
    }
});

test("extended colors (rgb256, rgb24, hex), style builder, and validation", () => {
    assert.strictEquals(rgb256(196, "hi"), "\x1b[38;5;196mhi\x1b[39m");
    assert.strictEquals(bgRgb256(21, "hi"), "\x1b[48;5;21mhi\x1b[49m");
    assert.strictEquals(rgb24(255, 0, 170, "hi"), "\x1b[38;2;255;0;170mhi\x1b[39m");
    assert.strictEquals(bgRgb24(17, 34, 51, "hi"), "\x1b[48;2;17;34;51mhi\x1b[49m");
    assert.strictEquals(hex("#f0a", "hi"), "\x1b[38;2;255;0;170mhi\x1b[39m");
    assert.strictEquals(bgHex("#112233", "hi"), "\x1b[48;2;17;34;51mhi\x1b[49m");

    const styled = style("ok", {
        bold: true,
        underline: true,
        fg: "red",
        bg: [10, 20, 30],
    });
    assert.strictEquals(stripAnsi(styled), "ok");
    assert.ok(styled.includes("1"));
    assert.ok(styled.includes("4"));
    assert.ok(styled.includes("31"));
    assert.ok(styled.includes("48;2;10;20;30"));

    const styledHexAnd256 = style("x", { fg: "#ff8800", bg: 235 });
    assert.strictEquals(stripAnsi(styledHexAnd256), "x");
    assert.ok(styledHexAnd256.includes("38;2;255;136;0"));
    assert.ok(styledHexAnd256.includes("48;5;235"));
    assert.strictEquals(style("plain", {}), "plain");

    // Range & type validation
    for (const badCode of [-1, 256, 1.5, NaN, Infinity]) {
        assert.throws(() => rgb256(badCode, "x"), RangeError);
        assert.throws(() => bgRgb256(badCode, "x"), RangeError);
    }
    assert.throws(() => rgb256("1", "x"), TypeError);
    assert.throws(() => rgb256(1, 123), TypeError);

    assert.throws(() => rgb24(-1, 0, 0, "x"), RangeError);
    assert.throws(() => rgb24(0, 256, 0, "x"), RangeError);
    assert.throws(() => rgb24(0, 0, 1.5, "x"), RangeError);
    assert.throws(() => bgRgb24(0, 0, 300, "x"), RangeError);
    assert.throws(() => rgb24("0", 0, 0, "x"), TypeError);

    for (const badHex of ["", "not-hex", "#12", "#12345", "#gggggg"]) {
        assert.throws(() => hex(badHex, "x"), RangeError);
        assert.throws(() => bgHex(badHex, "x"), RangeError);
    }
    assert.throws(() => hex(123, "x"), TypeError);
    assert.throws(() => bold(123), TypeError);
    assert.throws(() => style(123, {}), TypeError);
    assert.throws(() => style("x", null), TypeError);
});

test("cursor movement, erase/clear, scroll, alt-screen, line-wrap, title, hyperlink, syncOutput, beep", () => {
    assert.ok(/^\x1b\[1?A$/.test(cursorUp()));
    assert.strictEquals(cursorUp(3), "\x1b[3A");
    assert.strictEquals(cursorDown(2), "\x1b[2B");
    assert.strictEquals(cursorForward(4), "\x1b[4C");
    assert.strictEquals(cursorBack(5), "\x1b[5D");
    assert.strictEquals(cursorNextLine(2), "\x1b[2E");
    assert.strictEquals(cursorPrevLine(2), "\x1b[2F");
    assert.ok(/^\x1b\[1?G$/.test(cursorHorizontalAbsolute()));
    assert.strictEquals(cursorHorizontalAbsolute(10), "\x1b[10G");

    assert.strictEquals(cursorTo(5), "\x1b[5G");
    assert.strictEquals(cursorTo(5, 10), "\x1b[10;5H");
    assert.strictEquals(cursorMove(0, 0), "");
    const movedRightUp = cursorMove(3, -2);
    assert.ok(movedRightUp.includes("\x1b[3C") && movedRightUp.includes("\x1b[2A"));
    const movedLeftDown = cursorMove(-4, 5);
    assert.ok(movedLeftDown.includes("\x1b[4D") && movedLeftDown.includes("\x1b[5B"));

    assert.ok(/^\x1b\[(1;1)?H$/.test(cursorHome()));
    assert.ok(cursorSave() === "\x1b7" || cursorSave() === "\x1b[s");
    assert.ok(cursorRestore() === "\x1b8" || cursorRestore() === "\x1b[u");
    assert.strictEquals(cursorHide(), "\x1b[?25l");
    assert.strictEquals(cursorShow(), "\x1b[?25h");
    assert.strictEquals(cursorShape(), "\x1b[0 q");
    assert.strictEquals(cursorShape(CursorShape.BAR), "\x1b[6 q");
    assert.throws(() => cursorShape(7), RangeError);
    assert.throws(() => cursorShape(-1), RangeError);

    assert.strictEquals(eraseScreen(), "\x1b[2J");
    assert.ok(/^\x1b\[0?J$/.test(eraseScreenToEnd()));
    assert.strictEquals(eraseScreenToStart(), "\x1b[1J");
    assert.strictEquals(eraseScrollback(), "\x1b[3J");
    const cleared = clearScreen();
    assert.ok(cleared.includes("\x1b[2J") && cleared.includes("\x1b[H"));

    assert.strictEquals(eraseLine(), "\x1b[2K");
    assert.ok(/^\x1b\[0?K$/.test(eraseLineToEnd()));
    assert.strictEquals(eraseLineToStart(), "\x1b[1K");
    assert.strictEquals(eraseLines(0), "");
    const erased3 = eraseLines(3);
    assert.ok(erased3.includes("\x1b[2K"));
    assert.ok(erased3.includes("\x1b[1A"));
    assert.ok(erased3.endsWith("\x1b[1G") || erased3.endsWith("\x1b[G"));

    assert.strictEquals(scrollUp(2), "\x1b[2S");
    assert.strictEquals(scrollDown(3), "\x1b[3T");
    assert.strictEquals(enterAltScreen(), "\x1b[?1049h");
    assert.strictEquals(exitAltScreen(), "\x1b[?1049l");
    assert.strictEquals(enableLineWrap(), "\x1b[?7h");
    assert.strictEquals(disableLineWrap(), "\x1b[?7l");

    // setTitle strips embedded control characters
    const titleSeq = setTitle("My App");
    assert.ok(titleSeq.startsWith("\x1b]0;") || titleSeq.startsWith("\x1b]2;"));
    assert.ok(titleSeq.includes("My App"));
    assert.ok(titleSeq.endsWith("\x07") || titleSeq.endsWith("\x1b\\"));
    const dirtyTitle = setTitle("Safe\x07\x1b[31m\n\rTitle");
    assert.ok(!dirtyTitle.slice(4, -1).includes("\x07"));
    assert.ok(!dirtyTitle.slice(4, -1).includes("\x1b"));
    assert.ok(!dirtyTitle.slice(4, -1).includes("\n"));
    assert.ok(!dirtyTitle.includes("[31m"));
    assert.strictEquals(dirtyTitle, "\x1b]0;SafeTitle\x07");

    // hyperlink (OSC 8) strips embedded control characters from url and id
    const link = hyperlink("VaelJS", "https://vaeljs.com");
    assert.ok(link.includes("\x1b]8;;https://vaeljs.com"));
    assert.ok(link.includes("VaelJS"));
    assert.ok(link.endsWith("\x1b]8;;\x07") || link.endsWith("\x1b]8;;\x1b\\"));
    const linkWithId = hyperlink("Docs", "https://vaeljs.com", "grp-1");
    assert.ok(linkWithId.includes("id=grp-1"));
    const dirtyLink = hyperlink("Click", "https://example.com/\x07\x1b[31m\npath", "bad\x1b\x07id");
    assert.ok(!dirtyLink.includes("[31m"));
    assert.ok(!dirtyLink.includes("\n"));
    assert.ok(dirtyLink.includes("id=badid"));
    assert.ok(dirtyLink.includes("https://example.com/path"));

    assert.strictEquals(syncOutputStart(), "\x1b[?2026h");
    assert.strictEquals(syncOutputEnd(), "\x1b[?2026l");
    assert.strictEquals(syncOutput("frame"), "\x1b[?2026hframe\x1b[?2026l");
    assert.strictEquals(beep(), "\x07");
});

test("stripAnsi, visibleWidth, truncate, wrap, detectColorLevel, and isColorEnabled", () => {
    assert.strictEquals(stripAnsi(""), "");
    assert.strictEquals(stripAnsi("plain text"), "plain text");
    assert.strictEquals(stripAnsi(bold(red("hello")) + " " + bgBlue("world")), "hello world");
    assert.strictEquals(stripAnsi("\x1b]0;my title\x07after"), "after");
    assert.strictEquals(
        stripAnsi("\x1b]8;;https://vaeljs.com\x1b\\docs\x1b]8;;\x1b\\"),
        "docs",
    );

    assert.strictEquals(visibleWidth(""), 0);
    assert.strictEquals(visibleWidth("hello"), 5);
    assert.strictEquals(visibleWidth(bold(green("hello"))), 5);
    assert.strictEquals(visibleWidth("e\u0301"), 1);
    assert.strictEquals(visibleWidth("日本語"), 6);
    assert.strictEquals(visibleWidth(cyan("日本")), 4);
    assert.strictEquals(visibleWidth("🚀"), 2);

    assert.strictEquals(truncate("hello", 10), "hello");
    assert.strictEquals(truncate("hello", 0), "");
    const truncCustom = truncate("hello world", 7, { ellipsis: ".." });
    assert.strictEquals(truncCustom, "hello..");
    assert.ok(visibleWidth(truncCustom) <= 7);

    const truncStyled = truncate(red("hello world"), 8, { ellipsis: "..." });
    assert.strictEquals(stripAnsi(truncStyled), "hello...");
    assert.ok(visibleWidth(truncStyled) <= 8);
    assert.ok(truncStyled.includes("\x1b[31m"));
    assert.ok(truncStyled.includes("\x1b[39m") || truncStyled.includes("\x1b[0m"));

    const wrapped = wrap(red("hello world"), 6);
    const wrappedLines = wrapped.split("\n");
    assert.strictEquals(wrappedLines.length, 2);
    assert.strictEquals(stripAnsi(wrappedLines[0]), "hello");
    assert.strictEquals(stripAnsi(wrappedLines[1]), "world");
    assert.ok(wrappedLines[0].includes("\x1b[31m"));
    assert.ok(wrappedLines[1].includes("\x1b[31m"));

    const hardWrapped = wrap("abcdefghij", 4, { hard: true });
    assert.equals(hardWrapped.split("\n"), ["abcd", "efgh", "ij"]);

    const level = detectColorLevel();
    assert.ok(
        level === 0 || level === 1 || level === 2 || level === 3,
        `unexpected detectColorLevel() = ${level}`,
    );
    const enabled = isColorEnabled();
    assert.strictEquals(typeof enabled, "boolean");
    assert.strictEquals(enabled, level > 0);
});

test("security & edge-case regressions: TOCTOU getters, sparse arrays, wrap SGR, truncate boundary, hyperlink ;, tab width", () => {
    // 1. TOCTOU getter on RGB tuple in style() must be read once (not mutated between assertByte and formatting)
    let calls = 0;
    const toctouTuple = [10, 20, 30];
    Object.defineProperty(toctouTuple, 0, {
        get() {
            calls++;
            return calls === 1 ? 10 : "10;999;injected";
        },
        enumerable: true,
        configurable: true,
    });
    const toctouStyled = style("ok", { fg: toctouTuple });
    assert.strictEquals(calls, 1);
    assert.ok(!toctouStyled.includes("injected"));

    // 2. TOCTOU getter on options.fg / options.bg / options.ellipsis / options.hard
    let fgCalls = 0;
    const fgOpts = {};
    Object.defineProperty(fgOpts, "fg", {
        get() {
            fgCalls++;
            return fgCalls === 1 ? "red" : "blue";
        },
        enumerable: true,
    });
    assert.strictEquals(style("x", fgOpts), "\x1b[31mx\x1b[39m");
    assert.strictEquals(fgCalls, 1);

    let ellCalls = 0;
    const ellOpts = {};
    Object.defineProperty(ellOpts, "ellipsis", {
        get() {
            ellCalls++;
            return ellCalls === 1 ? ".." : "!!";
        },
        enumerable: true,
    });
    assert.strictEquals(truncate("hello world", 7, ellOpts), "hello..");
    assert.strictEquals(ellCalls, 1);

    // 3. Sparse RGB tuple & Array.prototype pollution defense
    const sparseTuple = [, 20, 30];
    Array.prototype[0] = 10;
    try {
        assert.throws(() => style("x", { fg: sparseTuple }), TypeError);
    } finally {
        delete Array.prototype[0];
    }

    // 4. hyperlink strips ';' and ':' from id so params;URI cannot be split
    const semiLink = hyperlink("Click", "https://example.com", "a;https://evil.com:8080");
    assert.ok(!semiLink.includes("id=a;"));
    assert.ok(semiLink.includes("id=ahttps//evil.com8080;https://example.com"));

    // 5. truncate does not flush ANSI escape placed right at truncation boundary onto ellipsis
    assert.strictEquals(truncate("a\x1b[31mbc", 2), "a…");
    assert.strictEquals(stripAnsi(truncate("\x1b[31mabc", 1)), "a");

    // 6. wrap preserves closing SGR when overflowing leading/trailing whitespace is discarded
    const leadingWrapped = wrap("\x1b[31m   \x1b[39m", 2);
    assert.strictEquals(leadingWrapped, "\x1b[31m\x1b[39m");

    const trailingWrapped = wrap("\x1b[31mhi   \x1b[39m", 3);
    assert.strictEquals(trailingWrapped, "\x1b[31mhi\x1b[39m");

    const unclosedTrailing = wrap("\x1b[31mhi   ", 3);
    assert.strictEquals(unclosedTrailing, "\x1b[31mhi\x1b[0m");

    // 7. tab width is aligned (0) between visibleWidth and wrap
    assert.strictEquals(visibleWidth("\t"), 0);
    assert.strictEquals(wrap("a\tb", 2), "a\tb");
});

test("unterminated OSC and DCS sequences are scanned in linear time", () => {
    for (const unit of ["\x1b]", "\x1bP"]) {
        const payload = unit.repeat(8192); // 16 KiB
        const started = Date.now();
        const stripped = stripAnsi(payload);
        const width = visibleWidth(payload);
        const cut = truncate(payload, 40);
        const wrapped = wrap(payload, 40);
        const elapsed = Date.now() - started;
        assert.strictEquals(stripped.includes("\x1b"), false);
        assert.strictEquals(stripped.length, 0);
        assert.ok(width >= 0);
        assert.strictEquals(typeof cut, "string");
        assert.strictEquals(typeof wrapped, "string");
        assert.ok(elapsed < 1000, `unterminated ANSI scan took ${elapsed}ms`);
    }
});
