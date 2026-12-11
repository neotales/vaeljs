// Grammar/reference provenance: @neotales/path 0.0.0, derived from
// Copyright 2018-2025 the Deno authors. MIT license.
// Independent bounded interpreter: no generated regular expression executes.
//
// MIT License
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
function createFsGlob(failure, encode, windows) {
    "use strict";
    const call = Function.prototype.call;
    const bind = method => call.bind(method);
    const push = bind(Array.prototype.push);
    const map = bind(Array.prototype.map);
    const some = bind(Array.prototype.some);
    const reduce = bind(Array.prototype.reduce);
    const join = bind(Array.prototype.join);
    const includes = bind(String.prototype.includes);
    const slice = bind(String.prototype.slice);
    const indexOf = bind(String.prototype.indexOf);
    const startsWith = bind(String.prototype.startsWith);
    const charCodeAt = bind(String.prototype.charCodeAt);
    const typedByteLength = bind(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), "byteLength").get);
    const uppercase = bind(String.prototype.toUpperCase);
    const fromCharCode = String.fromCharCode;
    const regexExec = bind(RegExp.prototype.exec);
    const hasOwn = Object.hasOwn;
    const setPrototype = Object.setPrototypeOf;
    function list() { return setPrototype([], null); }
    const NativeMap = Map;
    const NativeSet = Set;
    const mapHas = bind(Map.prototype.has);
    const mapGet = bind(Map.prototype.get);
    const mapSet = bind(Map.prototype.set);
    const setHas = bind(Set.prototype.has);
    const setAdd = bind(Set.prototype.add);
    const setForEach = bind(Set.prototype.forEach);
    const setSize = bind(Object.getOwnPropertyDescriptor(Set.prototype, "size").get);
    function singleton(value) { const set = new NativeSet(); setAdd(set, value); return set; }
    function values(set) { const result = list(); setForEach(set, value => push(result, value)); return result; }
    function parts(path) {
        const result = list();
        let start = 0;
        for (let i = 0; i <= path.length; i++) {
            if (i === path.length || path[i] === "/" || windows && path[i] === "\\") {
                if (i > start) push(result, slice(path, start, i));
                start = i + 1;
            }
        }
        return result;
    }
    const escape = windows ? "`" : "\\";
    const posix = {
        alnum: [[48, 57], [65, 90], [97, 122]],
        alpha: [[65, 90], [97, 122]],
        ascii: [[0, 127]], blank: [[9, 9], [32, 32]], cntrl: [[0, 31], [127, 127]],
        digit: [[48, 57]], graph: [[33, 126]], lower: [[97, 122]],
        // Source punct intentionally has U+2018 instead of ASCII backtick.
        print: [[32, 126]], punct: [[33, 47], [58, 64], [91, 95], [123, 126], [0x2018, 0x2018]],
        space: [[9, 13], [32, 32], [160, 160], [0x1680, 0x1680], [0x2000, 0x200a],
            [0x2028, 0x2029], [0x202f, 0x202f], [0x205f, 0x205f], [0x3000, 0x3000], [0xfeff, 0xfeff]],
        upper: [[65, 90]],
        word: [[48, 57], [65, 90], [95, 95], [97, 122]],
        xdigit: [[48, 57], [65, 70], [97, 102]],
    };
    function fold(char) {
        // ECMA Canonicalize with Unicode=false: do not fold a non-ASCII code
        // unit to ASCII; multi-unit uppercase mappings are left unchanged.
        const upper = uppercase(char);
        return upper.length !== 1 || (charCodeAt(char, 0) >= 128 && charCodeAt(upper, 0) < 128) ? char : upper;
    }
    function literal(value) {
        const nodes = list();
        for (let i = 0; i < value.length; i++) push(nodes, { kind: "char", value: value[i] });
        return nodes;
    }
    return function compile(pattern, options, budget, expansion = false) {
        if (pattern.length > 16384 || typedByteLength(encode(pattern)) > 16384) throw failure("TOO_LARGE");
        const trailing = regexExec(windows ? /[/\\]$/ : /\/$/, pattern) !== null;
        const raw = parts(pattern);
        if (raw.length > 256) throw failure("TOO_LARGE");
        let alternatives = 1;
        let nextId = 0;
        function parse(segment) {
            let offset = 0;
            let malformed = false;
            function sequence(stop, depth) {
                if (depth > 16) throw failure("TOO_LARGE");
                const nodes = list();
                while (offset < segment.length && !includes(stop, segment[offset])) {
                    const char = segment[offset++];
                    if (char === escape) {
                        if (offset === segment.length) { malformed = true; break; }
                        push(nodes, { kind: "char", value: segment[offset++] });
                    } else if (char === "{") {
                        const groups = setPrototype([sequence(",}", depth + 1)], null);
                        while (segment[offset] === ",") {
                            offset++;
                            if (++alternatives > 1024) throw failure("TOO_LARGE");
                            push(groups, sequence(",}", depth + 1));
                        }
                        if (segment[offset++] !== "}") { malformed = true; break; }
                        push(nodes, { kind: "group", groups, operator: "@" });
                    } else if (options.extended !== false && includes("?*+@!", char) && segment[offset] === "(") {
                        offset++;
                        const groups = setPrototype([sequence("|)", depth + 1)], null);
                        while (segment[offset] === "|") {
                            offset++;
                            if (++alternatives > 1024) throw failure("TOO_LARGE");
                            push(groups, sequence("|)", depth + 1));
                        }
                        if (segment[offset++] !== ")") { malformed = true; break; }
                        push(nodes, { kind: "group", groups, operator: char });
                    } else if (char === "*") push(nodes, { kind: "star" });
                    else if (char === "?") push(nodes, { kind: "any" });
                    else if (char === "[") {
                        const ranges = list();
                        let negate = false;
                        if (segment[offset] === "!") { negate = true; offset++; }
                        let closed = false;
                        while (offset < segment.length) {
                            if (segment[offset] === "]") { offset++; closed = true; break; }
                            if (slice(segment, offset, offset + 2) === "[:") {
                                const end = indexOf(segment, ":]", offset + 2);
                                const name = end < 0 ? "" : slice(segment, offset + 2, end);
                                if (!hasOwn(posix, name)) { malformed = true; break; }
                                const additions = posix[name];
                                for (let i = 0; i < additions.length; i++) push(ranges, additions[i]);
                                offset = end + 2; continue;
                            }
                            let first = segment[offset++];
                            if (first === escape && offset < segment.length) first = segment[offset++];
                            let last = first;
                            if (segment[offset] === "-" && offset + 1 < segment.length && segment[offset + 1] !== "]") {
                                offset++; last = segment[offset++];
                                if (last === escape && offset < segment.length) last = segment[offset++];
                            }
                            if (charCodeAt(first, 0) > charCodeAt(last, 0)) throw failure("INVALID_ARGUMENT");
                            push(ranges, [charCodeAt(first, 0), charCodeAt(last, 0)]);
                        }
                        if (!closed) malformed = true;
                        push(nodes, { kind: "class", ranges, negate });
                    } else push(nodes, { kind: "char", value: char });
                }
                return nodes;
            }
            let nodes = sequence("", 0);
            if (malformed) nodes = literal(segment);
            function identify(items) {
                for (let i = 0; i < items.length; i++) {
                    const node = items[i];
                    node.id = nextId++;
                    if (hasOwn(node, "groups")) for (let j = 0; j < node.groups.length; j++) identify(node.groups[j]);
                }
            }
            identify(nodes);
            return nodes;
        }
        const segments = map(raw, segment =>
            segment === "**" && options.globstar !== false ? null : parse(segment));
        // Count conceptual brace expansion products, without actually expanding.
        function branches(nodes) {
            let count = 1;
            for (let i = 0; i < nodes.length; i++) {
                const node = nodes[i];
                if (hasOwn(node, "groups")) count *= reduce(node.groups, (sum, group) => sum + branches(group), 0);
                if (count > 1024) throw failure("TOO_LARGE");
            }
            return count;
        }
        let product = 1;
        for (let i = 0; i < segments.length; i++) {
            const segment = segments[i];
            if (segment) product *= branches(segment);
            if (product > 1024) throw failure("TOO_LARGE");
        }
        const absolute = windows ? regexExec(/^(?:[a-z]:|[/\\])/i, pattern) !== null : startsWith(pattern, "/");
        function tick() { if (++budget.work > 1000000) throw failure("TOO_LARGE"); }
        function segmentMatch(nodes, input) {
            const memo = new NativeMap();
            function run(sequence, starts) {
                let positions = starts;
                for (let i = 0; i < sequence.length; i++) {
                    const node = sequence[i];
                    const next = new NativeSet();
                    setForEach(positions, start => {
                        setForEach(ends(node, start), end => { tick(); setAdd(next, end); });
                    });
                    positions = next;
                    if (!setSize(positions)) break;
                }
                return positions;
            }
            function ends(node, start) {
                const key = node.id + ":" + start;
                if (mapHas(memo, key)) return mapGet(memo, key);
                tick();
                const result = new NativeSet();
                if (node.kind === "char") {
                    if (start < input.length && (options.caseInsensitive ? fold(node.value) === fold(input[start]) : node.value === input[start])) setAdd(result, start + 1);
                } else if (node.kind === "any") {
                    if (start < input.length && !includes("\n\r\u2028\u2029", input[start])) setAdd(result, start + 1);
                } else if (node.kind === "star") {
                    for (let i = start; i <= input.length; i++) { tick(); setAdd(result, i); }
                } else if (node.kind === "class" && start < input.length) {
                    const code = charCodeAt(input, start);
                    const hit = some(node.ranges, range => {
                        const a = range[0], b = range[1];
                        if (code >= a && code <= b) return true;
                        if (!options.caseInsensitive) return false;
                        const folded = fold(input[start]);
                        // Ranges are at most 65,536 code units, charged to the
                        // same expansion budget, including case-insensitive sets.
                        for (let n = a; n <= b; n++) {
                            tick();
                            if (fold(fromCharCode(n)) === folded) return true;
                        }
                        return false;
                    });
                    if (hit !== node.negate) setAdd(result, start + 1);
                } else if (node.kind === "group") {
                    const once = position => {
                        const positions = new NativeSet();
                        for (let i = 0; i < node.groups.length; i++) {
                            setForEach(run(node.groups[i], singleton(position)), end => setAdd(positions, end));
                        }
                        return positions;
                    };
                    if (node.operator === "!") {
                        // Intentional upstream prefix-lookahead semantics.
                        if (setSize(once(start)) === 0) for (let i = start; i <= input.length; i++) { tick(); setAdd(result, i); }
                    } else {
                        if (includes("?*", node.operator)) setAdd(result, start);
                        const frontier = values(once(start));
                        for (let i = 0; i < frontier.length; i++) setAdd(result, frontier[i]);
                        if (includes("*+", node.operator)) {
                            for (let i = 0; i < frontier.length; i++) {
                                setForEach(once(frontier[i]), end => {
                                    tick();
                                    if (!setHas(result, end)) { setAdd(result, end); push(frontier, end); }
                                });
                            }
                        }
                    }
                }
                mapSet(memo, key, result);
                return result;
            }
            return setHas(run(nodes, singleton(0)), input.length);
        }
        const matchPath = function (pathname, isDirectory, prefix) {
            if (!prefix && trailing && !isDirectory) return false;
            const pathParts = parts(pathname);
            const pathAbsolute = windows ? regexExec(/^(?:[a-z]:|[/\\])/i, pathname) !== null : startsWith(pathname, "/");
            if (pathAbsolute !== absolute) return false;
            if (!pathParts.length && segments.length) push(pathParts, "");
            const memo = new NativeMap();
            function match(i, j, consumed = false) {
                tick();
                const key = i + ":" + j + ":" + consumed;
                if (mapHas(memo, key)) return mapGet(memo, key);
                let result;
                if (prefix && j === pathParts.length) result = true;
                else if (i === segments.length) result = j === pathParts.length;
                else if (segments[i] === null) {
                    // The standalone reference regex requires the separator
                    // before a terminal **. Expansion advances that segment by
                    // walking its directory root, so zero directories includes
                    // that root even without a textual terminal separator.
                    const terminalZero = !consumed && i > 0 && i === segments.length - 1 && j === pathParts.length;
                    const hasSeparator = regexExec(windows ? /[/\\]$/ : /\/$/, pathname) !== null;
                    result = (!terminalZero || expansion || hasSeparator) && match(i + 1, j) ||
                        (j < pathParts.length && match(i, j + 1, true));
                }
                else result = j < pathParts.length && segmentMatch(segments[i], pathParts[j]) && match(i + 1, j + 1);
                mapSet(memo, key, result);
                return result;
            }
            return match(0, 0);
        };
        const test = (pathname, isDirectory) => matchPath(pathname, isDirectory, false);
        test.canDescend = pathname => matchPath(pathname, true, true);
        let prefix = "";
        let allLiteral = true;
        const joiner = windows ? "\\" : "/";
        for (let i = 0; i < segments.length; i++) {
            const nodes = segments[i];
            if (!nodes || some(nodes, node => node.kind !== "char")) { allLiteral = false; break; }
            prefix += (prefix || absolute && !windows ? joiner : "") + join(map(nodes, node => node.value), "");
        }
        if (windows && regexExec(/^[a-z]:$/i, prefix) !== null) prefix += joiner;
        test.root = prefix || (absolute ? joiner : "");
        test.literal = allLiteral ? test.root : null;
        return test;
    };
}
