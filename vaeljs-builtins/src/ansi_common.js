// Shared ANSI scanner, display-width, grapheme-cluster, SGR-state, and OSC 8
// helpers used by both `vael:ansi` and `vael:fmt`.
//
// `createAnsiCommon` takes bootstrap-captured string intrinsics so neither
// factory re-reads mutable prototype methods. Both installers include this one
// file, so `stripAnsi` and `stripAnsiCode` cannot drift apart.
function createAnsiCommon(charCodeAt, codePointAt, strSlice) {
    "use strict";

    function newScanState() {
        return { oscFrom: -1, dcsFrom: -1 };
    }

    // CAN (0x18) and SUB (0x1a) abort any control sequence in progress.
    function isCancelCode(code) {
        return code === 0x18 || code === 0x1a;
    }

    // Positive return: a genuine terminator was found and the value is the
    // complete sequence length. Negative return: the sequence was aborted by
    // CAN/SUB or a new ESC; the absolute value is the bytes to consume, and the
    // sequence MUST NOT update OSC/DCS state. Zero: cut off at EOF.
    function scanOsc(str, idx, from, scanState) {
        const len = str.length;
        if (scanState !== undefined && scanState.oscFrom !== -1 && idx >= scanState.oscFrom) {
            return 0;
        }
        let j = from;
        while (j < len) {
            const c = charCodeAt(str, j);
            if (c === 0x07 || c === 0x9c) return j + 1 - idx;
            if (isCancelCode(c)) return -(j + 1 - idx);
            if (c === 0x1b) {
                if (j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                return -(j - idx);
            }
            j++;
        }
        if (scanState !== undefined && scanState.oscFrom === -1) scanState.oscFrom = idx;
        return 0;
    }

    function scanDcs(str, idx, from, scanState) {
        const len = str.length;
        if (scanState !== undefined && scanState.dcsFrom !== -1 && idx >= scanState.dcsFrom) {
            return 0;
        }
        let j = from;
        while (j < len) {
            const c = charCodeAt(str, j);
            if (c === 0x9c) return j + 1 - idx;
            if (isCancelCode(c)) return -(j + 1 - idx);
            if (c === 0x1b) {
                if (j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                return -(j - idx);
            }
            j++;
        }
        if (scanState !== undefined && scanState.dcsFrom === -1) scanState.dcsFrom = idx;
        return 0;
    }

    // Skips embedded C0/DEL controls inside a CSI sequence, terminates it on
    // CAN/SUB, and yields to a new ESC sequence without consuming its ESC.
    function scanCsi(str, idx, from) {
        const len = str.length;
        let j = from;
        for (;;) {
            if (j >= len) return 0;
            const c = charCodeAt(str, j);
            if (isCancelCode(c)) return j + 1 - idx;
            if (c === 0x1b) return j - idx;
            if (c < 0x20 || c === 0x7f) {
                j++;
                continue;
            }
            if (c >= 0x30 && c <= 0x3f) {
                j++;
                continue;
            }
            break;
        }
        for (;;) {
            if (j >= len) return 0;
            const c = charCodeAt(str, j);
            if (isCancelCode(c)) return j + 1 - idx;
            if (c === 0x1b) return j - idx;
            if (c < 0x20 || c === 0x7f) {
                j++;
                continue;
            }
            if (c >= 0x20 && c <= 0x2f) {
                j++;
                continue;
            }
            break;
        }
        if (j >= len) return 0;
        const c = charCodeAt(str, j);
        if (isCancelCode(c)) return j + 1 - idx;
        if (c === 0x1b) return j - idx;
        if (c < 0x20 || c === 0x7f) {
            // A trailing C0 inside a parameter/intermediate run is ignored;
            // find the real final byte after it.
            let k = j;
            while (k < len) {
                const kc = charCodeAt(str, k);
                if (isCancelCode(kc)) return k + 1 - idx;
                if (kc === 0x1b) return k - idx;
                if (kc < 0x20 || kc === 0x7f) {
                    k++;
                    continue;
                }
                if (kc >= 0x40 && kc <= 0x7e) return k + 1 - idx;
                return 0;
            }
            return 0;
        }
        if (c >= 0x40 && c <= 0x7e) return j + 1 - idx;
        return 0;
    }

    function matchAnsiAt(str, idx, scanState) {
        const len = str.length;
        const first = charCodeAt(str, idx);
        // 8-bit C1 forms: CSI (9B), OSC (9D), and DCS/SOS/PM/APC (90/98/9E/9F).
        // The scan starts at idx + 1: the introducer itself is one byte.
        if (first === 0x9b) return scanCsi(str, idx, idx + 1);
        if (first === 0x9d) return scanOsc(str, idx, idx + 1, scanState);
        if (first === 0x90 || first === 0x98 || first === 0x9e || first === 0x9f) {
            return scanDcs(str, idx, idx + 1, scanState);
        }
        if (first !== 0x1b || idx + 1 >= len) return 0;

        const next = charCodeAt(str, idx + 1);
        if (next === 0x5b) return scanCsi(str, idx, idx + 2);
        if (next === 0x5d) return scanOsc(str, idx, idx + 2, scanState);
        if (next === 0x50 || next === 0x58 || next === 0x5e || next === 0x5f) {
            return scanDcs(str, idx, idx + 2, scanState);
        }
        if (isCancelCode(next)) return 2;
        if (next >= 0x20 && next <= 0x2f) {
            let j = idx + 2;
            while (j < len) {
                const c = charCodeAt(str, j);
                if (c >= 0x20 && c <= 0x2f) {
                    j++;
                    continue;
                }
                if (c < 0x20 || c === 0x7f) {
                    if (isCancelCode(c)) return j + 1 - idx;
                    if (c === 0x1b) return j - idx;
                    j++;
                    continue;
                }
                break;
            }
            if (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (next >= 0x30 && next <= 0x7e) {
            return 2;
        }
        return 0;
    }

    /** Bytes to drop for an unterminated escape introducer at `idx`. */
    function unterminatedDropLength(str, idx, first) {
        if (first === 0x1b && idx + 1 < str.length) {
            const next = charCodeAt(str, idx + 1);
            if (
                next === 0x5b ||
                next === 0x5d ||
                next === 0x50 ||
                next === 0x58 ||
                next === 0x5e ||
                next === 0x5f ||
                (next >= 0x20 && next <= 0x2f)
            ) {
                return 2;
            }
        }
        return 1;
    }

    function isAnsiOpenerCode(code) {
        return code === 0x1b || code === 0x90 || code === 0x98 || code === 0x9b ||
            code === 0x9d || code === 0x9e || code === 0x9f;
    }

    function isPreservedC0(code) {
        return code === 0x08 || code === 0x09 || code === 0x0a || code === 0x0d || code === 0x7f;
    }

    /**
     * Remove complete ANSI escape/control sequences, unterminated escape
     * introducers, bare ESC, bare C1 controls (`0x80..0x9F`), and other C0
     * controls except the preserved text controls TAB (`\x09`), LF (`\x0A`),
     * CR (`\x0D`), BS (`\x08`), and DEL (`\x7F`). Payload text after a dropped
     * unterminated introducer is kept as literal text.
     */
    function strip(input) {
        let out = "";
        let last = 0;
        const scanState = newScanState();
        for (let i = 0; i < input.length; ) {
            const c = charCodeAt(input, i);
            if (c === 0x1b || (c >= 0x80 && c <= 0x9f)) {
                const matched = isAnsiOpenerCode(c) ? matchAnsiAt(input, i, scanState) : 0;
                if (matched !== 0) {
                    if (i > last) out += strSlice(input, last, i);
                    i += matched > 0 ? matched : -matched;
                    last = i;
                    continue;
                }
                if (i > last) out += strSlice(input, last, i);
                i += c === 0x1b ? unterminatedDropLength(input, i, c) : 1;
                last = i;
                continue;
            }
            if (c < 0x20 && !isPreservedC0(c)) {
                if (i > last) out += strSlice(input, last, i);
                i += 1;
                last = i;
                continue;
            }
            i++;
        }
        if (last === 0) return input;
        if (last < input.length) out += strSlice(input, last, input.length);
        return out;
    }

    function isZeroWidthCodePoint(cp) {
        return (
            cp === 0x061c ||
            (cp >= 0x0300 && cp <= 0x036f) ||
            (cp >= 0x1ab0 && cp <= 0x1aff) ||
            (cp >= 0x1dc0 && cp <= 0x1dff) ||
            (cp >= 0x200b && cp <= 0x200f) ||
            (cp >= 0x202a && cp <= 0x202e) ||
            (cp >= 0x2060 && cp <= 0x206f) ||
            (cp >= 0x20d0 && cp <= 0x20ff) ||
            (cp >= 0xfe00 && cp <= 0xfe0f) ||
            (cp >= 0xfe20 && cp <= 0xfe2f) ||
            cp === 0xfeff ||
            (cp >= 0xe0100 && cp <= 0xe01ef)
        );
    }

    function isFormatControl(cp) {
        return (
            cp === 0x061c ||
            (cp >= 0x200b && cp <= 0x200f) ||
            (cp >= 0x202a && cp <= 0x202e) ||
            (cp >= 0x2060 && cp <= 0x206f) ||
            cp === 0xfeff
        );
    }

    function isWideCodePoint(cp) {
        return (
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
            (cp >= 0x1f000 && cp <= 0x1f02f) ||
            (cp >= 0x1f0a0 && cp <= 0x1f0ff) ||
            (cp >= 0x1f300 && cp <= 0x1faff) ||
            (cp >= 0x20000 && cp <= 0x3fffd)
        );
    }

    function codePointWidth(cp) {
        if (cp < 0x20 || (cp >= 0x7f && cp <= 0x9f)) return 0;
        if (isZeroWidthCodePoint(cp)) return 0;
        if (isWideCodePoint(cp)) return 2;
        return 1;
    }

    function isRegionalIndicator(cp) {
        return cp >= 0x1f1e6 && cp <= 0x1f1ff;
    }

    function isSkinTone(cp) {
        return cp >= 0x1f3fb && cp <= 0x1f3ff;
    }

    function isKeycapBase(cp) {
        return cp === 0x23 || cp === 0x2a || (cp >= 0x30 && cp <= 0x39);
    }

    function cpLength(cp) {
        return cp > 0xffff ? 2 : 1;
    }

    function isControlBoundaryCodePoint(cp) {
        return cp < 0x20 || (cp >= 0x7f && cp <= 0x9f);
    }

    /**
     * Return `{ end, width }` for the grapheme cluster starting at `index`.
     * Handles combining marks, VS16, ZWJ sequences, skin-tone modifiers,
     * regional-indicator flags, and keycap sequences without allocating.
     * Cluster scanning stops at C0/C1 control boundaries so an extender or ZWJ
     * sequence can never swallow a paragraph break or ANSI introducer.
     */
    function nextCluster(str, index) {
        const len = str.length;
        const cp = codePointAt(str, index);
        if (isControlBoundaryCodePoint(cp)) {
            return { end: index + cpLength(cp), width: 0 };
        }
        let width = codePointWidth(cp);
        let end = index + cpLength(cp);
        let keycap = false;
        let vs16 = false;

        if (isRegionalIndicator(cp) && end < len) {
            const next = codePointAt(str, end);
            if (isRegionalIndicator(next)) {
                end += cpLength(next);
                width = 2;
            }
        }

        while (end < len) {
            const next = codePointAt(str, end);
            if (isControlBoundaryCodePoint(next)) break;
            const nextLen = cpLength(next);
            if (next === 0xfe0f) {
                vs16 = true;
                end += nextLen;
                continue;
            }
            if (next === 0x20e3) {
                keycap = true;
                end += nextLen;
                continue;
            }
            if (isSkinTone(next)) {
                end += nextLen;
                width = 2;
                continue;
            }
            if (next === 0x200d) {
                end += nextLen;
                if (end < len) {
                    const after = codePointAt(str, end);
                    if (isControlBoundaryCodePoint(after)) break;
                    end += cpLength(after);
                    width = 2;
                }
                continue;
            }
            if (isZeroWidthCodePoint(next)) {
                end += nextLen;
                continue;
            }
            break;
        }

        if (keycap || (vs16 && isKeycapBase(cp))) {
            width = 2;
        } else if (vs16 && width === 0) {
            width = 2;
        }
        return { end, width };
    }

    function isSgrSequence(seq) {
        if (seq.length < 2 || charCodeAt(seq, seq.length - 1) !== 0x6d) return false;
        if (charCodeAt(seq, 0) === 0x9b) return true;
        return seq.length >= 3 &&
            charCodeAt(seq, 0) === 0x1b &&
            charCodeAt(seq, 1) === 0x5b;
    }

    // In-place SGR parameter scanner state. Reused instead of allocating
    // per-separator group arrays so parsing never touches Array.prototype
    // numeric setters and stays O(1) extra space.
    const sgrScratch = {
        count: 0,
        p0: 0,
        p1: 0,
        p2: 0,
        p3: 0,
        p4: 0,
        p5: 0,
        digitMask: 0,
    };

    // Scans one top-level semicolon-delimited group starting at `pos` into the
    // scalar scratch fields and returns the next index (past the separator or
    // at `innerEnd`). Digits are capped so huge parameters never become
    // scientific-notation numbers; callers validate exact ranges. `digitMask`
    // marks which components actually contained digits so empty components are
    // never silently treated as 0 in extended-color parameters.
    function readSgrGroup(seq, pos, innerEnd) {
        let count = 0;
        let p0 = 0;
        let p1 = 0;
        let p2 = 0;
        let p3 = 0;
        let p4 = 0;
        let p5 = 0;
        let digitMask = 0;
        let value = 0;
        let inNumber = false;
        let i = pos;
        let sawSemicolon = false;
        while (i < innerEnd) {
            const code = charCodeAt(seq, i);
            if (code < 0x20 || code === 0x7f) {
                i++;
                continue;
            }
            if (code >= 0x30 && code <= 0x39) {
                if (value <= 1000000) {
                    value = value * 10 + (code - 48);
                    if (value > 1000000) value = 1000001;
                }
                inNumber = true;
                i++;
                continue;
            }
            if (code === 0x3a || code === 0x3b) {
                const token = inNumber ? value : 0;
                if (inNumber && count < 6) digitMask |= 1 << count;
                if (count === 0) p0 = token;
                else if (count === 1) p1 = token;
                else if (count === 2) p2 = token;
                else if (count === 3) p3 = token;
                else if (count === 4) p4 = token;
                else if (count === 5) p5 = token;
                count++;
                value = 0;
                inNumber = false;
                if (code === 0x3b) {
                    i++;
                    sawSemicolon = true;
                    break;
                }
                i++;
                continue;
            }
            i++;
        }
        if (!sawSemicolon) {
            const token = inNumber ? value : 0;
            if (inNumber && count < 6) digitMask |= 1 << count;
            if (count === 0) p0 = token;
            else if (count === 1) p1 = token;
            else if (count === 2) p2 = token;
            else if (count === 3) p3 = token;
            else if (count === 4) p4 = token;
            else if (count === 5) p5 = token;
            count++;
            i = innerEnd;
        }
        sgrScratch.count = count;
        sgrScratch.p0 = p0;
        sgrScratch.p1 = p1;
        sgrScratch.p2 = p2;
        sgrScratch.p3 = p3;
        sgrScratch.p4 = p4;
        sgrScratch.p5 = p5;
        sgrScratch.digitMask = digitMask;
        return i;
    }

    // Canonical fixed-slot SGR state: at most 12 bounded scalar slots, so
    // repeated SGR input cannot grow the replay state or cause O(N^2) output.
    function newSgrState() {
        return {
            bold: false,
            dim: false,
            italic: false,
            underline: null,
            blink: false,
            inverse: false,
            hidden: false,
            strike: false,
            overline: false,
            fg: null,
            bg: null,
            underlineColor: null,
            unknownActive: false,
        };
    }

    function resetSgrState(state) {
        state.bold = false;
        state.dim = false;
        state.italic = false;
        state.underline = null;
        state.blink = false;
        state.inverse = false;
        state.hidden = false;
        state.strike = false;
        state.overline = false;
        state.fg = null;
        state.bg = null;
        state.underlineColor = null;
        state.unknownActive = false;
    }

    function hasActiveSgr(state) {
        return (
            state.bold ||
            state.dim ||
            state.italic ||
            state.underline !== null ||
            state.blink ||
            state.inverse ||
            state.hidden ||
            state.strike ||
            state.overline ||
            state.fg !== null ||
            state.bg !== null ||
            state.underlineColor !== null ||
            state.unknownActive
        );
    }

    function updateSgrState(state, seq) {
        if (!isSgrSequence(seq)) return;
        let start;
        if (seq.length >= 3 && charCodeAt(seq, 0) === 0x1b && charCodeAt(seq, 1) === 0x5b) {
            start = 2;
        } else if (seq.length >= 2 && charCodeAt(seq, 0) === 0x9b) {
            start = 1;
        } else {
            return;
        }
        const innerEnd = seq.length - 1;
        // Validate the whole payload first: a single unsupported byte makes
        // the sequence unrecognized without applying any earlier parameters.
        for (let k = start; k < innerEnd; k++) {
            const code = charCodeAt(seq, k);
            if (code < 0x20 || code === 0x7f) continue;
            if (code >= 0x30 && code <= 0x39) continue;
            if (code === 0x3a || code === 0x3b) continue;
            state.unknownActive = true;
            return;
        }

        let pos = start;
        for (;;) {
            const next = readSgrGroup(seq, pos, innerEnd);
            const count = sgrScratch.count;
            const c = sgrScratch.p0;
            const s1 = sgrScratch.p1;
            const s2 = sgrScratch.p2;
            const s3 = sgrScratch.p3;
            const s4 = sgrScratch.p4;
            const s5 = sgrScratch.p5;
            const digits = sgrScratch.digitMask;
            const hasSubs = count > 1;
            let endedSemicolon =
                next > pos && charCodeAt(seq, next - 1) === 0x3b;
            let nextPos = next;
            let stop = false;

            if (c === 0) {
                resetSgrState(state);
                if (hasSubs) state.unknownActive = true;
            } else if (c === 38 || c === 48 || c === 58) {
                let value = null;
                if (hasSubs) {
                    if (count === 3 && s1 === 5) {
                        if ((digits & 0b111) === 0b111 && s2 <= 255) {
                            value = c + ";5;" + s2;
                        } else {
                            state.unknownActive = true;
                        }
                    } else if (s1 === 2 && (count === 5 || count === 6)) {
                        let r;
                        let g;
                        let b;
                        let colorSpaceOk = true;
                        let digitsOk;
                        if (count === 5) {
                            r = s2;
                            g = s3;
                            b = s4;
                            digitsOk = (digits & 0b11111) === 0b11111;
                        } else {
                            // The colon RGB form's color-space slot may be
                            // omitted (defaulting to the implementation's
                            // default space), but R/G/B must be present.
                            colorSpaceOk = s2 <= 255;
                            r = s3;
                            g = s4;
                            b = s5;
                            digitsOk = (digits & 0b111011) === 0b111011;
                        }
                        if (
                            digitsOk &&
                            colorSpaceOk &&
                            r <= 255 &&
                            g <= 255 &&
                            b <= 255
                        ) {
                            value = c + ";2;" + r + ";" + g + ";" + b;
                        } else {
                            state.unknownActive = true;
                        }
                    } else {
                        state.unknownActive = true;
                    }
                } else if (!endedSemicolon) {
                    state.unknownActive = true;
                } else {
                    const modeStart = next;
                    const afterMode = readSgrGroup(seq, modeStart, innerEnd);
                    const modeCount = sgrScratch.count;
                    const mode = sgrScratch.p0;
                    const modeDigits = sgrScratch.digitMask;
                    const modeEnded =
                        afterMode > modeStart &&
                        charCodeAt(seq, afterMode - 1) === 0x3b;
                    if (modeCount !== 1 || (modeDigits & 0b1) === 0) {
                        state.unknownActive = true;
                        stop = true;
                        nextPos = innerEnd;
                    } else if (mode === 5) {
                        if (!modeEnded) {
                            state.unknownActive = true;
                            endedSemicolon = false;
                            nextPos = afterMode;
                        } else {
                            const afterIndex = readSgrGroup(seq, afterMode, innerEnd);
                            const indexCount = sgrScratch.count;
                            const index = sgrScratch.p0;
                            const indexDigits = sgrScratch.digitMask;
                            const indexEnded =
                                afterIndex > afterMode &&
                                charCodeAt(seq, afterIndex - 1) === 0x3b;
                            if (
                                indexCount !== 1 ||
                                (indexDigits & 0b1) === 0
                            ) {
                                state.unknownActive = true;
                                stop = true;
                                nextPos = innerEnd;
                            } else {
                                if (index <= 255) value = c + ";5;" + index;
                                else state.unknownActive = true;
                                nextPos = afterIndex;
                                endedSemicolon = indexEnded;
                            }
                        }
                    } else if (mode === 2) {
                        if (!modeEnded) {
                            state.unknownActive = true;
                            endedSemicolon = false;
                            nextPos = afterMode;
                        } else {
                            const afterR = readSgrGroup(seq, afterMode, innerEnd);
                            const rCount = sgrScratch.count;
                            const r = sgrScratch.p0;
                            const rDigits = sgrScratch.digitMask;
                            const rEnded =
                                afterR > afterMode &&
                                charCodeAt(seq, afterR - 1) === 0x3b;
                            if (rCount !== 1 || !rEnded || (rDigits & 0b1) === 0) {
                                state.unknownActive = true;
                                stop = true;
                                nextPos = innerEnd;
                            } else {
                                const afterG = readSgrGroup(seq, afterR, innerEnd);
                                const gCount = sgrScratch.count;
                                const g = sgrScratch.p0;
                                const gDigits = sgrScratch.digitMask;
                                const gEnded =
                                    afterG > afterR &&
                                    charCodeAt(seq, afterG - 1) === 0x3b;
                                if (
                                    gCount !== 1 ||
                                    !gEnded ||
                                    (gDigits & 0b1) === 0
                                ) {
                                    state.unknownActive = true;
                                    stop = true;
                                    nextPos = innerEnd;
                                } else {
                                    const afterB = readSgrGroup(seq, afterG, innerEnd);
                                    const bCount = sgrScratch.count;
                                    const b = sgrScratch.p0;
                                    const bDigits = sgrScratch.digitMask;
                                    const bEnded =
                                        afterB > afterG &&
                                        charCodeAt(seq, afterB - 1) === 0x3b;
                                    if (bCount !== 1 || (bDigits & 0b1) === 0) {
                                        state.unknownActive = true;
                                        stop = true;
                                        nextPos = innerEnd;
                                    } else {
                                        if (r <= 255 && g <= 255 && b <= 255) {
                                            value = c + ";2;" + r + ";" + g + ";" + b;
                                        } else {
                                            state.unknownActive = true;
                                        }
                                        nextPos = afterB;
                                        endedSemicolon = bEnded;
                                    }
                                }
                            }
                        }
                    } else {
                        state.unknownActive = true;
                        stop = true;
                        nextPos = innerEnd;
                    }
                }
                if (value !== null) {
                    if (c === 38) state.fg = value;
                    else if (c === 48) state.bg = value;
                    else state.underlineColor = value;
                }
            } else if (c === 4) {
                if (!hasSubs) {
                    state.underline = "4";
                } else if (count === 2 && s1 <= 5) {
                    state.underline = s1 === 0 ? null : "4:" + s1;
                } else {
                    state.unknownActive = true;
                }
            } else if (hasSubs) {
                // Any other colon-subparameter form is conservatively
                // unrecognized so clipping/wrapping still emits a reset.
                state.unknownActive = true;
            } else if (c === 1) {
                state.bold = true;
            } else if (c === 2) {
                state.dim = true;
            } else if (c === 3) {
                state.italic = true;
            } else if (c === 5) {
                state.blink = true;
            } else if (c === 7) {
                state.inverse = true;
            } else if (c === 8) {
                state.hidden = true;
            } else if (c === 9) {
                state.strike = true;
            } else if (c === 53) {
                state.overline = true;
            } else if (c === 22) {
                state.bold = false;
                state.dim = false;
            } else if (c === 23) {
                state.italic = false;
            } else if (c === 24) {
                state.underline = null;
            } else if (c === 25) {
                state.blink = false;
            } else if (c === 27) {
                state.inverse = false;
            } else if (c === 28) {
                state.hidden = false;
            } else if (c === 29) {
                state.strike = false;
            } else if (c === 55) {
                state.overline = false;
            } else if (c === 39) {
                state.fg = null;
            } else if (c === 49) {
                state.bg = null;
            } else if (c === 59) {
                state.underlineColor = null;
            } else if ((c >= 30 && c <= 37) || (c >= 90 && c <= 97)) {
                state.fg = "" + c;
            } else if ((c >= 40 && c <= 47) || (c >= 100 && c <= 107)) {
                state.bg = "" + c;
            } else {
                state.unknownActive = true;
            }

            if (stop) break;
            pos = nextPos;
            if (!endedSemicolon) break;
        }
    }

    function sgrStateString(state) {
        let out = "";
        if (state.bold) out += "\x1b[1m";
        if (state.dim) out += "\x1b[2m";
        if (state.italic) out += "\x1b[3m";
        if (state.underline !== null) out += "\x1b[" + state.underline + "m";
        if (state.blink) out += "\x1b[5m";
        if (state.inverse) out += "\x1b[7m";
        if (state.hidden) out += "\x1b[8m";
        if (state.strike) out += "\x1b[9m";
        if (state.overline) out += "\x1b[53m";
        if (state.fg !== null) out += "\x1b[" + state.fg + "m";
        if (state.bg !== null) out += "\x1b[" + state.bg + "m";
        if (state.underlineColor !== null) out += "\x1b[" + state.underlineColor + "m";
        return out;
    }

    /** Return the URI of an OSC 8 hyperlink sequence, or `undefined` if not OSC 8. */
    function osc8Info(seq) {
        let bodyStart = -1;
        if (
            seq.length >= 4 &&
            charCodeAt(seq, 0) === 0x1b &&
            charCodeAt(seq, 1) === 0x5d &&
            charCodeAt(seq, 2) === 0x38 &&
            charCodeAt(seq, 3) === 0x3b
        ) {
            bodyStart = 4;
        } else if (
            seq.length >= 3 &&
            charCodeAt(seq, 0) === 0x9d &&
            charCodeAt(seq, 1) === 0x38 &&
            charCodeAt(seq, 2) === 0x3b
        ) {
            bodyStart = 3;
        } else {
            return undefined;
        }
        let bodyEnd = seq.length;
        if (bodyEnd > bodyStart && charCodeAt(seq, bodyEnd - 1) === 0x07) {
            bodyEnd -= 1;
        } else if (bodyEnd > bodyStart && charCodeAt(seq, bodyEnd - 1) === 0x9c) {
            bodyEnd -= 1;
        } else if (
            bodyEnd - 2 >= bodyStart &&
            charCodeAt(seq, bodyEnd - 2) === 0x1b &&
            charCodeAt(seq, bodyEnd - 1) === 0x5c
        ) {
            bodyEnd -= 2;
        } else {
            // No genuine BEL/ST terminator: an aborted OSC sequence must never
            // open or close hyperlink state.
            return undefined;
        }
        const body = strSlice(seq, bodyStart, bodyEnd);
        let semi = -1;
        for (let i = 0; i < body.length; i++) {
            if (charCodeAt(body, i) === 0x3b) {
                semi = i;
                break;
            }
        }
        if (semi === -1) return undefined;
        return { uri: strSlice(body, semi + 1) };
    }

    // An OSC 8 opener longer than this is closed at the first break instead of
    // replaying a multi-kilobyte sequence on every wrapped line.
    const MAX_REPLAY_OSC8_BYTES = 2048;

    function newOsc8State() {
        return { open: false, opener: null };
    }

    function updateOsc8State(state, seq) {
        const info = osc8Info(seq);
        if (info === undefined) return;
        if (info.uri.length > 0) {
            state.open = true;
            state.opener = seq.length <= MAX_REPLAY_OSC8_BYTES ? seq : null;
        } else {
            state.open = false;
            state.opener = null;
        }
    }

    return {
        newScanState,
        matchAnsiAt,
        unterminatedDropLength,
        isAnsiOpenerCode,
        strip,
        isZeroWidthCodePoint,
        isFormatControl,
        codePointWidth,
        nextCluster,
        isSgrSequence,
        newSgrState,
        updateSgrState,
        hasActiveSgr,
        sgrStateString,
        newOsc8State,
        updateOsc8State,
        osc8Info,
    };
}
