    // -------------------------------------------------------------------------
    // node:string_decoder
    // -------------------------------------------------------------------------
    function utf8CharNeed(lead) {
        if ((lead & 0x80) === 0) return 1;
        if ((lead & 0xe0) === 0xc0) return 2;
        if ((lead & 0xf0) === 0xe0) return 3;
        if ((lead & 0xf8) === 0xf0) return 4;
        return 0;
    }

    function StringDecoder(encoding = "utf8") {
        if (this === undefined || this === null || typeof this !== "object") {
            return new StringDecoder(encoding);
        }
        if (encoding !== undefined && typeof encoding !== "string") {
            throw makeNodeError(makeTypeError, "ERR_UNKNOWN_ENCODING", `Unknown encoding: ${encoding}`);
        }
        this.encoding = normalizeEncoding(encoding, "utf8");
        this.lastChar = Buffer.alloc(4);
        this.lastNeed = 0;
        this.lastTotal = 0;
    }

    StringDecoder.prototype.write = function write(buf) {
            if (!this || typeof this !== "object" || !hasOwn(this, "lastChar") || this.lastNeed === undefined) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_THIS", "Value of \"this\" must be of type StringDecoder");
            }
            const view = readViewSlice(buf);
            if (view === null) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf" argument must be an instance of Buffer, TypedArray, or DataView.${formatArgTypeReceived(buf)}`,
                );
            }
            if (view.length === 0) return "";
            const enc = this.encoding;
            if (enc === "latin1" || enc === "ascii") {
                return host.bufferEncode(view, enc);
            }
            if (enc === "hex") {
                return host.bufferEncode(view, "hex");
            }
            if (enc === "base64" || enc === "base64url") {
                const have = this.lastTotal - this.lastNeed;
                const combined = have > 0
                    ? Buffer.concat([this.lastChar.subarray(0, have), view])
                    : view;
                const rem = combined.length % 3;
                this.lastNeed = rem > 0 ? 3 - rem : 0;
                this.lastTotal = rem > 0 ? 3 : 0;
                this.lastChar.fill(0);
                for (let i = 0; i < rem; i++) {
                    this.lastChar[i] = combined[combined.length - rem + i];
                }
                const completeLen = combined.length - rem;
                return completeLen === 0 ? "" : host.bufferEncode(combined.subarray(0, completeLen), enc);
            }
            if (enc === "utf16le") {
                if (this.lastNeed > 0 && view.length < this.lastNeed) {
                    const prevHave = this.lastTotal - this.lastNeed;
                    for (let k = 0; k < view.length; k++) {
                        this.lastChar[prevHave + k] = view[k];
                    }
                    this.lastNeed -= view.length;
                    return "";
                }
                let data = view;
                const prevHave = this.lastTotal - this.lastNeed;
                if (prevHave > 0) {
                    data = new makeUint8Array(prevHave + view.length);
                    data.set(this.lastChar.subarray(0, prevHave), 0);
                    data.set(view, prevHave);
                    this.lastNeed = 0;
                    this.lastTotal = 0;
                    this.lastChar.fill(0);
                }
                let out = "";
                const evenLen = data.length - (data.length % 2);
                let newHave = 0;
                if (data.length % 2 !== 0) {
                    this.lastChar[0] = data[data.length - 1];
                    newHave = 1;
                    this.lastTotal = 2;
                    this.lastNeed = 1;
                }
                let i = 0;
                while (i < evenLen) {
                    const code = data[i] | (data[i + 1] << 8);
                    if (code >= 0xd800 && code <= 0xdbff) {
                        if (i + 3 < evenLen) {
                            const nextCode = data[i + 2] | (data[i + 3] << 8);
                            out += String.fromCharCode(code, nextCode);
                            i += 4;
                        } else if (newHave === 0) {
                            // Hold unpaired high surrogate when write ends on code-unit boundary.
                            this.lastChar[0] = data[i];
                            this.lastChar[1] = data[i + 1];
                            this.lastTotal = 4;
                            this.lastNeed = 2;
                            break;
                        } else {
                            out += String.fromCharCode(code);
                            i += 2;
                        }
                    } else {
                        out += String.fromCharCode(code);
                        i += 2;
                    }
                }
                return out;
            }

            // utf8
            let out = "";
            let offset = 0;
            if (this.lastNeed > 0) {
                let have = this.lastTotal - this.lastNeed;
                while (offset < view.length && have < this.lastTotal) {
                    const b = view[offset];
                    if ((b & 0xc0) !== 0x80) {
                        out += host.bufferEncode(this.lastChar.subarray(0, have), "utf8");
                        have = 0;
                        this.lastNeed = 0;
                        this.lastTotal = 0;
                        this.lastChar.fill(0);
                        break;
                    }
                    this.lastChar[have++] = b;
                    this.lastNeed--;
                    offset++;
                }
                if (this.lastTotal > 0 && this.lastNeed === 0) {
                    out += host.bufferEncode(this.lastChar.subarray(0, this.lastTotal), "utf8");
                    this.lastTotal = 0;
                    this.lastChar.fill(0);
                }
            }

            if (offset >= view.length) return out;
            const tail = view.subarray(offset);
            let end = tail.length;
            if (end > 0) {
                let back = 1;
                while (back <= 3 && back <= end && (tail[end - back] & 0xc0) === 0x80) {
                    back++;
                }
                if (back <= end) {
                    const leadIdx = end - back;
                    const need = utf8CharNeed(tail[leadIdx]);
                    if (need > back) {
                        this.lastChar.fill(0);
                        for (let j = 0; j < back; j++) {
                            this.lastChar[j] = tail[leadIdx + j];
                        }
                        this.lastTotal = need;
                        this.lastNeed = need - back;
                        end = leadIdx;
                    }
                } else if (back <= 3) {
                    // All trailing bytes are continuation bytes with no lead in this chunk;
                    // buffer up to 3 bytes if they belong to a partial sequence? No, invalid standalone continuations decode normally.
                }
            }
            if (end > 0) {
                if (end > BUFFER_CONSTANTS.MAX_STRING_LENGTH) {
                    throw makeNodeError(
                        makeError,
                        "ERR_STRING_TOO_LONG",
                        `Cannot create a string longer than 0x${BUFFER_CONSTANTS.MAX_STRING_LENGTH.toString(16)} characters`,
                    );
                }
                out += host.bufferEncode(tail.subarray(0, end), "utf8");
            }
            return out;
    };

    StringDecoder.prototype.end = function end(buf) {
            let out = buf !== undefined ? this.write(buf) : "";
            const have = this.lastTotal - this.lastNeed;
            if (have > 0) {
                if (this.encoding === "base64" || this.encoding === "base64url") {
                    out += host.bufferEncode(this.lastChar.subarray(0, have), this.encoding);
                } else if (this.encoding === "utf16le") {
                    if (have >= 2) {
                        out += String.fromCharCode(this.lastChar[0] | (this.lastChar[1] << 8));
                    }
                } else {
                    out += "\ufffd";
                }
                this.lastNeed = 0;
                this.lastTotal = 0;
                this.lastChar.fill(0);
            }
            return out;
    };

    StringDecoder.prototype.text = function text(buf, offset) {
        const view = readViewSlice(buf);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"buf\" argument must be an instance of Buffer or TypedArray");
        }
        const start = offset === undefined ? 0 : offset;
        if (start >= view.length) {
            return "";
        }
        return this.write(start > 0 ? view.subarray(start) : view);
    };

    const stringDecoderMod = Object.freeze({ StringDecoder });
