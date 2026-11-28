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

    class StringDecoder {
        constructor(encoding = "utf8") {
            this.encoding = normalizeEncoding(encoding, "utf8");
            this._lastChar = new makeUint8Array(4);
            this._lastNeed = 0;
            this._lastTotal = 0;
        }

        write(buf) {
            const view = readViewSlice(buf);
            if (view === null) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"buf\" argument must be an instance of Buffer or TypedArray");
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
                const combined = this._lastNeed > 0
                    ? Buffer.concat([this._lastChar.subarray(0, this._lastNeed), view])
                    : view;
                const rem = combined.length % 3;
                this._lastNeed = rem;
                for (let i = 0; i < rem; i++) {
                    this._lastChar[i] = combined[combined.length - rem + i];
                }
                const completeLen = combined.length - rem;
                return completeLen === 0 ? "" : host.bufferEncode(combined.subarray(0, completeLen), enc);
            }
            if (enc === "utf16le") {
                let data = view;
                if (this._lastNeed > 0) {
                    data = new makeUint8Array(this._lastNeed + view.length);
                    data.set(this._lastChar.subarray(0, this._lastNeed), 0);
                    data.set(view, this._lastNeed);
                    this._lastNeed = 0;
                }
                let out = "";
                const evenLen = data.length - (data.length % 2);
                if (data.length % 2 !== 0) {
                    this._lastChar[0] = data[data.length - 1];
                    this._lastNeed = 1;
                }
                let i = 0;
                while (i < evenLen) {
                    const code = data[i] | (data[i + 1] << 8);
                    if (code >= 0xd800 && code <= 0xdbff) {
                        if (i + 3 < evenLen) {
                            const nextCode = data[i + 2] | (data[i + 3] << 8);
                            out += String.fromCharCode(code, nextCode);
                            i += 4;
                        } else {
                            // Hold unpaired high surrogate until next write/end.
                            this._lastChar[0] = data[i];
                            this._lastChar[1] = data[i + 1];
                            if (this._lastNeed === 1) {
                                this._lastChar[2] = data[evenLen];
                                this._lastNeed = 3;
                            } else {
                                this._lastNeed = 2;
                            }
                            break;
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
            if (this._lastNeed > 0) {
                while (offset < view.length && this._lastNeed < this._lastTotal) {
                    const b = view[offset];
                    if ((b & 0xc0) !== 0x80) {
                        out += "\ufffd";
                        this._lastNeed = 0;
                        this._lastTotal = 0;
                        break;
                    }
                    this._lastChar[this._lastNeed++] = b;
                    offset++;
                }
                if (this._lastNeed > 0 && this._lastNeed === this._lastTotal) {
                    out += host.bufferEncode(this._lastChar.subarray(0, this._lastTotal), "utf8");
                    this._lastNeed = 0;
                    this._lastTotal = 0;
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
                        for (let j = 0; j < back; j++) {
                            this._lastChar[j] = tail[leadIdx + j];
                        }
                        this._lastNeed = back;
                        this._lastTotal = need;
                        end = leadIdx;
                    }
                } else if (back <= 3) {
                    // All trailing bytes are continuation bytes with no lead in this chunk;
                    // buffer up to 3 bytes if they belong to a partial sequence? No, invalid standalone continuations decode normally.
                }
            }
            if (end > 0) {
                out += host.bufferEncode(tail.subarray(0, end), "utf8");
            }
            return out;
        }

        end(buf) {
            let out = buf !== undefined ? this.write(buf) : "";
            if (this._lastNeed > 0) {
                if (this.encoding === "base64" || this.encoding === "base64url") {
                    out += host.bufferEncode(this._lastChar.subarray(0, this._lastNeed), this.encoding);
                } else if (this.encoding === "utf16le") {
                    if (this._lastNeed >= 2) {
                        out += String.fromCharCode(this._lastChar[0] | (this._lastChar[1] << 8));
                    }
                } else {
                    out += "\ufffd";
                }
                this._lastNeed = 0;
                this._lastTotal = 0;
            }
            return out;
        }
    }

    const stringDecoderMod = Object.freeze({ StringDecoder });
