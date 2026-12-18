    function createTextEncoding(encodeUtf8, decodeUtf8, maxDecodeBytes) {
        class TextEncoder {
            get encoding() { return "utf-8"; }

            encode(input = "") {
                return encodeUtf8(stringCoerce(input));
            }

            encodeInto(source, destination) {
                const str = stringCoerce(source);
                if (taTagOf(destination) !== "Uint8Array") {
                    throw new makeTypeError("destination must be a Uint8Array");
                }
                const view = readViewSlice(destination);
                const capacity = taByteLengthOf(view);
                let read = 0;
                let written = 0;
                while (read < str.length) {
                    let cp = stringCodePointAt(str, read);
                    const charLen = cp > 0xffff ? 2 : 1;
                    if (cp >= 0xd800 && cp <= 0xdfff) cp = 0xfffd;
                    const byteNeed = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
                    if (written + byteNeed > capacity) break;
                    if (byteNeed === 1) view[written++] = cp;
                    else {
                        const prefix = byteNeed === 2 ? 0xc0 : byteNeed === 3 ? 0xe0 : 0xf0;
                        view[written++] = prefix | (cp >> (6 * (byteNeed - 1)));
                        for (let shift = 6 * (byteNeed - 2); shift >= 0; shift -= 6) {
                            view[written++] = 0x80 | ((cp >> shift) & 0x3f);
                        }
                    }
                    read += charLen;
                }
                return { read, written };
            }
        }

        function normalizeLabel(label) {
            switch (stringToLowerCase(stringTrim(label))) {
                case "utf-8":
                case "utf8":
                case "unicode-1-1-utf-8":
                    return "utf-8";
                case "utf-16le":
                case "utf-16":
                case "utf16le":
                case "ucs-2":
                case "ucs2":
                    return "utf-16le";
                case "utf-16be":
                    return "utf-16be";
                case "latin1":
                case "iso-8859-1":
                case "windows-1252":
                case "ascii":
                    return "windows-1252";
                default:
                    throw encodingError(makeRangeError, "ERR_ENCODING_NOT_SUPPORTED", `The "${label}" encoding is not supported`);
            }
        }

        // Only a valid but incomplete UTF-8 sequence can be deferred. Invalid
        // continuations must be reported in the chunk in which they arrive.
        function utf8End(bytes, length) {
            let i = length - 1;
            while (i > 0 && length - i < 4 && (bytes[i] & 0xc0) === 0x80) i--;
            const lead = bytes[i];
            const count = lead >= 0xc2 && lead <= 0xdf ? 2 :
                lead >= 0xe0 && lead <= 0xef ? 3 : lead >= 0xf0 && lead <= 0xf4 ? 4 : 1;
            if (length - i >= count) return length;
            const first = bytes[i + 1];
            if ((lead === 0xe0 && first < 0xa0) || (lead === 0xed && first > 0x9f) ||
                (lead === 0xf0 && first < 0x90) || (lead === 0xf4 && first > 0x8f)) return length;
            return i;
        }

        const windows1252 = "\u20ac\u0081\u201a\u0192\u201e\u2026\u2020\u2021\u02c6\u2030\u0160\u2039\u0152\u008d\u017d\u008f" +
            "\u0090\u2018\u2019\u201c\u201d\u2022\u2013\u2014\u02dc\u2122\u0161\u203a\u0153\u009d\u017e\u0178";

        class TextDecoder {
            #encoding;
            #fatal;
            #ignoreBOM;
            #bomSeen = false;
            #pending = new makeUint8Array(0);

            constructor(label = "utf-8", options = {}) {
                this.#encoding = normalizeLabel(stringCoerce(label));
                // fatal, ignoreBOM, and stream follow Web IDL dictionary lookup,
                // including inherited properties.
                this.#fatal = !!options?.fatal;
                this.#ignoreBOM = !!options?.ignoreBOM;
            }

            get encoding() { return this.#encoding; }
            get fatal() { return this.#fatal; }
            get ignoreBOM() { return this.#ignoreBOM; }

            #invalid() {
                if (!this.#fatal) return "\ufffd";
                this.#reset();
                throw encodingError(makeTypeError, "ERR_ENCODING_INVALID_ENCODED_DATA",
                    `The encoded data was not valid for encoding ${this.#encoding}`);
            }

            #reset() {
                this.#bomSeen = false;
                this.#pending = new makeUint8Array(0);
            }

            #retain(bytes, start, length) {
                const suffix = new makeUint8Array(length - start);
                for (let i = start; i < length; i++) suffix[i - start] = bytes[i];
                this.#pending = suffix;
            }

            #decodeUtf16(bytes, length, stream) {
                const bigEndian = this.#encoding === "utf-16be";
                const unitAt = (i) => bigEndian
                    ? (bytes[i] << 8) | bytes[i + 1]
                    : bytes[i] | (bytes[i + 1] << 8);
                let out = "";
                let i = 0;
                while (i + 1 < length) {
                    const unit = unitAt(i);
                    if (unit >= 0xd800 && unit <= 0xdbff) {
                        if (i + 3 >= length) break;
                        const next = unitAt(i + 2);
                        if (next >= 0xdc00 && next <= 0xdfff) {
                            out += stringFromCharCode(unit, next);
                            i += 4;
                            continue;
                        }
                        // Report the high surrogate, then decode the next unit afresh.
                        out += this.#invalid();
                    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
                        out += this.#invalid();
                    } else {
                        out += stringFromCharCode(unit);
                    }
                    i += 2;
                }
                if (i < length) {
                    // At most one high surrogate and one odd byte remain (0–3 bytes).
                    if (stream) this.#retain(bytes, i, length);
                    else out += this.#invalid();
                }
                return out;
            }

            decode(input, options) {
                const stream = !!options?.stream;
                let bytes = input === undefined ? new makeUint8Array(0) : readViewSlice(input);
                if (bytes === null) {
                    if (!isRealArrayBuffer(input)) {
                        throw encodingError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            "The \"list\" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.");
                    }
                    // Pin the view to the SAB's current byte length so a
                    // growable SAB resized after this snapshot cannot
                    // change the decoded range (R3 bonus hardening).
                    let sabLength;
                    try {
                        sabLength = (sabByteLengthOf !== null && sabByteLengthOf !== undefined)
                            ? sabByteLengthOf(input)
                            : undefined;
                    } catch {
                        sabLength = undefined;
                    }
                    bytes = sabLength === undefined
                        ? new makeUint8Array(input)
                        : new makeUint8Array(input, 0, sabLength);
                }
                // Host decode ops borrow non-shared memory and reject
                // SharedArrayBuffer-backed views; copy those bytes into a
                // fresh ArrayBuffer-backed view first (NUTIL-29). Node
                // accepts SAB-backed inputs here.
                // Brand check and snapshot copy are SEPARATE: copy errors
                // (growable SAB resized mid-snapshot, OOM) propagate
                // cleanly and never fall through to live SAB decoding,
                // and the byte-limit check runs BEFORE copying so an
                // oversized SAB rejects without a giant allocation
                // (Audit M-2).
                let length = taByteLengthOf(bytes);
                const pendingLength = taByteLengthOf(this.#pending);
                let sharedBacked = false;
                if (sabByteLengthOf !== null && sabByteLengthOf !== undefined) {
                    try {
                        sabByteLengthOf(taBufferOf(bytes));
                        sharedBacked = true;
                    } catch {
                        sharedBacked = false;
                    }
                }
                if (sharedBacked) {
                    if (length + pendingLength > maxDecodeBytes) {
                        if (!stream) this.#reset();
                        throw new makeRangeError("BufferSource exceeds the byte limit");
                    }
                    try {
                        bytes = copyBytes(bytes);
                    } catch (copyErr) {
                        if (!stream) this.#reset();
                        throw copyErr;
                    }
                    length = taByteLengthOf(bytes);
                }
                if (stream && length === 0) return "";
                try {
                    if (length + pendingLength > maxDecodeBytes) {
                        throw new makeRangeError("BufferSource exceeds the byte limit");
                    }
                    if (pendingLength !== 0) {
                        const combined = new makeUint8Array(pendingLength + length);
                        typedArraySet(combined, this.#pending);
                        typedArraySet(combined, bytes, pendingLength);
                        bytes = combined;
                        length += pendingLength;
                        this.#pending = new makeUint8Array(0);
                    }
                    let out = "";
                    if (this.#encoding === "windows-1252") {
                        for (let i = 0; i < length; i++) {
                            const byte = bytes[i];
                            out += byte >= 0x80 && byte <= 0x9f ? windows1252[byte - 0x80] : stringFromCharCode(byte);
                        }
                        return out;
                    }
                    if (this.#encoding === "utf-8") {
                        const end = stream && length !== 0 ? utf8End(bytes, length) : length;
                        if (end !== length) {
                            this.#retain(bytes, end, length);
                            bytes = new makeUint8Array(taBufferOf(bytes), taByteOffsetOf(bytes), end);
                        }
                        out = decodeUtf8(bytes, this.#fatal);
                        if (out === null || out === undefined) out = this.#invalid();
                    } else {
                        out = this.#decodeUtf16(bytes, length, stream);
                    }
                    if (!this.#ignoreBOM && !this.#bomSeen && out.length > 0) {
                        this.#bomSeen = true;
                        if (stringCharCodeAt(out, 0) === 0xfeff) out = stringSlice(out, 1);
                    }
                    return out;
                } finally {
                    if (!stream) this.#reset();
                }
            }
        }

        return { TextEncoder, TextDecoder };
    }
