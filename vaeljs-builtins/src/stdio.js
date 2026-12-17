function createVaelStdio(host, MAX_BYTES) {
    const { copy: opStdioCopy, viewLength: opStdioViewLength, slice: opStdioSlice,
        write: opStdioWrite, read: opStdioRead } = host;
    const opStdioWriteBytes =
        typeof host.writeBytes === "function" ? host.writeBytes : null;
    const makeError = Error;
    const makeTypeError = TypeError;
    const defineProperty = Object.defineProperty;
    const freeze = Object.freeze;
    const getPrototypeOf = Object.getPrototypeOf;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const makeUint8Array = Uint8Array;
    const typedArraySet = Function.prototype.call.bind(Uint8Array.prototype.set);
    const typedArrayProto = getPrototypeOf(Uint8Array.prototype);
    const typedArrayBufferGet = Function.prototype.call.bind(
        getOwnPropertyDescriptor(typedArrayProto, "buffer").get,
    );
    const typedArrayByteOffsetGet = Function.prototype.call.bind(
        getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get,
    );
    const isInteger = Number.isInteger;
    const MAX_LINE_BYTES = MAX_BYTES;
    const STDIN_CHUNK = 4096;

    /**
     * Error class reported by `vael:stdio` operations, with an own `name` and
     * stable own `code`. `code` is defined rather than assigned so an inherited
     * `Object.prototype.code` accessor cannot swallow it.
     */
    class StdioError extends makeError {
        constructor(code, message) {
            super(message);
            defineProperty(this, "name", {
                __proto__: null,
                value: "StdioError",
                writable: true,
                enumerable: false,
                configurable: true,
            });
            defineProperty(this, "code", {
                __proto__: null,
                value: code,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
    }
    freeze(StdioError.prototype);
    freeze(StdioError);

    function stdioError(code, message) {
        return new StdioError(code, message);
    }

    function decodeUtf8(bytes) {
        let out = "";
        let index = 0;
        const length = bytes.length;
        while (index < length) {
            const first = bytes[index];
            if (first < 0x80) {
                out += String.fromCharCode(first);
                index += 1;
                continue;
            }
            let codePoint = 0xfffd;
            let size = 1;
            if (first >= 0xc2 && first <= 0xdf) {
                if (index + 1 < length) {
                    const second = bytes[index + 1];
                    if ((second & 0xc0) === 0x80) {
                        codePoint = ((first & 0x1f) << 6) | (second & 0x3f);
                        size = 2;
                    }
                }
            } else if (first >= 0xe0 && first <= 0xef) {
                if (index + 2 < length) {
                    const second = bytes[index + 1];
                    const third = bytes[index + 2];
                    if (
                        (second & 0xc0) === 0x80 &&
                        (third & 0xc0) === 0x80 &&
                        !(first === 0xe0 && second < 0xa0) &&
                        !(first === 0xed && second >= 0xa0)
                    ) {
                        codePoint =
                            ((first & 0x0f) << 12) |
                            ((second & 0x3f) << 6) |
                            (third & 0x3f);
                        size = 3;
                    }
                }
            } else if (first >= 0xf0 && first <= 0xf4) {
                if (index + 3 < length) {
                    const second = bytes[index + 1];
                    const third = bytes[index + 2];
                    const fourth = bytes[index + 3];
                    if (
                        (second & 0xc0) === 0x80 &&
                        (third & 0xc0) === 0x80 &&
                        (fourth & 0xc0) === 0x80 &&
                        !(first === 0xf0 && second < 0x90) &&
                        !(first === 0xf4 && second >= 0x90)
                    ) {
                        codePoint =
                            ((first & 0x07) << 18) |
                            ((second & 0x3f) << 12) |
                            ((third & 0x3f) << 6) |
                            (fourth & 0x3f);
                        size = 4;
                    }
                }
            }
            if (codePoint > 0xffff) {
                const adjusted = codePoint - 0x10000;
                out += String.fromCharCode(
                    0xd800 + (adjusted >> 10),
                    0xdc00 + (adjusted & 0x3ff),
                );
            } else {
                out += String.fromCharCode(codePoint);
            }
            index += size;
        }
        return out;
    }

    function appendValue(array, value) {
        defineProperty(array, array.length, {
            __proto__: null,
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    /**
     * Return the host result object on success, or throw the documented
     * exception. A `TypeError` result is a wrong type; everything else is a
     * `StdioError` with a stable code and a message that never includes the
     * rejected bytes.
     */
    function stdioResult(response) {
        if (response.ok) return response;
        if (response.name === "TypeError") {
            throw new makeTypeError(response.message);
        }
        throw stdioError(response.code, response.message);
    }

    /**
     * A synchronous reader over an owned snapshot of a `Uint8Array`.
     *
     * The input view is copied at construction, so mutating, detaching, or
     * resizing the caller's buffer afterwards does not change the reader.
     * `readSync` copies at most `target.byteLength` bytes and returns the count,
     * or exactly `0` at end of file. It can return less than the target holds,
     * so loop until it returns `0`. An empty target throws
     * `VAEL_STDIO_ARGUMENT` rather than returning an ambiguous zero. `close()`
     * releases the snapshot, is idempotent, and never detaches a caller's
     * buffer; reads after it throw `VAEL_STDIO_CLOSED`.
     */
    const readableToken = {};

    class Readable {
        #bytes;
        #length = 0;
        #offset = 0;
        #closed = false;
        #owned = false;

        /**
         * Copy the current byte range of `bytes` into reader-owned storage.
         *
         * @param {Uint8Array} bytes an attached view of at most MAX_BYTES
         * @throws {TypeError} when the argument count is not one or the value
         * is not a `Uint8Array`.
         * @throws {Error} with `code` `VAEL_STDIO_DETACHED` or
         * `VAEL_STDIO_LIMIT`.
         */
        constructor(bytes, source, length) {
            if (bytes === readableToken) {
                this.#bytes = source;
                this.#length = length;
                return;
            }
            if (arguments.length !== 1) {
                throw new makeTypeError("Readable takes exactly one argument");
            }
            if (typeof bytes === "string") {
                throw new makeTypeError("Readable takes a Uint8Array, not a string");
            }
            const copy = stdioResult(opStdioCopy(bytes, MAX_BYTES));
            this.#bytes = copy.value;
            this.#length = copy.length;
            this.#owned = true;
        }

        /**
         * Create a zero-copy reader over an attached `Uint8Array` without the
         * `MAX_BYTES` snapshot copy. The view is read in place, so later caller
         * mutation or detachment is visible to the reader.
         *
         * @param {Uint8Array} bytes an attached view of any length
         * @throws {TypeError} when the argument count is not one or the value
         * is not a `Uint8Array`.
         * @throws {Error} with `code` `VAEL_STDIO_DETACHED`.
         */
        static from(bytes) {
            if (arguments.length !== 1) {
                throw new makeTypeError("Readable.from takes exactly one argument");
            }
            if (typeof bytes === "string") {
                throw new makeTypeError("Readable.from takes a Uint8Array, not a string");
            }
            const length = stdioResult(opStdioViewLength(bytes)).value;
            return new Readable(readableToken, bytes, length);
        }

        /** Bytes not yet read; `0` at end of file and after `close()`. */
        get remaining() {
            return this.#closed ? 0 : this.#length - this.#offset;
        }

        /** Whether `close()` has been called. */
        get closed() {
            return this.#closed;
        }

        /**
         * Copy up to `target.byteLength` remaining bytes into `target`.
         *
         * @param {Uint8Array} target an attached, non-empty view
         * @returns {number} the bytes copied, or `0` at end of file
         * @throws {TypeError} when the argument count is not one or the value
         * is not a `Uint8Array`.
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED` (before the target is
         * validated), `VAEL_STDIO_DETACHED`, or `VAEL_STDIO_ARGUMENT` for an
         * empty target, even at end of file.
         */
        readSync(target) {
            if (arguments.length !== 1) {
                throw new makeTypeError("readSync takes exactly one argument");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            const targetLength = stdioResult(opStdioViewLength(target)).value;
            if (targetLength === 0) {
                throw stdioError("VAEL_STDIO_ARGUMENT", "readSync target must not be empty");
            }
            if (targetLength > MAX_BYTES) {
                throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
            }
            const available = this.#length - this.#offset;
            if (available === 0) return 0;
            const count = targetLength < available ? targetLength : available;
            if (this.#owned) {
                // A private snapshot's view is constructed with the captured
                // constructor and intrinsic getters, never `subarray`, so no
                // `Symbol.species` lookup or prototype hook runs and no peer
                // buffer is allocated for the copy.
                try {
                    const buffer = typedArrayBufferGet(this.#bytes);
                    const base = typedArrayByteOffsetGet(this.#bytes);
                    const source = new makeUint8Array(buffer, base + this.#offset, count);
                    typedArraySet(target, source, 0);
                    this.#offset += count;
                    return count;
                } catch {
                    // Fall through to the native range-copy op.
                }
            }
            // The native slice op copies the range. Do not use `subarray`: its
            // `Symbol.species` lookup would run user JavaScript with the
            // private snapshot buffer and allow reentrancy.
            const slice = stdioResult(opStdioSlice(this.#bytes, this.#offset, this.#offset + count));
            typedArraySet(target, slice.value, 0);
            this.#offset += slice.length;
            return slice.length;
        }

        /**
         * Copy all remaining bytes into a fresh `Uint8Array` and advance to
         * end of file. Bounded by `MAX_BYTES`.
         *
         * @returns {Uint8Array} fresh copy of the remaining bytes
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, `VAEL_STDIO_DETACHED`,
         * or `VAEL_STDIO_LIMIT` when more than `MAX_BYTES` remain.
         */
        readAll() {
            if (arguments.length !== 0) {
                throw new makeTypeError("readAll takes no arguments");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            const available = this.#length - this.#offset;
            if (available === 0) return new makeUint8Array(0);
            if (available > MAX_BYTES) {
                throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
            }
            const slice = stdioResult(
                opStdioSlice(this.#bytes, this.#offset, this.#offset + available),
            );
            this.#offset += slice.length;
            return slice.value;
        }

        /**
         * Read one UTF-8 line ending at `\n` (or end of file), advancing past
         * the line terminator. Returns `null` at end of file. Bounded by
         * `MAX_BYTES`.
         *
         * @returns {string | null} decoded line without the terminator, or `null` at EOF
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, `VAEL_STDIO_DETACHED`,
         * `VAEL_STDIO_LIMIT`, or `VAEL_STDIO_UNAVAILABLE` when no UTF-8 decoder exists.
         */
        readLine() {
            if (arguments.length !== 0) {
                throw new makeTypeError("readLine takes no arguments");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            const available = this.#length - this.#offset;
            if (available === 0) return null;
            // Scan only a bounded prefix of the unread view. A short line at the
            // start of a buffer larger than MAX_LINE_BYTES must succeed; only a
            // single line that itself exceeds the cap throws.
            const scan = available < MAX_LINE_BYTES + 1 ? available : MAX_LINE_BYTES + 1;
            let newline = -1;
            const start = this.#offset;
            for (let index = 0; index < scan; index += 1) {
                let byte;
                try {
                    byte = this.#bytes[start + index];
                } catch {
                    throw stdioError(
                        "VAEL_STDIO_DETACHED",
                        "the Uint8Array buffer is detached or out of bounds",
                    );
                }
                if (byte === 10) {
                    newline = index;
                    break;
                }
            }
            if (newline === -1 && scan > MAX_LINE_BYTES) {
                throw new RangeError(
                    "a single line exceeds the " + MAX_LINE_BYTES + "-byte limit",
                );
            }
            const lineEnd = newline === -1 ? scan : newline;
            let contentEnd = lineEnd;
            if (contentEnd > 0) {
                let previous;
                try {
                    previous = this.#bytes[start + contentEnd - 1];
                } catch {
                    throw stdioError(
                        "VAEL_STDIO_DETACHED",
                        "the Uint8Array buffer is detached or out of bounds",
                    );
                }
                if (previous === 13) contentEnd -= 1;
            }
            const advance = newline === -1 ? scan : newline + 1;
            const lineBytes = stdioResult(
                opStdioSlice(this.#bytes, start, start + contentEnd),
            ).value;
            this.#offset += advance;
            return decodeUtf8(lineBytes);
        }

        /** Release the owned snapshot. Idempotent. */
        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            if (this.#closed) return;
            this.#closed = true;
            this.#bytes = null;
            this.#length = 0;
            this.#offset = 0;
        }
    }

    // Assigned by the static block below. It is private to this shim, so user
    // code cannot construct a host-backed writer.
    let hostWritable;

    /**
     * A synchronous writer. `new Writable()` creates a memory-backed writer
     * over one coalesced, owned buffer whose capacity is bounded by MAX_BYTES;
     * empty writes retain nothing and there is no per-write record. The exported
     * `stdout` and `stderr` are host-backed writers for the current process's
     * standard streams.
     *
     * `writeSync` accepts a `Uint8Array` or a string encoded as UTF-8 and
     * returns the number of bytes accepted. A memory writer is all-or-nothing:
     * it appends the whole chunk or throws without changing the stream. A host
     * writer blocks until the operating system accepts every byte; a throw can
     * mean that a prefix was already written, and there is no retry or
     * rollback. `end()` retires the writer but keeps memory-backed content
     * readable; `close()` is terminal and releases it. Neither closes the
     * process descriptor. Both are idempotent. `stdout` and `stderr` are shared
     * per realm, so retiring one through any reference is visible through every
     * reference; `console` does not go through these objects.
     */
    class Writable {
        #kind;
        #stream;
        // Memory-backed writers keep one coalesced buffer. Its capacity is
        // bounded by MAX_BYTES and never grows because of empty writes; there
        // is no per-write record that could grow without bound.
        #buffer;
        #capacity;
        #length;
        #closed;
        #ended;

        /**
         * Create an empty memory-backed writer.
         *
         * @throws {TypeError} when any argument is supplied.
         */
        constructor() {
            if (arguments.length !== 0) {
                throw new makeTypeError("Writable takes no arguments");
            }
            this.#kind = "memory";
            this.#stream = 0;
            this.#buffer = null;
            this.#capacity = 0;
            this.#length = 0;
            this.#closed = false;
            this.#ended = false;
        }

        static {
            // A class static block can install private state, so the host
            // writers are created without exposing a factory or constructor
            // form to user code.
            hostWritable = (stream, kind) => {
                const writer = new Writable();
                writer.#stream = stream;
                writer.#kind = kind;
                return writer;
            };
        }

        /**
         * Grow the coalesced buffer to hold at least `required` bytes.
         *
         * Capacity doubles from 1 KiB, is clamped to MAX_BYTES, and is only
         * allocated when a non-empty append needs room. The old contents are
         * copied before the new buffer is installed, so a failed allocation
         * leaves the writer unchanged. `#length` never includes unused
         * capacity, and `toUint8Array` copies only the used prefix.
         */
        #reserve(required) {
            if (required <= this.#capacity) return;
            let capacity = this.#capacity === 0 ? 1024 : this.#capacity * 2;
            if (capacity < required) capacity = required;
            if (capacity > MAX_BYTES) capacity = MAX_BYTES;
            if (capacity < required) {
                throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
            }
            const buffer = new makeUint8Array(capacity);
            if (this.#length > 0) typedArraySet(buffer, this.#buffer, 0);
            this.#buffer = buffer;
            this.#capacity = capacity;
        }

        /** `"memory"`, `"stdout"`, or `"stderr"`. */
        get kind() {
            return this.#kind;
        }

        /**
         * Bytes retained by a memory writer, or `0` for a host writer, which
         * retains nothing. `0` after `close()`.
         */
        get length() {
            return this.#closed ? 0 : this.#length;
        }

        /** Whether `close()` has been called. */
        get closed() {
            return this.#closed;
        }

        /** Whether `end()` or `close()` has been called. */
        get ended() {
            return this.#ended;
        }

        /**
         * Append a chunk, or write it to the host stream.
         *
         * @param {Uint8Array | string} chunk at most MAX_BYTES as UTF-8 bytes
         * @returns {number} the bytes accepted, never a short count
         * @throws {TypeError} when the argument count is not one or the value
         * is neither a `Uint8Array` nor a string.
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, `VAEL_STDIO_ENDED`,
         * `VAEL_STDIO_DETACHED`, `VAEL_STDIO_LIMIT`, or `VAEL_STDIO_WRITE`.
         */
        writeSync(chunk) {
            if (arguments.length !== 1) {
                throw new makeTypeError("writeSync takes exactly one argument");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the writer is closed");
            }
            if (this.#ended) {
                throw stdioError("VAEL_STDIO_ENDED", "the writer has ended");
            }
            if (this.#kind !== "memory") {
                if (opStdioWriteBytes !== null && typeof chunk !== "string") {
                    const length = stdioResult(opStdioViewLength(chunk)).value;
                    if (length > MAX_BYTES) {
                        throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
                    }
                    if (length === 0) return 0;
                    return stdioResult(opStdioWriteBytes(this.#stream, chunk)).value;
                }
                return stdioResult(opStdioWrite(this.#stream, chunk)).value;
            }
            const capacity = MAX_BYTES - this.#length;
            if (typeof chunk === "string") {
                const copy = stdioResult(opStdioCopy(chunk, capacity));
                if (copy.length === 0) return 0;
                this.#reserve(this.#length + copy.length);
                typedArraySet(this.#buffer, copy.value, this.#length);
                this.#length += copy.length;
                return copy.length;
            }
            // Validate the Uint8Array without allocating an intermediate Rust
            // Vec or ArrayBuffer, then copy directly from the caller's view
            // into the coalesced buffer.
            const chunkLength = stdioResult(opStdioViewLength(chunk)).value;
            if (chunkLength === 0) return 0;
            if (chunkLength > capacity) {
                throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
            }
            this.#reserve(this.#length + chunkLength);
            typedArraySet(this.#buffer, chunk, this.#length);
            this.#length += chunkLength;
            return chunkLength;
        }

        /** Stop accepting writes. Idempotent; does not release content. */
        end() {
            if (arguments.length !== 0) {
                throw new makeTypeError("end takes no arguments");
            }
            if (this.#closed) return;
            this.#ended = true;
        }

        /**
         * Return a fresh `Uint8Array` copy of the memory-backed content. The
         * caller owns the result; changing it does not change the writer.
         *
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, or
         * `VAEL_STDIO_NOT_MEMORY` when the writer is `stdout` or `stderr`.
         */
        toUint8Array() {
            if (arguments.length !== 0) {
                throw new makeTypeError("toUint8Array takes no arguments");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the writer is closed");
            }
            if (this.#kind !== "memory") {
                throw stdioError("VAEL_STDIO_NOT_MEMORY", "the stream is not memory-backed");
            }
            if (this.#length === 0) return new makeUint8Array(0);
            // The native slice op copies only the used prefix and returns a
            // fresh caller-owned array. It does not consult species.
            return stdioResult(opStdioSlice(this.#buffer, 0, this.#length)).value;
        }

        /** Release memory-backed content and retire the writer. Idempotent. */
        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            if (this.#closed) return;
            this.#closed = true;
            this.#ended = true;
            if (this.#kind === "memory") {
                this.#buffer = null;
                this.#capacity = 0;
                this.#length = 0;
            }
        }
    }

    // The two host writers are created once per realm and shared by the
    // registry and every import. They use the current process's own standard
    // descriptors; closing one retires the wrapper and leaves the descriptor
    // open for console and for the other references to this same object.
    // Freeze the instances and their shared method dispatch; private state
    // can still change when a writer is ended or closed.
    const stdout = freeze(hostWritable(1, "stdout"));
    const stderr = freeze(hostWritable(2, "stderr"));
    freeze(Writable.prototype);

    // A frozen module object, like `chars`, `crypto`, and `age`: the properties
    // cannot be replaced, but the classes and the shared stream objects are the
    // same values every importer sees.
    const inputToken = {};
    class StandardInput {
        #closed = false;
        #buf = null;
        #bufStart = 0;
        #bufEnd = 0;
        #eof = false;

        constructor(token) {
            if (token !== inputToken) throw new makeTypeError("stdin is a shared stream");
        }

        #fill() {
            if (this.#bufStart < this.#bufEnd) return true;
            if (this.#eof) return false;
            const chunk = new makeUint8Array(STDIN_CHUNK);
            const copy = stdioResult(opStdioRead(chunk));
            if (copy.length === 0) {
                this.#eof = true;
                this.#buf = null;
                this.#bufStart = 0;
                this.#bufEnd = 0;
                return false;
            }
            this.#buf = copy.value;
            this.#bufStart = 0;
            this.#bufEnd = copy.length;
            return true;
        }

        #take(target, offset, count) {
            const source = stdioResult(
                opStdioSlice(this.#buf, this.#bufStart, this.#bufStart + count),
            ).value;
            typedArraySet(target, source, offset);
            this.#bufStart += count;
            return count;
        }

        get closed() {
            return this.#closed;
        }

        readSync(target) {
            if (arguments.length !== 1) {
                throw new makeTypeError("readSync takes exactly one argument");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            if (this.#bufStart >= this.#bufEnd) {
                // No buffered prefix: the host validates the view and reads
                // directly into it, preserving short reads and error text.
                const copy = stdioResult(opStdioRead(target));
                typedArraySet(target, copy.value, 0);
                return copy.length;
            }
            const targetLength = stdioResult(opStdioViewLength(target)).value;
            if (targetLength === 0) {
                throw stdioError("VAEL_STDIO_ARGUMENT", "readSync target must not be empty");
            }
            if (targetLength > MAX_BYTES) {
                throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
            }
            // A buffered prefix is a short read. Copy what is already buffered
            // and return immediately so a later host read cannot block or throw
            // after those bytes have been consumed.
            const available = this.#bufEnd - this.#bufStart;
            const count = available < targetLength ? available : targetLength;
            return this.#take(target, 0, count);
        }

        /**
         * Read standard input until EOF into one fresh `Uint8Array`, bounded
         * by `MAX_BYTES`. Blocks until EOF or the bound is exceeded.
         *
         * @returns {Uint8Array} fresh copy of all bytes read until EOF
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, `VAEL_STDIO_LIMIT`,
         * `VAEL_STDIO_UNAVAILABLE`, or `VAEL_STDIO_READ`.
         */
        readAll() {
            if (arguments.length !== 0) {
                throw new makeTypeError("readAll takes no arguments");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            let capacity = STDIN_CHUNK;
            let out = new makeUint8Array(capacity);
            let total = 0;
            const pushRange = (source, start, end) => {
                const count = end - start;
                if (count === 0) return;
                if (total + count > MAX_BYTES) {
                    throw stdioError("VAEL_STDIO_LIMIT", "byte data exceeds the stdio size limit");
                }
                if (total + count > capacity) {
                    let next = capacity;
                    while (next < total + count) next *= 2;
                    if (next > MAX_BYTES) next = MAX_BYTES;
                    const grown = new makeUint8Array(next);
                    if (total > 0) {
                        const prefix = stdioResult(opStdioSlice(out, 0, total)).value;
                        typedArraySet(grown, prefix, 0);
                    }
                    out = grown;
                    capacity = next;
                }
                const piece = stdioResult(opStdioSlice(source, start, end)).value;
                typedArraySet(out, piece, total);
                total += count;
            };
            while (this.#fill()) {
                pushRange(this.#buf, this.#bufStart, this.#bufEnd);
                this.#bufStart = this.#bufEnd;
            }
            if (total === capacity) return out;
            return stdioResult(opStdioSlice(out, 0, total)).value;
        }

        /**
         * Read one UTF-8 line from standard input ending at `\n` (or EOF),
         * returning `null` at EOF. Bounded by `MAX_BYTES`.
         *
         * @returns {string | null} decoded line without the terminator, or `null` at EOF
         * @throws {Error} with `code` `VAEL_STDIO_CLOSED`, `VAEL_STDIO_LIMIT`,
         * `VAEL_STDIO_UNAVAILABLE`, or `VAEL_STDIO_READ`.
         */
        readLine() {
            if (arguments.length !== 0) {
                throw new makeTypeError("readLine takes no arguments");
            }
            if (this.#closed) {
                throw stdioError("VAEL_STDIO_CLOSED", "the reader is closed");
            }
            let capacity = STDIN_CHUNK;
            let line = new makeUint8Array(capacity);
            let total = 0;
            let sawNewline = false;
            while (!sawNewline) {
                if (!this.#fill()) break;
                const available = this.#bufEnd - this.#bufStart;
                let take = available;
                for (let index = 0; index < available; index += 1) {
                    if (this.#buf[this.#bufStart + index] === 10) {
                        take = index + 1;
                        sawNewline = true;
                        break;
                    }
                }
                if (!sawNewline && total + take > MAX_LINE_BYTES) {
                    throw new RangeError(
                        "a single line exceeds the " + MAX_LINE_BYTES + "-byte limit",
                    );
                }
                if (sawNewline && total + take - 1 > MAX_LINE_BYTES) {
                    throw new RangeError(
                        "a single line exceeds the " + MAX_LINE_BYTES + "-byte limit",
                    );
                }
                if (total + take > capacity) {
                    let next = capacity;
                    while (next < total + take) next *= 2;
                    if (next > MAX_LINE_BYTES + 1) next = MAX_LINE_BYTES + 1;
                    const grown = new makeUint8Array(next);
                    if (total > 0) {
                        const prefix = stdioResult(opStdioSlice(line, 0, total)).value;
                        typedArraySet(grown, prefix, 0);
                    }
                    line = grown;
                    capacity = next;
                }
                const piece = stdioResult(
                    opStdioSlice(this.#buf, this.#bufStart, this.#bufStart + take),
                ).value;
                typedArraySet(line, piece, total);
                this.#bufStart += take;
                total += take;
            }
            if (total === 0) return null;
            let end = total;
            if (line[end - 1] === 10) end -= 1;
            if (end > 0 && line[end - 1] === 13) end -= 1;
            if (end > MAX_LINE_BYTES) {
                throw new RangeError(
                    "a single line exceeds the " + MAX_LINE_BYTES + "-byte limit",
                );
            }
            return decodeUtf8(stdioResult(opStdioSlice(line, 0, end)).value);
        }

        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            this.#closed = true;
        }
    }

    const stdin = freeze(new StandardInput(inputToken));
    freeze(StandardInput.prototype);

    return freeze({
        MAX_BYTES,
        Readable,
        Writable,
        StdioError,
        stdin,
        stdout,
        stderr,
    });

}
