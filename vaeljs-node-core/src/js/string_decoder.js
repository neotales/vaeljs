    // -------------------------------------------------------------------------
    // node:string_decoder
    //
    // Private state lives in a module WeakMap; `.encoding` is a writable
    // mirror only (dispatch uses the captured private encoding, like
    // Node.js's native decoder). `write()` validates the view and stages
    // all fallible encodes before committing pending-byte state, so a
    // throwing write never leaks bytes into a later call. SharedArrayBuffer
    // views are copied once at entry (uniformly for every encoding) so the
    // host encoders always borrow non-shared memory.
    // -------------------------------------------------------------------------
    function utf8CharNeed(lead) {
        if ((lead & 0x80) === 0) return 1;
        if ((lead & 0xe0) === 0xc0) return 2;
        if ((lead & 0xf0) === 0xe0) return 3;
        if ((lead & 0xf8) === 0xf0) return 4;
        return 0;
    }

    const sdState = new makeWeakMap();

    function getSdState(self) {
        if (self === null || (typeof self !== "object" && typeof self !== "function")) return undefined;
        return weakMapGet(sdState, self);
    }

    function requireSdState(self) {
        const state = getSdState(self);
        if (state === undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_THIS", "Value of \"this\" must be of type StringDecoder");
        }
        return state;
    }

    // Node.js semantics (lib/string_decoder.js, verified against Node
    // v26): `this.encoding = normalizeEncoding(encoding)` is the first
    // operation, before unknown-encoding validation, and validation
    // reads `this.encoding` back. That single assignment reproduces
    // every receiver edge: a plain call (`this` is `undefined` in this
    // strict scope) throws "Cannot set properties of undefined
    // (setting 'encoding')", a null/primitive receiver throws the
    // matching TypeError, a frozen or non-extensible receiver throws
    // "Cannot add/assign to...", an `encoding` setter on the receiver
    // is invoked, and `StringDecoder.call(plainObject)` initializes
    // that object (the vendor test-space case). There is deliberately
    // no `instanceof`/`new.target` redirect to `new StringDecoder()`:
    // Node throws on a plain call instead of allocating an instance.
    // Unknown encodings normalize to `undefined` here (like Node's
    // internal normalize) so the assignment still lands — leaving
    // `encoding: undefined` on the receiver — before the check throws.
    function StringDecoder(encoding) {
        if (this === null || (typeof this !== "object" && typeof this !== "function")) {
            throw new makeTypeError(`Cannot set properties of ${this === null ? "null" : this === undefined ? "undefined" : typeof this} (setting 'encoding')`);
        }
        let enc;
        if (encoding === undefined || encoding === null || encoding === "") {
            enc = "utf8";
        } else if (typeof encoding !== "string") {
            enc = undefined;
        } else {
            try {
                enc = normalizeEncoding(encoding, "utf8");
            } catch (_err) {
                enc = undefined;
            }
        }
        const ownDesc = getOwnPropertyDescriptor(this, "encoding");
        let assigned;
        if (ownDesc !== undefined) {
            this.encoding = enc;
            assigned = this.encoding;
        } else {
            defineDataProp(this, "encoding", enc);
            assigned = enc;
        }
        if (assigned === undefined) {
            throw makeNodeError(makeTypeError, "ERR_UNKNOWN_ENCODING", `Unknown encoding: ${stringCoerce(encoding)}`);
        }
        // Dispatch encoding is canonicalized from the assigned value
        // (identical to `enc` for a plain data property, as on every
        // `new StringDecoder()` instance); a non-canonical accessor
        // result falls back to "utf8", matching Node's native init.
        let dispatchEnc = enc;
        if (assigned !== enc) {
            dispatchEnc = "utf8";
            if (typeof assigned === "string") {
                try {
                    dispatchEnc = normalizeEncoding(assigned, "utf8");
                } catch (_err) {
                    dispatchEnc = "utf8";
                }
            }
        }
        const state = {
            encoding: dispatchEnc,
            lastChar: new makeUint8Array(4),
            lastNeed: 0,
            lastTotal: 0,
        };
        weakMapSet(sdState, this, state);
    }

    function sdWriteBase64(state, view, enc) {
        const have = state.lastTotal - state.lastNeed;
        if (have === 0) {
            const rem = taByteLengthOf(view) % 3;
            const completeLen = taByteLengthOf(view) - rem;
            const out = completeLen === 0
                ? ""
                : host.bufferEncode(completeLen === taByteLengthOf(view) ? view : uint8ViewSlice(view, 0, completeLen), enc);
            if (rem > 0) {
                for (let i = 0; i < rem; i++) {
                    state.lastChar[i] = view[completeLen + i];
                }
            }
            state.lastTotal = rem > 0 ? 3 : 0;
            state.lastNeed = rem > 0 ? 3 - rem : 0;
            return out;
        }
        const need = 3 - have;
        if (taByteLengthOf(view) < need) {
            for (let k = 0; k < taByteLengthOf(view); k++) {
                state.lastChar[have + k] = view[k];
            }
            state.lastNeed -= taByteLengthOf(view);
            return "";
        }
        const prefix = new makeUint8Array(3);
        typedArraySet(prefix, uint8ViewSlice(state.lastChar, 0, have), 0);
        typedArraySet(prefix, uint8ViewSlice(view, 0, need), have);
        const rem = (taByteLengthOf(view) - need) % 3;
        const restLen = taByteLengthOf(view) - need - rem;
        let out = host.bufferEncode(prefix, enc);
        if (restLen > 0) {
            out += host.bufferEncode(uint8ViewSlice(view, need, taByteLengthOf(view) - rem), enc);
        }
        if (rem > 0) {
            for (let i = 0; i < rem; i++) {
                state.lastChar[i] = view[taByteLengthOf(view) - rem + i];
            }
        }
        state.lastTotal = rem > 0 ? 3 : 0;
        state.lastNeed = rem > 0 ? 3 - rem : 0;
        return out;
    }

    function sdWriteUtf16Le(state, view) {
        const callerLen = taByteLengthOf(view);
        const have = state.lastTotal - state.lastNeed;
        let prefixLen = 0;
        let data = view;
        if (have > 0) {
            prefixLen = have;
            data = new makeUint8Array(have + callerLen);
            typedArraySet(data, uint8ViewSlice(state.lastChar, 0, have), 0);
            typedArraySet(data, view, have);
        }
        // The pending 1-byte carry (have === 1: a lone odd byte; have === 3:
        // a held high surrogate plus an odd byte) is consumed FIRST,
        // combining with `view[0]` to form the completed code unit at the
        // head of `data`. The trailing high-surrogate hold check below
        // therefore applies to the REMAINING caller bytes (`view[1..]`,
        // i.e. `data[prefixLen + carryConsumed..]`) — never to the
        // original chunk length, whose parity flips when a carry exists.
        const carryConsumed = have === 1 || have === 3 ? 1 : 0;
        const remainingStart = prefixLen + carryConsumed;
        const remainingLen = callerLen - carryConsumed;
        const evenLen = taByteLengthOf(data) - (taByteLengthOf(data) % 2);
        const hasTrailing = taByteLengthOf(data) % 2 === 1;
        const trailingByte = hasTrailing ? data[taByteLengthOf(data) - 1] : 0;
        let decodeEnd = evenLen;
        const staged = new makeUint8Array(4);
        let stagedHave = 0;
        let stagedTotal = 0;
        let stagedNeed = 0;
        if (hasTrailing) {
            staged[0] = trailingByte;
            stagedHave = 1;
            stagedTotal = 2;
            stagedNeed = 1;
        }
        if (decodeEnd >= 2) {
            const lastCode = data[decodeEnd - 2] | (data[decodeEnd - 1] << 8);
            if (lastCode >= 0xd800 && lastCode <= 0xdbff) {
                const unitStart = decodeEnd - 2;
                if (prefixLen === 2 && decodeEnd === 2 && hasTrailing) {
                    // Only a held high surrogate plus one fresh byte: keep
                    // holding the surrogate alongside the pending byte.
                    staged[0] = data[0];
                    staged[1] = data[1];
                    staged[2] = trailingByte;
                    stagedHave = 3;
                    stagedTotal = 4;
                    stagedNeed = 1;
                    decodeEnd = 0;
                } else if (unitStart >= remainingStart && remainingLen % 2 === 0) {
                    // Node.js holds a trailing high surrogate only when the
                    // REMAINING caller bytes (after any 1-byte carry) are
                    // even-length and the unit came wholly from them. E.g.
                    // a 1-byte carry plus a 3-byte chunk ending in a high
                    // surrogate holds that surrogate (remaining length 2),
                    // and the next chunk's low surrogate completes it.
                    staged[0] = data[unitStart];
                    staged[1] = data[unitStart + 1];
                    if (hasTrailing) {
                        staged[2] = trailingByte;
                        stagedHave = 3;
                        stagedTotal = 4;
                        stagedNeed = 1;
                    } else {
                        stagedHave = 2;
                        stagedTotal = 4;
                        stagedNeed = 2;
                    }
                    decodeEnd -= 2;
                }
            }
        }
        let out = "";
        if (decodeEnd > 0) {
            const slice = decodeEnd === taByteLengthOf(data) ? data : uint8ViewSlice(data, 0, decodeEnd);
            if (typeof host.bufferEncodeUtf16 === "function") {
                out = host.bufferEncodeUtf16(slice);
            } else {
                for (let i = 0; i < decodeEnd; i += 2) {
                    out += stringFromCharCode(data[i] | (data[i + 1] << 8));
                }
            }
        }
        for (let i = 0; i < stagedHave; i++) {
            state.lastChar[i] = staged[i];
        }
        state.lastTotal = stagedTotal;
        state.lastNeed = stagedNeed;
        return out;
    }

    function sdWriteUtf8(state, view) {
        let out = "";
        let offset = 0;
        const pending = new makeUint8Array(4);
        let stagedTotal = state.lastTotal;
        let stagedNeed = state.lastNeed;
        let have = stagedTotal - stagedNeed;
        for (let i = 0; i < have; i++) {
            pending[i] = state.lastChar[i];
        }
        let flushed = false;
        if (stagedNeed > 0) {
            while (offset < taByteLengthOf(view) && have < stagedTotal) {
                const b = view[offset];
                if ((b & 0xc0) !== 0x80) {
                    out += host.bufferEncode(uint8ViewSlice(pending, 0, have), "utf8");
                    stagedTotal = 0;
                    stagedNeed = 0;
                    have = 0;
                    flushed = true;
                    break;
                }
                pending[have++] = b;
                stagedNeed--;
                offset++;
            }
            if (!flushed && stagedTotal > 0 && stagedNeed === 0) {
                out += host.bufferEncode(uint8ViewSlice(pending, 0, stagedTotal), "utf8");
                stagedTotal = 0;
                have = 0;
            }
        }
        if (offset < taByteLengthOf(view)) {
            const tail = offset === 0 ? view : uint8ViewSlice(view, offset);
            let end = taByteLengthOf(tail);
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
                            pending[j] = tail[leadIdx + j];
                        }
                        stagedTotal = need;
                        stagedNeed = need - back;
                        have = back;
                        end = leadIdx;
                    }
                }
            }
            if (end > 0) {
                if (end > BUFFER_CONSTANTS.MAX_STRING_LENGTH) {
                    throw makeNodeError(
                        makeError,
                        "ERR_STRING_TOO_LONG",
                        // MAX_STRING_LENGTH (536870888) in hex, without a
                        // live Number.prototype.toString dispatch.
                        "Cannot create a string longer than 0x1ffffff8 characters",
                    );
                }
                out += host.bufferEncode(end === taByteLengthOf(tail) ? tail : uint8ViewSlice(tail, 0, end), "utf8");
            }
        }
        // Commit staged pending state only after every fallible encode above
        // has succeeded.
        for (let i = 0; i < have; i++) {
            state.lastChar[i] = pending[i];
        }
        state.lastTotal = stagedTotal;
        state.lastNeed = stagedNeed;
        return out;
    }

    function sdWrite(state, buf) {
        const rawView = readViewSlice(buf);
        if (rawView === null) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "buf" argument must be an instance of Buffer, TypedArray, or DataView.${formatArgTypeReceived(buf)}`,
            );
        }
        const view = nonSharedView(rawView);
        if (taByteLengthOf(view) === 0) return "";
        const enc = state.encoding;
        if (enc === "latin1" || enc === "ascii" || enc === "hex") {
            return host.bufferEncode(view, enc);
        }
        if (enc === "base64" || enc === "base64url") {
            return sdWriteBase64(state, view, enc);
        }
        if (enc === "utf16le") {
            return sdWriteUtf16Le(state, view);
        }
        return sdWriteUtf8(state, view);
    }

    function sdEnd(state, buf) {
        let out = "";
        if (buf !== undefined) {
            out = typeof buf === "string" ? buf : sdWrite(state, buf);
        }
        const have = state.lastTotal - state.lastNeed;
        if (have > 0) {
            if (state.encoding === "base64" || state.encoding === "base64url") {
                out += host.bufferEncode(uint8ViewSlice(state.lastChar, 0, have), state.encoding);
            } else if (state.encoding === "utf16le") {
                if (have >= 2) {
                    out += stringFromCharCode(state.lastChar[0] | (state.lastChar[1] << 8));
                }
            } else if (state.encoding === "utf8") {
                // Decode the buffered bytes (Node.js FlushData), rather than
                // emitting a single replacement character: invalid prefixes
                // produce one U+FFFD per maximal invalid subsequence.
                out += host.bufferEncode(uint8ViewSlice(state.lastChar, 0, have), "utf8");
            }
            state.lastNeed = 0;
            state.lastTotal = 0;
        }
        return out;
    }

    objectDefineProperty(StringDecoder.prototype, "end", {
        value: function end(buf) {
            return sdEnd(requireSdState(this), buf);
        },
        writable: true,
        enumerable: false,
        configurable: true,
    });
    objectDefineProperty(StringDecoder.prototype, "lastChar", {
        get: function lastChar() {
            // Node.js returns a Buffer view over the pending-byte
            // storage (the vendor suite calls `.equals()` on it), not a
            // plain Uint8Array. Copy the pending bytes into a fresh
            // buffer so detaching the returned buffer cannot corrupt
            // private state, while still returning a genuine Buffer.
            const copy = new makeUint8Array(4);
            typedArraySet(copy, requireSdState(this).lastChar, 0);
            return new Buffer(taBufferOf(copy), 0, 4);
        },
        enumerable: false,
        configurable: true,
    });
    objectDefineProperty(StringDecoder.prototype, "lastNeed", {
        get: function lastNeed() {
            return requireSdState(this).lastNeed;
        },
        enumerable: false,
        configurable: true,
    });
    objectDefineProperty(StringDecoder.prototype, "lastTotal", {
        get: function lastTotal() {
            return requireSdState(this).lastTotal;
        },
        enumerable: false,
        configurable: true,
    });
    objectDefineProperty(StringDecoder.prototype, "text", {
        value: function text(buf, offset) {
            const state = requireSdState(this);
            // Node.js text() discards pending bytes before decoding.
            state.lastNeed = 0;
            state.lastTotal = 0;
            if (typeof buf === "string") {
                return offset === undefined ? buf : stringSlice(buf, offset);
            }
            const view = readViewSlice(buf);
            if (view === null) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf" argument must be an instance of Buffer or TypedArray.${formatArgTypeReceived(buf)}`,
                );
            }
            const start = offset === undefined ? 0 : offset;
            const sliced = start === 0 ? view : uint8ViewSlice(view, start);
            return sdWrite(state, sliced);
        },
        writable: true,
        enumerable: false,
        configurable: true,
    });
    objectDefineProperty(StringDecoder.prototype, "write", {
        value: function write(buf) {
            if (typeof buf === "string") return buf;
            // Argument validation precedes `this` validation (Node.js order).
            if (readViewSlice(buf) === null) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf" argument must be an instance of Buffer, TypedArray, or DataView.${formatArgTypeReceived(buf)}`,
                );
            }
            return sdWrite(requireSdState(this), buf);
        },
        writable: true,
        enumerable: false,
        configurable: true,
    });

    const stringDecoderMod = objectFreeze({ StringDecoder });
