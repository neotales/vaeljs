    // QuickJS wire format 1: a versioned stream of tagged values and raw
    // fields. Strings use UTF-16 to preserve lone surrogates. Reference ids
    // are implicit, assigned in encounter order before visiting children.
    function createLiteCloneClasses() {
        const cap = 32 * 1024 * 1024;
        const maxDepth = 128;
        const maxReferences = 262144;
        const maxArrayLength = 1_000_000;
        const defaultViews = Symbol();
        const viewNames = ["Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array",
            "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
            "BigInt64Array", "BigUint64Array", "Float16Array", "DataView", "Buffer"];
        const tag = {
            undefined: 0, null: 1, false: 2, true: 3, number: 4, bigint: 5, string: 6,
            reference: 7, object: 8, array: 9, date: 10, regexp: 11, map: 12, set: 13,
            buffer: 14, view: 15, error: 16, transferred: 17, viewBytes: 18,
        };
        const invalid = () => { throw new RangeError("Invalid or oversized VaelJS clone data"); };
        function checkArrayKey(key, length) {
            const index = +key;
            if (key === "length" || (index >= length && index < 0xffffffff
                && (index >>> 0) === index && String(index) === key)) invalid();
        }
        const bytesOf = (value) => {
            const bytes = readViewSlice(value);
            if (bytes === null || isSharedArrayBuffer(taBufferOf(bytes))) {
                throw new TypeError("Expected a non-shared ArrayBuffer view");
            }
            return bytes;
        };

        class Serializer {
            #bytes = new makeUint8Array(256);
            #length = 0;
            #seen = new Map();
            #transfers = new Map();
            #writing = false;
            #defaultViews;

            constructor(mode) { this.#defaultViews = mode === defaultViews; }
            #reserve(size) {
                const offset = this.#length;
                const end = offset + size;
                if (end > cap) invalid();
                if (end > this.#bytes.length) {
                    const next = new makeUint8Array(Math.min(cap, Math.max(end, this.#bytes.length * 2)));
                    typedArraySet(next, this.#bytes);
                    this.#bytes = next;
                }
                this.#length = end;
                return offset;
            }
            #byte(value) {
                // Reserving can replace the backing array; take its offset
                // before evaluating the assignment's receiver.
                const offset = this.#reserve(1);
                this.#bytes[offset] = value;
            }
            #string(value) {
                this.writeUint32(value.length);
                const offset = this.#reserve(value.length * 2);
                const data = new DataView(this.#bytes.buffer);
                for (let i = 0; i < value.length; i++) {
                    data.setUint16(offset + 2 * i, bootStringCharCodeAt(value, i), true);
                }
            }
            writeHeader() { this.writeUint32(0x014c4a56); }
            writeUint32(value) {
                const offset = this.#reserve(4);
                new DataView(this.#bytes.buffer).setUint32(offset, value, true);
            }
            writeUint64(hi, lo) { this.writeUint32(hi); this.writeUint32(lo); }
            writeDouble(value) {
                const offset = this.#reserve(8);
                new DataView(this.#bytes.buffer).setFloat64(offset, value, true);
            }
            writeRawBytes(value) {
                const bytes = bytesOf(value);
                const offset = this.#reserve(taByteLengthOf(bytes));
                typedArraySet(this.#bytes, bytes, offset);
            }
            transferArrayBuffer(id, buffer) {
                if (!isRealArrayBuffer(buffer)) throw new TypeError("Expected an ArrayBuffer");
                this.#transfers.set(id >>> 0, buffer);
            }
            releaseBuffer() {
                if (this.#writing) invalid();
                const result = Buffer.from(typedArraySubarray(this.#bytes, 0, this.#length));
                this.#bytes = new makeUint8Array(256);
                this.#length = 0;
                this.#seen.clear();
                return result;
            }
            writeValue(value) {
                if (this.#writing) invalid();
                this.#writing = true;
                try {
                    this.#value(value, 0);
                    return true;
                } catch (error) {
                    // A failed write may have partially defined reference ids.
                    this.#length = 0;
                    this.#seen.clear();
                    throw error;
                } finally {
                    this.#writing = false;
                }
            }
            #value(value, depth) {
                if (depth > maxDepth) invalid();
                if (value === null) { this.#byte(tag.null); return; }
                switch (typeof value) {
                    case "undefined": this.#byte(tag.undefined); return;
                    case "boolean": this.#byte(value ? tag.true : tag.false); return;
                    case "number": this.#byte(tag.number); this.writeDouble(value); return;
                    case "bigint": this.#byte(tag.bigint); this.#string(value.toString(16)); return;
                    case "string": this.#byte(tag.string); this.#string(value); return;
                    case "object": break;
                    default: throw new TypeError("Value cannot be cloned");
                }
                const existing = this.#seen.get(value);
                if (existing !== undefined) {
                    this.#byte(tag.reference); this.writeUint32(existing); return;
                }
                if (this.#seen.size >= maxReferences) invalid();
                this.#seen.set(value, this.#seen.size);
                const write = (child) => this.#value(child, depth + 1);
                let arrayLength;
                if (arrayIsArray(value)) {
                    arrayLength = value.length;
                    if (!bootNumberIsSafeInteger(arrayLength) || arrayLength < 0 || arrayLength > maxArrayLength) invalid();
                    this.#byte(tag.array); this.writeUint32(arrayLength);
                } else if (value instanceof Date) {
                    this.#byte(tag.date); this.writeDouble(value.getTime()); return;
                } else if (value instanceof RegExp) {
                    this.#byte(tag.regexp); this.#string(value.source); this.#string(value.flags); return;
                } else if (value instanceof Map) {
                    this.#byte(tag.map); this.writeUint32(value.size);
                    for (const [key, item] of value) { write(key); write(item); }
                    return;
                } else if (value instanceof Set) {
                    this.#byte(tag.set); this.writeUint32(value.size);
                    for (const item of value) write(item);
                    return;
                } else if (isRealArrayBuffer(value)) {
                    for (const [id, buffer] of this.#transfers) {
                        if (value === buffer) {
                            this.#byte(tag.transferred); this.writeUint32(id); return;
                        }
                    }
                    const bytes = new makeUint8Array(value);
                    this.#byte(tag.buffer); this.writeUint32(bytes.length); this.writeRawBytes(bytes);
                    return;
                } else if (bootArrayBufferIsView(value)) {
                    const type = Buffer.isBuffer(value) ? "Buffer" : taTagOf(value) ?? "DataView";
                    const dataView = type === "DataView";
                    const index = viewNames.indexOf(type);
                    if (index < 0) invalid();
                    const length = dataView ? dvByteLengthOf(value) : taByteLengthOf(value);
                    if (this.#defaultViews) {
                        // Like Node's DefaultSerializer, never include bytes
                        // outside the visible view (e.g. pooled Buffer data).
                        this.#byte(tag.viewBytes); this.#byte(index);
                        this.writeUint32(length);
                        this.writeRawBytes(value);
                    } else {
                        this.#byte(tag.view); this.#byte(index);
                        this.writeUint32(dataView ? dvByteOffsetOf(value) : taByteOffsetOf(value));
                        this.writeUint32(length);
                        write(dataView ? dvBufferOf(value) : taBufferOf(value));
                    }
                    return;
                } else if (value instanceof Error) {
                    this.#byte(tag.error); this.#string(String(value.name)); this.#string(String(value.message));
                    write(typeof value.stack === "string" ? value.stack : undefined);
                    write(value.cause);
                    return;
                } else {
                    const proto = getPrototypeOf(value);
                    if (proto !== null && proto !== Object.prototype) throw new TypeError("Value cannot be cloned");
                    this.#byte(tag.object);
                }
                const keys = objectKeys(value);
                this.writeUint32(keys.length);
                for (const key of keys) {
                    if (arrayLength !== undefined) checkArrayKey(key, arrayLength);
                    this.#string(key);
                    write(value[key]);
                }
            }
        }

        function createView(name, buffer, offset, length) {
            if (!isRealArrayBuffer(buffer) || offset + length > abByteLengthOf(buffer)) invalid();
            if (name === "Buffer") return Buffer.from(buffer, offset, length);
            if (name === "DataView") return new DataView(buffer, offset, length);
            const Ctor = bootProtos.typedArrayCtors[name];
            if (!Ctor || length % Ctor.BYTES_PER_ELEMENT !== 0) invalid();
            return new Ctor(buffer, offset, length / Ctor.BYTES_PER_ELEMENT);
        }

        class Deserializer {
            #data;
            #offset = 0;
            #version = 0;
            #seen = [];
            #transfers = new Map();
            constructor(buffer) {
                const bytes = bytesOf(buffer);
                const length = taByteLengthOf(bytes);
                if (length > cap) invalid();
                const snapshot = new makeUint8Array(length);
                typedArraySet(snapshot, bytes);
                this.#data = new DataView(snapshot.buffer);
            }
            #take(size) {
                const offset = this.#offset;
                if (!numberIsInteger(size) || size < 0 || size > this.#data.byteLength - offset) invalid();
                this.#offset += size;
                return offset;
            }
            #byte() { return this.#data.getUint8(this.#take(1)); }
            #count(minimumBytes) {
                const count = this.readUint32();
                if (count > Math.floor((this.#data.byteLength - this.#offset) / minimumBytes)) invalid();
                return count;
            }
            #string() {
                const length = this.#count(2);
                const start = this.#take(2 * length);
                let result = "";
                for (let i = 0; i < length; i += 4096) {
                    const units = [];
                    for (let j = i; j < Math.min(i + 4096, length); j++) {
                        units.push(this.#data.getUint16(start + 2 * j, true));
                    }
                    result += stringFromCharCode(...units);
                }
                return result;
            }
            #readBacking(length) {
                const result = new makeUint8Array(length);
                typedArraySet(result, new makeUint8Array(this.#data.buffer, this.#take(length), length));
                return result.buffer;
            }
            readHeader() {
                if (this.readUint32() !== 0x014c4a56) invalid();
                this.#version = 1;
                return true;
            }
            getWireFormatVersion() { return this.#version; }
            readUint32() { return this.#data.getUint32(this.#take(4), true); }
            readUint64() { return [this.readUint32(), this.readUint32()]; }
            readDouble() { return this.#data.getFloat64(this.#take(8), true); }
            readRawBytes(length) {
                return Buffer.from(new makeUint8Array(this.#data.buffer, this.#take(length), length));
            }
            transferArrayBuffer(id, buffer) {
                if (!isRealArrayBuffer(buffer)) throw new TypeError("Expected an ArrayBuffer");
                this.#transfers.set(id >>> 0, buffer);
            }
            readValue() { return this.#value(0); }
            #value(depth) {
                if (depth > maxDepth) invalid();
                const type = this.#byte();
                switch (type) {
                    case tag.undefined: return undefined;
                    case tag.null: return null;
                    case tag.false: return false;
                    case tag.true: return true;
                    case tag.number: return this.readDouble();
                    case tag.string: return this.#string();
                    case tag.bigint: {
                        const digits = this.#string();
                        if (!/^-?[0-9a-f]+$/.test(digits)) invalid();
                        return digits[0] === "-" ? -BigInt("0x" + digits.slice(1)) : BigInt("0x" + digits);
                    }
                    case tag.reference: {
                        const id = this.readUint32();
                        if (id >= this.#seen.length || this.#seen[id] === undefined) invalid();
                        return this.#seen[id];
                    }
                }
                if (this.#seen.length >= maxReferences) invalid();
                const id = this.#seen.length;
                this.#seen.push(undefined);
                const save = (value) => (this.#seen[id] = value);
                const read = () => this.#value(depth + 1);
                switch (type) {
                    case tag.object:
                    case tag.array: {
                        const length = type === tag.array ? this.readUint32() : undefined;
                        if (length > maxArrayLength) invalid();
                        const result = save(length === undefined ? {} : new Array(length));
                        const count = this.#count(5);
                        for (let i = 0; i < count; i++) {
                            const key = this.#string();
                            if (length !== undefined) checkArrayKey(key, length);
                            defineDataProp(result, key, read());
                        }
                        return result;
                    }
                    case tag.date: return save(new Date(this.readDouble()));
                    case tag.regexp: return save(new RegExp(this.#string(), this.#string()));
                    case tag.map: {
                        const result = save(new Map());
                        const count = this.#count(2);
                        for (let i = 0; i < count; i++) result.set(read(), read());
                        return result;
                    }
                    case tag.set: {
                        const result = save(new Set());
                        const count = this.#count(1);
                        for (let i = 0; i < count; i++) result.add(read());
                        return result;
                    }
                    case tag.buffer: return save(this.#readBacking(this.#count(1)));
                    case tag.transferred: {
                        const buffer = this.#transfers.get(this.readUint32());
                        if (buffer === undefined) invalid();
                        return save(buffer);
                    }
                    case tag.view: {
                        const name = viewNames[this.#byte()];
                        const offset = this.readUint32();
                        const length = this.readUint32();
                        return save(createView(name, read(), offset, length));
                    }
                    case tag.viewBytes: {
                        const name = viewNames[this.#byte()];
                        const length = this.#count(1);
                        return save(createView(name, this.#readBacking(length), 0, length));
                    }
                    case tag.error: {
                        const name = this.#string();
                        const Ctor = bootProtos.cloneErrorCtors[name] ?? Error;
                        const result = save(new Ctor(this.#string()));
                        const stack = read();
                        const cause = read();
                        if (stack !== undefined) objectDefineProperty(result, "stack", { value: stack, configurable: true, writable: true });
                        if (cause !== undefined) objectDefineProperty(result, "cause", { value: cause, configurable: true, writable: true });
                        return result;
                    }
                    default: invalid();
                }
            }
        }
        class DefaultSerializer extends Serializer {
            constructor() { super(defaultViews); }
        }
        class DefaultDeserializer extends Deserializer {}
        return { Serializer, Deserializer, DefaultSerializer, DefaultDeserializer };
    }
