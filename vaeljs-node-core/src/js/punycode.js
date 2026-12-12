    // RFC 3492, sections 6.1–6.3. Node uses the original signed 32-bit limit.
    const punycodeMod = (() => {
        const limit = 0x7fffffff;
        const base = 36;
        const threshold = (k, bias) => Math.min(26, Math.max(1, k - bias));
        const invalid = () => { throw new RangeError("Invalid input"); };
        const overflow = () => { throw new RangeError("Overflow: input needs wider integers to process"); };
        const digit = (value) => String.fromCharCode(value < 26 ? 97 + value : 22 + value);

        function adapt(delta, count, first) {
            delta = Math.floor(delta / (first ? 700 : 2));
            delta += Math.floor(delta / count);
            let k = 0;
            while (delta > 455) {
                delta = Math.floor(delta / 35);
                k += base;
            }
            return k + Math.floor(36 * delta / (delta + 38));
        }

        const ucs2 = {
            decode(input) {
                return Array.from(input, (point) => point.codePointAt(0));
            },
            encode(points) {
                return bootArrayFrom(points, (point) => String.fromCodePoint(point)).join("");
            },
        };

        function encode(input) {
            const points = ucs2.decode(input);
            const output = points.filter((point) => point < 128).map((point) => stringFromCharCode(point));
            const basic = output.length;
            if (basic) output.push("-");
            let handled = basic;
            let n = 128;
            let bias = 72;
            let delta = 0;
            while (handled < points.length) {
                let next = limit;
                for (const point of points) {
                    if (point >= n && point < next) next = point;
                }
                if (next - n > Math.floor((limit - delta) / (handled + 1))) overflow();
                delta += (next - n) * (handled + 1);
                n = next;
                for (const point of points) {
                    if (point < n && ++delta > limit) overflow();
                    if (point !== n) continue;
                    let q = delta;
                    for (let k = base; ; k += base) {
                        const t = threshold(k, bias);
                        if (q < t) break;
                        output.push(digit(t + (q - t) % (base - t)));
                        q = Math.floor((q - t) / (base - t));
                    }
                    output.push(digit(q));
                    bias = adapt(delta, ++handled, handled === basic + 1);
                    delta = 0;
                }
                delta++;
                n++;
            }
            return output.join("");
        }

        function decode(input) {
            const output = [];
            const basic = Math.max(0, input.lastIndexOf("-"));
            for (let j = 0; j < basic; j++) {
                const point = input.charCodeAt(j);
                if (point >= 128) throw new RangeError("Illegal input >= 0x80 (not a basic code point)");
                output.push(point);
            }
            let n = 128;
            let i = 0;
            let bias = 72;
            for (let index = basic ? basic + 1 : 0; index < input.length;) {
                const old = i;
                let weight = 1;
                for (let k = base; ; k += base) {
                    if (index === input.length) invalid();
                    const point = input.charCodeAt(index++);
                    const d = point >= 48 && point <= 57 ? point - 22
                        : point >= 65 && point <= 90 ? point - 65
                        : point >= 97 && point <= 122 ? point - 97 : base;
                    if (d >= base || d > Math.floor((limit - i) / weight)) overflow();
                    i += d * weight;
                    const t = threshold(k, bias);
                    if (d < t) break;
                    if (weight > Math.floor(limit / (base - t))) overflow();
                    weight *= base - t;
                }
                const count = output.length + 1;
                bias = adapt(i - old, count, old === 0);
                if (Math.floor(i / count) > limit - n) overflow();
                n += Math.floor(i / count);
                i %= count;
                output.splice(i++, 0, n);
            }
            return ucs2.encode(output);
        }

        function mapDomain(input, mapper) {
            const parts = input.split("@");
            const local = parts.length > 1 ? parts[0] + "@" : "";
            return local + (parts[1] ?? parts[0]).replace(/[.\u3002\uFF0E\uFF61]/g, ".")
                .split(".").map(mapper).join(".");
        }

        return {
            version: "2.1.0", ucs2, decode, encode,
            toASCII: (input) => mapDomain(input, (label) =>
                /[^\x00-\x7F]/.test(label) ? "xn--" + encode(label) : label),
            toUnicode: (input) => mapDomain(input, (label) =>
                label.startsWith("xn--") ? decode(label.slice(4).toLowerCase()) : label),
        };
    })();
