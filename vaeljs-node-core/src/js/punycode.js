    // RFC 3492, sections 6.1–6.3. Node uses the original signed 32-bit limit.
    // Every dispatch goes through boot-captured intrinsics (coreDeps /
    // bootProtos) so guest prototype tampering cannot redirect the codec.
    const punycodeMod = (() => {
        const limit = 0x7fffffff;
        // Both Bootstring loops can take quadratic work. Domain conversion
        // also checks the entire input, not just the labels it transforms.
        // Caps are separate per direction so boundary round-trips hold:
        // the encoded form of ANY accepted 4,096-code-point input can
        // far exceed the plain input length (a max-length all-ASCII
        // input gains a trailing `-`, and repeated non-ASCII points
        // each contribute several encoded characters), so `decode`
        // accepts up to MAX_DECODE_INPUT_UNITS encoded units — 8x the
        // code-point cap, well above the `4096 * 6` worst case — while
        // the DECODED output is separately capped at
        // MAX_DECODED_CODE_POINTS code points.
        const maxInput = 4096;
        const MAX_DECODE_INPUT_UNITS = 32768;
        const MAX_DECODED_CODE_POINTS = 4096;
        const maxStringUnits = maxInput * 2;
        const arrayJoin = bootProtos.arrayJoinIntrinsic;
        const stringSplit = bootProtos.stringSplitIntrinsic;
        const stringLastIndexOf = bootProtos.stringLastIndexOfIntrinsic;
        const fromCodePoint = stringFromCodePoint !== null && stringFromCodePoint !== undefined
            ? stringFromCodePoint
            : bootProtos.stringFromCodePointIntrinsic;
        // Species-free append via defineProperty (manual index loops
        // below replace Array.prototype.map/filter/slice/splice, whose
        // ArraySpeciesCreate step would consult a tamperable
        // `Array[Symbol.species]`; the captured push/join intrinsics do
        // not consult species, and defineProperty never does).
        const arrayAppend = (arr, value) => {
            objectDefineProperty(arr, arr.length, {
                value,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        };
        const hasNonAscii = (text) => {
            for (let i = 0; i < text.length; i++) {
                if (bootStringCharCodeAt(text, i) > 0x7f) return true;
            }
            return false;
        };

        function checkLength(input, cap) {
            if (typeof input !== "string") throw new TypeError("Punycode input must be a string");
            if (input.length > cap) throw new RangeError("Punycode input exceeds " + cap + " units");
        }
        const base = 36;
        const threshold = (k, bias) => mathMin(26, mathMax(1, k - bias));
        const invalid = () => { throw new RangeError("Invalid input"); };
        const overflow = () => { throw new RangeError("Overflow: input needs wider integers to process"); };
        const digit = (value) => stringFromCharCode(value < 26 ? 97 + value : 22 + value);

        function adapt(delta, count, first) {
            delta = mathFloor(delta / (first ? 700 : 2));
            delta += mathFloor(delta / count);
            let k = 0;
            while (delta > 455) {
                delta = mathFloor(delta / 35);
                k += base;
            }
            return k + mathFloor(36 * delta / (delta + 38));
        }

        function decodeCodePoints(input, cap) {
            checkLength(input, cap);
            const points = [];
            for (let index = 0; index < input.length; index++) {
                const high = bootStringCharCodeAt(input, index);
                const low = bootStringCharCodeAt(input, index + 1);
                if (high >= 0xd800 && high <= 0xdbff && low >= 0xdc00 && low <= 0xdfff) {
                    arrayAppend(points, (high - 0xd800) * 0x400 + low - 0xdc00 + 0x10000);
                    index++;
                } else arrayAppend(points, high);
            }
            return points;
        }

        // Iterable check WITHOUT a live `points[Symbol.iterator]` lookup:
        // walk the prototype chain reading own-property DESCRIPTORS, so
        // a guest-installed accessor for @@iterator is never invoked.
        function hasIteratorMethod(value) {
            let obj = value;
            while (obj !== null && obj !== undefined) {
                let desc;
                try {
                    desc = getOwnPropertyDescriptor(obj, symbolIterator);
                } catch {
                    return false;
                }
                if (desc) return typeof desc.value === "function";
                try {
                    obj = getPrototypeOf(obj);
                } catch {
                    return false;
                }
            }
            return false;
        }

        function encodeCodePoints(points) {
            const convert = (point, index) => {
                if (index >= maxInput) throw new RangeError("Punycode input exceeds 4096 units");
                // Validate here so V8 and Lite produce identical RangeError
                // text ("Invalid code point N") instead of engine-specific
                // messages. Non-number values defer to the intrinsic, which
                // throws its own TypeError/RangeError like Node.js.
                if (typeof point === "number" && (!numberIsInteger(point) || point < 0 || point > 0x10ffff)) {
                    throw new RangeError("Invalid code point " + stringCoerce(point));
                }
                return fromCodePoint(point);
            };
            // Arrays take a plain indexed path: `Array.from` would
            // perform a live `Array.prototype[Symbol.iterator]`
            // lookup on the input (guest-replaceable), so arrays are
            // converted by index `0..length` with no iterator at all.
            // Non-array iterables (`Set`, generators, custom
            // iterables) keep the captured-`Array.from` path.
            if (arrayIsArray(points)) {
                const chars = [];
                for (let index = 0; index < points.length; index++) {
                    if (index >= maxInput) throw new RangeError("Punycode input exceeds 4096 units");
                    arrayAppend(chars, convert(points[index], index));
                }
                return arrayJoin(chars, "");
            }
            if (points === null || points === undefined || !hasIteratorMethod(points)) {
                throw new TypeError("ucs2.encode input must be iterable");
            }
            const chars = bootArrayFrom(points, convert);
            return arrayJoin(chars, "");
        }

        function encode(input) {
            const points = decodeCodePoints(input, maxInput);
            // Manual basic-code-point copy (zero Symbol.species lookup,
            // unlike Array.prototype.filter/map on a tampered Array).
            const output = [];
            for (let index = 0; index < points.length; index++) {
                if (points[index] < 128) {
                    arrayAppend(output, stringFromCharCode(points[index]));
                }
            }
            const basic = output.length;
            if (basic) arrayAppend(output, "-");
            let handled = basic;
            let n = 128;
            let bias = 72;
            let delta = 0;

            // Reference RFC 3492 encoding rescans every point once per
            // distinct code point (O(n^2), seconds on Lite at the 4096 cap).
            // This Fenwick-tree walk is O(n log n) and bit-identical: rounds
            // run over distinct non-basic values in ascending order, delta
            // increments for smaller points are counted by original index
            // (interleaved exactly as the reference scan encounters them),
            // and each emitted value is encoded with the same bias input.
            const count = points.length;
            const occurrences = new makeMap();
            for (let index = 0; index < count; index++) {
                const point = points[index];
                if (point < 128) continue;
                let bucket = bootProtos.mapGetIntrinsic(occurrences, point);
                if (bucket === undefined) {
                    bucket = [];
                    bootProtos.mapSetIntrinsic(occurrences, point, bucket);
                }
                arrayAppend(bucket, index);
            }
            if (bootProtos.mapSizeGet(occurrences) === 0) return arrayJoin(output, "");

            const sorted = [];
            for (let index = 0; index < points.length; index++) {
                arrayAppend(sorted, points[index]);
            }
            bootArraySort(sorted, (a, b) => a - b);
            const distinct = [];
            for (let i = 0; i < count; i++) {
                const point = sorted[i];
                if (point >= 128 && (distinct.length === 0 || distinct[distinct.length - 1] !== point)) {
                    arrayAppend(distinct, point);
                }
            }

            const Uint32Ctor = bootProtos.typedArrayCtors.Uint32Array;
            const bit = Uint32Ctor !== null && Uint32Ctor !== undefined
                ? new Uint32Ctor(count + 2)
                : null;
            const bitPlain = bit === null ? [] : null;
            if (bitPlain !== null) {
                for (let i = 0; i < count + 2; i++) {
                    objectDefineProperty(bitPlain, i, { value: 0, writable: true, enumerable: true, configurable: true });
                }
            }
            const bitAdd = (index, deltaAdd) => {
                for (let i = index; i <= count; i += i & -i) {
                    if (bit !== null) bit[i] += deltaAdd;
                    else objectDefineProperty(bitPlain, i, { value: bitPlain[i] + deltaAdd, writable: true, enumerable: true, configurable: true });
                }
            };
            const bitSum = (index) => {
                // Count of marked points with original index < `index`.
                let sum = 0;
                for (let i = index; i > 0; i -= i & -i) {
                    sum += bit !== null ? bit[i] : bitPlain[i];
                }
                return sum;
            };
            for (let index = 0; index < count; index++) {
                if (points[index] < 128) bitAdd(index + 1, 1);
            }

            const emitDelta = (q) => {
                let remaining = q;
                for (let k = base; ; k += base) {
                    const t = threshold(k, bias);
                    if (remaining < t) break;
                    arrayAppend(output, digit(t + (remaining - t) % (base - t)));
                    remaining = mathFloor((remaining - t) / (base - t));
                }
                arrayAppend(output, digit(remaining));
            };

            for (let d = 0; d < distinct.length; d++) {
                const value = distinct[d];
                const bucket = bootProtos.mapGetIntrinsic(occurrences, value);
                if (value - n > mathFloor((limit - delta) / (handled + 1))) overflow();
                const roundStart = delta + (value - n) * (handled + 1);
                const lessTotal = handled;
                let previousIndex = -1;
                for (let e = 0; e < bucket.length; e++) {
                    const at = bucket[e];
                    let q;
                    if (e === 0) {
                        q = roundStart + bitSum(at);
                        if (q > limit) overflow();
                    } else {
                        q = bitSum(at) - bitSum(previousIndex + 1);
                    }
                    emitDelta(q);
                    handled++;
                    bias = adapt(q, handled, handled === basic + 1);
                    previousIndex = at;
                }
                delta = lessTotal - bitSum(bucket[bucket.length - 1] + 1) + 1;
                n = value + 1;
                for (let e = 0; e < bucket.length; e++) {
                    bitAdd(bucket[e] + 1, 1);
                }
            }
            return arrayJoin(output, "");
        }

        function decode(input) {
            // Separate encoded-input cap covering the worst-case
            // encoding of any accepted 4,096-code-point input, while
            // the decoded output below is capped separately at
            // MAX_DECODED_CODE_POINTS code points.
            checkLength(input, MAX_DECODE_INPUT_UNITS);
            const output = [];
            const basic = mathMax(0, stringLastIndexOf(input, "-"));
            for (let j = 0; j < basic; j++) {
                const point = bootStringCharCodeAt(input, j);
                if (point >= 128) throw new RangeError("Illegal input >= 0x80 (not a basic code point)");
                arrayAppend(output, point);
                if (output.length > MAX_DECODED_CODE_POINTS) {
                    throw new RangeError("Punycode input exceeds 4096 units");
                }
            }
            let n = 128;
            let i = 0;
            let bias = 72;
            for (let index = basic ? basic + 1 : 0; index < input.length;) {
                const old = i;
                let weight = 1;
                for (let k = base; ; k += base) {
                    if (index === input.length) invalid();
                    const point = bootStringCharCodeAt(input, index++);
                    const digitValue = point >= 48 && point <= 57 ? point - 22
                        : point >= 65 && point <= 90 ? point - 65
                        : point >= 97 && point <= 122 ? point - 97 : base;
                    if (digitValue >= base) invalid();
                    if (digitValue > mathFloor((limit - i) / weight)) overflow();
                    i += digitValue * weight;
                    const t = threshold(k, bias);
                    if (digitValue < t) break;
                    if (weight > mathFloor(limit / (base - t))) overflow();
                    weight *= base - t;
                }
                const count = output.length + 1;
                bias = adapt(i - old, count, old === 0);
                if (mathFloor(i / count) > limit - n) overflow();
                n += mathFloor(i / count);
                // Reject out-of-range code points BEFORE inserting into
                // the output array (RFC 3492 scalars are <= U+10FFFF;
                // lone-surrogate values round-trip via ucs2 as before).
                if (n > 0x10ffff) invalid();
                i %= count;
                // Manual insert at `i` (zero Symbol.species lookup,
                // unlike Array.prototype.splice's species creation).
                const insertAt = i++;
                arrayAppend(output, n);
                if (output.length > MAX_DECODED_CODE_POINTS) {
                    throw new RangeError("Punycode input exceeds 4096 units");
                }
                for (let k = output.length - 1; k > insertAt; k--) {
                    objectDefineProperty(output, k, {
                        value: output[k - 1],
                        writable: true,
                        enumerable: true,
                        configurable: true,
                    });
                }
                objectDefineProperty(output, insertAt, {
                    value: n,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            // `output` is a plain internal array, so this converts it
            // through encodeCodePoints' indexed array path — never
            // `Array.from` or a live iterator lookup.
            return encodeCodePoints(output);
        }

        function mapDomain(input, mapper) {
            // Whole-domain cap accommodates `xn--`-prefixed encoded
            // labels (per-label caps still apply inside the mapper).
            checkLength(input, maxStringUnits);
            const parts = stringSplit(input, "@");
            const local = parts.length > 1 ? parts[0] + "@" : "";
            const domain = parts.length > 1 ? parts[1] : parts[0];
            // Manual domain-separator normalization (no live regex hooks:
            // String.prototype.replace on a regex would dispatch through
            // a tamperable RegExp.prototype[Symbol.replace]).
            let normalized = "";
            const segments = [];
            let segment = "";
            for (let index = 0; index < domain.length; index++) {
                const code = bootStringCharCodeAt(domain, index);
                if (code === 0x2e || code === 0x3002 || code === 0xff0e || code === 0xff61) {
                    arrayAppend(segments, segment);
                    segment = "";
                } else {
                    segment += stringSlice(domain, index, index + 1);
                }
            }
            arrayAppend(segments, segment);
            normalized = segments;
            // Manual label mapping (zero Symbol.species lookup).
            const mapped = [];
            for (let index = 0; index < normalized.length; index++) {
                arrayAppend(mapped, mapper(normalized[index]));
            }
            return local + arrayJoin(mapped, ".");
        }

        return {
            version: "2.1.0", ucs2: { decode: (input) => decodeCodePoints(input, maxStringUnits), encode: encodeCodePoints }, decode, encode,
            toASCII: (input) => mapDomain(input, (label) =>
                hasNonAscii(label) ? "xn--" + encode(label) : label),
            toUnicode: (input) => mapDomain(input, (label) =>
                stringStartsWith(label, "xn--") ? decode(stringToLowerCase(stringSlice(label, 4))) : label),
        };
    })();
