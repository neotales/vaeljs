    // One facade for both transports. The host owns the socket and the JS
    // side owns ordering, argument validation, events, and callback lifetime.
    const dgramMod = typeof host.dgramCreate !== "function" ? undefined : (() => {
        // Family payload caps (NDGRAM-10): 65507 for IPv4, 65527 for IPv6.
        const maxPayloadV4 = 65507;
        const maxPayloadV6 = 65527;
        // Send-queue bounds (NDGRAM-07): generous enough for Node-shaped
        // bursts (400 x 60 KiB); excess is reported asynchronously via
        // the send callback instead of throwing synchronously.
        const maxPendingBytes = 64 * 1024 * 1024;
        const maxPendingSends = 4096;
        let pendingBytes = 0;
        let pendingSends = 0;

        const fail = (code, message, ctor = makeError) => makeNodeError(ctor, code, message);
        const notRunning = () => fail("ERR_SOCKET_DGRAM_NOT_RUNNING", "UDP socket is not running");
        const closed = () => fail("EBADF", "UDP socket was closed before the operation completed");
        const invalid = (name) => fail("ERR_INVALID_ARG_TYPE", `Invalid UDP ${name}`, makeTypeError);
        const tooLarge = (limit) => fail("EMSGSIZE", `UDP datagram exceeds ${limit} bytes`, makeRangeError);
        const checkCallback = (callback) => {
            if (callback !== undefined && typeof callback !== "function") throw invalid("callback");
        };
        const checkPort = (port, bind) => {
            if (!numberIsInteger(port) || port < (bind ? 0 : 1) || port > 65535) {
                throw fail("ERR_SOCKET_BAD_PORT", "UDP port is outside the allowed range", makeRangeError);
            }
            return port;
        };
        const checkAddress = (name) => {
            if (name !== undefined && (typeof name !== "string" || name.length > 253)) {
                throw invalid("address");
            }
        };
        // NDGRAM-11: 0 is accepted and means "leave the OS default";
        // sizes >= 2^31 fail with ERR_SOCKET_BUFFER_SIZE like Node,
        // other malformed values with ERR_SOCKET_BAD_BUFFER_SIZE.
        const checkSize = (size) => {
            if (!numberIsInteger(size) || size < 0 || size > 0xffffffff) {
                throw fail("ERR_SOCKET_BAD_BUFFER_SIZE", "UDP buffer size must be a 32-bit unsigned integer", makeTypeError);
            }
            if (size >= 0x80000000) {
                throw fail("ERR_SOCKET_BUFFER_SIZE", "UDP buffer size is too large");
            }
            return size;
        };
        // NDGRAM-11: Node accepts non-integer numeric TTLs (the kernel
        // truncates via setsockopt) and reports out-of-range values as
        // EINVAL; non-numbers are ERR_INVALID_ARG_TYPE.
        const checkTTL = (ttl, min) => {
            if (typeof ttl !== "number") throw invalid("ttl");
            if (ttl !== ttl || ttl === Infinity || ttl === -Infinity || ttl < min || ttl > 255) {
                throw fail("EINVAL", `UDP TTL must be in ${min}..255`);
            }
            return ttl;
        };
        const info = (value) => ({ address: value[0], family: value[1], port: value[2] });
        // Shield internal promises so a tampered Promise[Symbol.species]
        // cannot hijack settlement (mirrors fs.js shieldFsPromise).
        const shieldDgramPromise = (promise) => {
            try {
                objectDefineProperty(promise, "constructor", { __proto__: null, value: undefined });
            } catch { /* already shielded / frozen host promise */ }
            return promise;
        };
        const thenDgram = (promise, onFulfilled, onRejected) => shieldDgramPromise(bootPromiseThen(
            shieldDgramPromise(promise), onFulfilled, onRejected,
        ));
        // Strip any IPv6 link-local scope suffix (`fe80::1%2` -> `fe80::1`)
        // before BlockList checks; BlockList has no scope concept.
        const stripScope = (address) => {
            if (typeof address !== "string") return address;
            const pct = stringIndexOf(address, "%");
            return pct === -1 ? address : stringSlice(address, 0, pct);
        };
        const isBlocked = (blockList, address, family) => blockList !== null
            && blockList.check(stripScope(address), family);
        const start = (work) => {
            void thenDgram(work, undefined, (error) => scheduleMicrotask(() => { throw error; }));
        };
        const checkRange = (offset, length, size) => {
            if (!numberIsInteger(offset) || !numberIsInteger(length)
                || offset < 0 || length < 0 || offset > size || length > size - offset) {
                throw fail("ERR_BUFFER_OUT_OF_BOUNDS", "UDP payload offset or length is outside the view", makeRangeError);
            }
        };
        function segment(value, limit) {
            if (typeof value === "string") {
                if (value.length > limit) throw tooLarge(limit);
                return toBytes(value, "utf8");
            }
            const typed = taTagOf(value) !== undefined;
            let buffer, offset, length;
            try {
                buffer = typed ? taBufferOf(value) : dvBufferOf(value);
                offset = typed ? taByteOffsetOf(value) : dvByteOffsetOf(value);
                length = typed ? taByteLengthOf(value) : dvByteLengthOf(value);
            } catch {
                throw invalid("payload");
            }
            if (isSharedArrayBuffer(buffer)) throw invalid("shared payload");
            // NDGRAM-13: a detached/transferred view reports length 0;
            // Node sends an empty datagram for it instead of throwing an
            // uncoded TypeError from the Uint8Array constructor.
            if (length === 0) return new makeUint8Array(0);
            try {
                return new makeUint8Array(buffer, offset, length);
            } catch {
                throw invalid("payload");
            }
        }
        // Returns the snapshot to send, or null when the send queue is
        // full (the caller then reports ENOBUFS asynchronously).
        function payload(message, offset, length, limit) {
            if (!arrayIsArray(message)) {
                const bytes = segment(message, limit);
                const size = taByteLengthOf(bytes);
                if (offset !== undefined) checkRange(offset, length, size);
                const count = offset === undefined ? size : length;
                if (count > limit) throw tooLarge(limit);
                if (pendingBytes + count > maxPendingBytes) return null;
                // NDGRAM-04: string payloads are already a fresh owned
                // copy from `toBytes`, so no second copy is needed when
                // the whole string is sent.
                if (offset === undefined && typeof message === "string") return bytes;
                const out = new makeUint8Array(count);
                // Use the intrinsic getters, not subarray/species or user properties.
                if (offset === undefined) {
                    typedArraySet(out, bytes);
                } else {
                    typedArraySet(out, new makeUint8Array(taBufferOf(bytes), taByteOffsetOf(bytes) + offset, count));
                }
                return out;
            }
            if (offset !== undefined) throw invalid("offset for array payload");
            const count = message.length;
            if (!numberIsInteger(count) || count < 0 || count > limit) throw tooLarge(limit);
            let total = 0;
            let head = null;
            let tail = null;
            for (let i = 0; i < count; i++) {
                const bytes = segment(ownOpt(message, i), limit);
                const size = taByteLengthOf(bytes);
                total += size;
                if (total > limit) throw tooLarge(limit);
                if (size === 0) continue;
                const entry = { bytes, size, next: null };
                if (tail === null) head = entry;
                else tail.next = entry;
                tail = entry;
            }
            if (pendingBytes + total > maxPendingBytes) return null;
            const out = new makeUint8Array(total);
            let index = 0;
            for (let entry = head; entry !== null; entry = entry.next) {
                // A later array getter may have detached an earlier view.
                if (taByteLengthOf(entry.bytes) !== entry.size) throw invalid("detached payload");
                typedArraySet(out, entry.bytes, index);
                index += entry.size;
            }
            return out;
        }
        const queueFull = () => fail("ENOBUFS", "UDP send queue is full");
        const lookupCallback = (slot) => (error, address) => {
            if (slot.finish !== null) slot.finish(error, address);
        };

        class Socket extends EventEmitter {
            #id;
            #ipv6;
            #config;
            #lookupHook;
            #unsubscribe = null;
            #closed = false;
            #closeEmitted = false;
            #refed = true;
            #bound = false;
            #binding = null;
            #remote = null;
            #connecting = false;
            #lookupWaiters = objectCreate(null);
            #nextLookup = 0;
            #pending = null;
            #head = null;
            #tail = null;
            #queuedSends = 0;
            #queuedBytes = 0;
            #receiveBlockList = null;
            #sendBlockList = null;
            #numericName = null;
            #numericAddress = null;

            constructor(typeOrOptions, callback) {
                super();
                checkCallback(callback);
                const options = typeOrOptions !== null && typeof typeOrOptions === "object"
                    ? typeOrOptions : null;
                const type = options === null ? typeOrOptions : ownOpt(options, "type");
                if (type !== "udp4" && type !== "udp6") {
                    throw fail("ERR_SOCKET_BAD_TYPE", "UDP socket type must be udp4 or udp6", makeTypeError);
                }
                const opt = (name) => options === null ? undefined : ownOpt(options, name);
                this.#ipv6 = type === "udp6";
                // NDGRAM-09: Node exposes the socket type as `socket.type`.
                this.type = type;
                const recv = opt("recvBufferSize");
                const send = opt("sendBufferSize");
                this.#config = [
                    Boolean(opt("reuseAddr")), Boolean(opt("ipv6Only")),
                    recv === undefined ? 0 : checkSize(recv), send === undefined ? 0 : checkSize(send),
                    Boolean(opt("reusePort")),
                ];
                const receiveBlockList = opt("receiveBlockList");
                if (receiveBlockList !== undefined) {
                    if (receiveBlockList === null || typeof receiveBlockList.check !== "function") {
                        throw invalid("receiveBlockList");
                    }
                    this.#receiveBlockList = receiveBlockList;
                }
                const sendBlockList = opt("sendBlockList");
                if (sendBlockList !== undefined) {
                    if (sendBlockList === null || typeof sendBlockList.check !== "function") {
                        throw invalid("sendBlockList");
                    }
                    this.#sendBlockList = sendBlockList;
                }
                this.#lookupHook = opt("lookup");
                if (this.#lookupHook !== undefined && typeof this.#lookupHook !== "function") throw invalid("lookup");
                const signal = opt("signal");
                this.#id = host.dgramCreate(this.#ipv6);
                try {
                    if (signal !== undefined) {
                        this.#unsubscribe = dgramSubscribeAbort(signal, () => this.#close());
                    }
                    if (callback !== undefined) dgramOn(this, "message", callback);
                } catch (error) {
                    host.dgramClose(this.#id);
                    if (this.#unsubscribe !== null) this.#unsubscribe();
                    throw error;
                }
            }

            #open() {
                if (this.#closed) throw notRunning();
            }

            #live() {
                if (this.#closed) throw closed();
            }

            // Not `async`: returns a shielded promise so awaiting it
            // never consults a tampered Promise[Symbol.species].
            #track(operation, deliverOnClose = false) {
                const promise = shieldDgramPromise(operation[0]);
                const token = operation[1];
                const item = { token, deliverOnClose, prev: null, next: this.#pending };
                if (this.#pending !== null) this.#pending.prev = item;
                this.#pending = item;
                const unlink = () => {
                    if (item.prev === null) this.#pending = item.next;
                    else item.prev.next = item.next;
                    if (item.next !== null) item.next.prev = item.prev;
                };
                if (!this.#refed || (this.#closed && !deliverOnClose)) host.dgramSetRef(token, false);
                return shieldDgramPromise(new Promise((resolve, reject) => {
                    thenDgram(promise,
                        (value) => { unlink(); resolve(value); },
                        (error) => { unlink(); reject(error); });
                }));
            }

            #lookup(name) {
                const expected = this.#ipv6 ? 6 : 4;
                const validate = (address) => {
                    if (typeof address !== "string" || address.length > 253 || host.dgramIpFamily(address) !== expected) {
                        throw fail("EINVAL", "UDP address does not match the socket family");
                    }
                    // NDGRAM-04: remember the last validated numeric
                    // address so repeat sends skip a redundant host call.
                    this.#numericName = address;
                    this.#numericAddress = address;
                    return address;
                };
                if (this.#lookupHook === undefined) {
                    if (this.#numericName === name && this.#numericAddress !== null) {
                        return this.#numericAddress;
                    }
                    if (host.dgramIpFamily(name) !== 0) {
                        return validate(name);
                    }
                }
                return thenDgram(new Promise((resolve, reject) => {
                    const id = ++this.#nextLookup;
                    const slot = { finish: (error, result) => {
                        slot.finish = null;
                        delete this.#lookupWaiters[id];
                        if (error !== null && error !== undefined) reject(error);
                        else if (typeof result === "string") resolve(result);
                        else reject(fail("EINVAL", "UDP lookup did not return an IP address"));
                    } };
                    const done = lookupCallback(slot);
                    this.#lookupWaiters[id] = done;
                    try {
                        if (this.#lookupHook !== undefined) {
                            reflectApplyIntrinsic(this.#lookupHook, this, [name, expected, done]);
                        } else {
                            const pending = this.#track(host.dgramLookup(this.#id, name, this.#ipv6));
                            void thenDgram(pending, (result) => done(null, result),
                                (error) => done(error ?? fail("ENOTFOUND", "UDP lookup failed")));
                        }
                    } catch (error) {
                        done(error ?? fail("ENOTFOUND", "UDP lookup failed"));
                    }
                }), validate);
            }

            #beginBind(port, name, callback) {
                // Install the shared bind promise before lookup can call guest code.
                let listener;
                const binding = thenDgram(bootPromiseResolve(), async () => {
                    try {
                        this.#live();
                        const address = name
                            ? await this.#lookup(name)
                            : (this.#ipv6 ? "::" : "0.0.0.0");
                        this.#live();
                        this.#bindNative(address, port);
                    } catch (error) {
                        if (listener !== undefined) dgramRemove(this, "listening", listener);
                        throw error;
                    } finally {
                        if (this.#binding === binding) this.#binding = null;
                    }
                    // NDGRAM-12: `listening` is delivered on the nextTick
                    // queue like `connect`/`close`, ahead of later
                    // promise reactions.
                    scheduleNextTick(() => dgramEmit(this, "listening"), []);
                });
                this.#binding = binding;
                if (callback !== undefined) listener = dgramOnce(this, "listening", callback);
                return binding;
            }

            #bindNative(address, port) {
                host.dgramBind(this.#id, address, port, this.#config);
                this.#bound = true;
                start(this.#receive());
            }

            #ensureBound() {
                return this.#binding ?? (this.#bound ? undefined : this.#beginBind(0, undefined));
            }

            #checkCanBind() {
                this.#open();
                if (this.#binding !== null || this.#bound) {
                    throw fail("ERR_SOCKET_ALREADY_BOUND", "UDP socket is already binding or bound");
                }
            }

            bind(port, name, callback) {
                this.#checkCanBind();
                if (typeof port === "function") {
                    callback = port;
                    port = undefined;
                } else if (port !== null && typeof port === "object") {
                    if (callback === undefined) callback = name;
                    name = ownOpt(port, "address");
                    port = ownOpt(port, "port");
                } else if (typeof name === "function") {
                    callback = name;
                    name = undefined;
                }
                this.#checkCanBind();
                checkCallback(callback);
                checkAddress(name);
                const work = this.#beginBind(checkPort(port === undefined ? 0 : port, true), name, callback);
                start(thenDgram(work, undefined, (error) => {
                    // An exception in a listening listener isn't a bind failure.
                    if (this.#bound) throw error;
                    if (!this.#closed) dgramEmit(this, "error", error);
                }));
                return this;
            }

            // Synchronous bind (NDGRAM-09). Node's `bindSync` takes an
            // options object (or nothing); only numeric addresses can be
            // resolved synchronously, hostnames are rejected.
            bindSync(options) {
                this.#checkCanBind();
                let port = 0;
                let name;
                if (options !== undefined) {
                    if (options === null || typeof options !== "object") {
                        throw fail("ERR_INVALID_ARG_TYPE", "The \"options\" argument must be of type object", makeTypeError);
                    }
                    name = ownOpt(options, "address");
                    port = ownOpt(options, "port") ?? 0;
                }
                this.#checkCanBind();
                checkAddress(name);
                const checkedPort = checkPort(port, true);
                let address;
                if (name === undefined) {
                    address = this.#ipv6 ? "::" : "0.0.0.0";
                } else if (host.dgramIpFamily(name) === (this.#ipv6 ? 6 : 4)) {
                    address = name;
                    this.#numericName = name;
                    this.#numericAddress = name;
                } else {
                    throw fail("EINVAL", "bindSync address must be a numeric IP address of the socket family");
                }
                this.#bindNative(address, checkedPort);
                scheduleNextTick(() => {
                    if (!this.#closed) dgramEmit(this, "listening");
                }, []);
            }

            address() {
                this.#open();
                if (!this.#bound) throw fail("EBADF", "UDP socket is not bound");
                return info(host.dgramAddress(this.#id));
            }

            async #receive() {
                while (!this.#closed) {
                    let packet;
                    try {
                        packet = await this.#track(host.dgramRecv(this.#id));
                    } catch (error) {
                        if (this.#closed) return;
                        // NDGRAM-08: a throwing `error` listener must not
                        // kill the receive loop either.
                        try {
                            dgramEmit(this, "error", error);
                        } catch (emitError) {
                            scheduleMicrotask(() => { throw emitError; });
                        }
                        // Rearm for every error except fatal handle
                        // errors, so transient native errors (interface
                        // drops, ENETUNREACH, ...) do not permanently
                        // silence an otherwise healthy socket.
                        const code = error !== null && typeof error === "object" ? ownOpt(error, "code") : undefined;
                        if (code === "EBADF" || code === "ERR_SOCKET_DGRAM_NOT_RUNNING" || code === "ENOTSOCK") return;
                        continue;
                    }
                    if (this.#closed) return;
                    const bytes = packet[0];
                    const rinfo = info(packet[1]);
                    const size = taByteLengthOf(bytes);
                    defineDataProp(rinfo, "size", size);
                    const message = new Buffer(taBufferOf(bytes), taByteOffsetOf(bytes), size);
                    // NDGRAM-08/09: a throwing `message` listener (or a
                    // throwing receiveBlockList check) is rethrown
                    // asynchronously but never disarms the loop;
                    // blocked senders are dropped silently like Node.
                    try {
                        if (isBlocked(this.#receiveBlockList, rinfo.address, rinfo.family)) {
                            continue;
                        }
                        dgramEmit(this, "message", message, rinfo);
                    } catch (emitError) {
                        scheduleMicrotask(() => { throw emitError; });
                    }
                }
            }

            send(message, ...args) {
                this.#open();
                let end = args.length;
                const callback = end > 0 && typeof args[end - 1] === "function" ? args[--end] : undefined;
                const peer = this.#remote;
                const connected = peer !== null;
                let offset, length, port, name;
                if (connected) {
                    if (end >= 2 && typeof args[0] === "number" && typeof args[1] === "number") {
                        offset = args[0];
                        length = args[1];
                        if (end > 2 && (args[2] !== undefined || args[3] !== undefined)) {
                            throw fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP socket is connected");
                        }
                    } else if (end > 2 || (end > 0 && args[0] !== undefined) || (end > 1 && args[1] !== undefined)) {
                        throw fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP socket is connected");
                    }
                } else {
                    if (end >= 3 && (typeof args[1] === "number" || end >= 4)) {
                        offset = args[0];
                        length = args[1];
                        if (!numberIsInteger(offset) || !numberIsInteger(length)) {
                            throw fail("ERR_BUFFER_OUT_OF_BOUNDS", "Invalid UDP payload offset or length", makeRangeError);
                        }
                        port = args[2];
                        name = end > 3 ? args[3] : undefined;
                    } else {
                        port = end > 0 ? args[0] : undefined;
                        name = end > 1 ? args[1] : undefined;
                    }
                    checkPort(port, false);
                    checkAddress(name);
                }
                // NDGRAM-07: queue saturation is reported through the
                // send callback (or `error` event) asynchronously,
                // never as a synchronous throw from `send()`.
                if (pendingSends >= maxPendingSends) {
                    this.#failSendAsync(callback, queueFull());
                    return;
                }
                const data = payload(message, offset, length, this.#ipv6 ? maxPayloadV6 : maxPayloadV4);
                if (data === null) {
                    this.#failSendAsync(callback, queueFull());
                    return;
                }
                // Own array getters can re-enter; recheck after reading them.
                this.#open();
                if (peer !== this.#remote) {
                    throw this.#remote === null
                        ? fail("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP peer changed before the send")
                        : fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP peer changed before the send");
                }
                const size = taByteLengthOf(data);
                if (pendingSends >= maxPendingSends || pendingBytes + size > maxPendingBytes) {
                    this.#failSendAsync(callback, queueFull());
                    return;
                }
                const job = { data, size, name, port, peer, callback, next: null, counted: true };
                pendingSends++;
                pendingBytes += size;
                this.#queuedSends++;
                this.#queuedBytes += size;
                if (this.#tail === null) this.#head = job;
                else this.#tail.next = job;
                this.#tail = job;
                if (this.#head === job) start(this.#send(job));
            }

            // Legacy alias (NDGRAM-09) with the slice-form signature:
            // `sendto(message, offset, length, port, address, callback)`.
            sendto(message, offset, length, port, address, callback) {
                return this.send(message, offset, length, port, address, callback);
            }

            #failSendAsync(callback, error) {
                scheduleMicrotask(() => this.#finishSend({ data: null, size: 0, callback }, error, undefined));
            }

            async #send(job) {
                let size, error;
                try {
                    this.#live();
                    const binding = this.#ensureBound();
                    if (binding !== undefined) await binding;
                    this.#live();
                    const lookup = job.peer !== null ? "" : this.#lookup(job.name || (this.#ipv6 ? "::1" : "127.0.0.1"));
                    const address = typeof lookup === "string" ? lookup : await lookup;
                    this.#live();
                    // Enforced for unconnected sends (resolved destination)
                    // and connected sends (live peer from job.peer[0], so
                    // rules added to the BlockList after connect() apply).
                    if (job.peer === null) {
                        if (isBlocked(this.#sendBlockList, address, this.#ipv6 ? "IPv6" : "IPv4")) {
                            throw fail("ERR_IP_BLOCKED", "UDP destination is blocked by sendBlockList");
                        }
                    } else if (isBlocked(this.#sendBlockList, job.peer[0], job.peer[1])) {
                        throw fail("ERR_IP_BLOCKED", "UDP destination is blocked by sendBlockList");
                    }
                    if (job.peer !== null && job.peer !== this.#remote) {
                        throw fail("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP peer changed before the send");
                    }
                    const result = host.dgramSend(this.#id, job.data, address, job.port ?? 0);
                    size = typeof result === "number" ? result : await this.#track(result, true);
                } catch (err) {
                    error = err ?? fail("EIO", "UDP send failed");
                }
                this.#head = job.next;
                if (this.#head === null) this.#tail = null;
                else {
                    const next = this.#head;
                    scheduleMicrotask(() => start(this.#send(next)));
                }
                // Even a synchronous syscall result is delivered asynchronously.
                scheduleMicrotask(() => this.#finishSend(job, error, size));
            }

            #finishSend(job, error, size) {
                if (job.counted) {
                    pendingSends--;
                    pendingBytes -= job.size;
                    this.#queuedSends--;
                    this.#queuedBytes -= job.size;
                }
                job.data = null;
                if (job.callback !== undefined) {
                    reflectApplyIntrinsic(job.callback, this, error === undefined ? [null, size] : [error]);
                } else if (error !== undefined && !this.#closed) {
                    dgramEmit(this, "error", error);
                }
            }

            connect(port, name, callback) {
                this.#open();
                if (this.#connecting || this.#remote !== null) {
                    throw fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP socket is already connecting or connected");
                }
                if (typeof name === "function") {
                    callback = name;
                    name = undefined;
                }
                checkCallback(callback);
                checkPort(port, false);
                checkAddress(name);
                this.#connecting = true;
                let listener;
                try {
                    if (callback !== undefined) listener = dgramOnce(this, "connect", callback);
                } catch (error) {
                    this.#connecting = false;
                    throw error;
                }
                start(this.#connect(port, name, callback, listener));
            }

            async #connect(port, name, callback, listener) {
                let error;
                try {
                    this.#live();
                    await this.#ensureBound();
                    this.#live();
                    const address = await this.#lookup(name || (this.#ipv6 ? "::1" : "127.0.0.1"));
                    this.#live();
                    if (isBlocked(this.#sendBlockList, address, this.#ipv6 ? "IPv6" : "IPv4")) {
                        throw fail("ERR_IP_BLOCKED", "UDP destination is blocked by sendBlockList");
                    }
                    this.#remote = host.dgramConnect(this.#id, address, port);
                } catch (err) {
                    error = err ?? fail("EIO", "UDP connect failed");
                } finally {
                    this.#connecting = false;
                }
                if (error === undefined) {
                    // NDGRAM-12: nextTick delivery, like Node.
                    scheduleNextTick(() => dgramEmit(this, "connect"), []);
                } else if (callback !== undefined) {
                    dgramRemove(this, "connect", listener);
                    reflectApplyIntrinsic(callback, this, [error]);
                } else if (!this.#closed) {
                    dgramEmit(this, "error", error);
                }
            }

            // Synchronous connect (NDGRAM-09); numeric addresses only.
            connectSync(port, name) {
                this.#open();
                if (this.#connecting || this.#remote !== null) {
                    throw fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP socket is already connecting or connected");
                }
                checkPort(port, false);
                checkAddress(name);
                let address;
                if (name === undefined) {
                    address = this.#ipv6 ? "::1" : "127.0.0.1";
                } else if (host.dgramIpFamily(name) === (this.#ipv6 ? 6 : 4)) {
                    address = name;
                    this.#numericName = name;
                    this.#numericAddress = name;
                } else {
                    throw fail("EINVAL", "connectSync address must be a numeric IP address of the socket family");
                }
                if (isBlocked(this.#sendBlockList, address, this.#ipv6 ? "IPv6" : "IPv4")) {
                    throw fail("ERR_IP_BLOCKED", "UDP destination is blocked by sendBlockList");
                }
                if (this.#binding !== null) throw fail("EBADF", "UDP socket is still binding");
                if (!this.#bound) this.#bindNative(this.#ipv6 ? "::" : "0.0.0.0", 0);
                this.#remote = host.dgramConnect(this.#id, address, port);
                scheduleNextTick(() => {
                    if (!this.#closed) dgramEmit(this, "connect");
                }, []);
            }

            disconnect() {
                this.#open();
                if (this.#remote === null) throw fail("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP socket is not connected");
                host.dgramDisconnect(this.#id);
                this.#remote = null;
            }

            remoteAddress() {
                this.#open();
                if (this.#remote === null) throw fail("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP socket is not connected");
                return info(this.#remote);
            }

            #close() {
                if (this.#closed) return;
                this.#closed = true;
                if (this.#unsubscribe !== null) {
                    this.#unsubscribe();
                    this.#unsubscribe = null;
                }
                host.dgramClose(this.#id);
                for (let op = this.#pending; op !== null; op = op.next) {
                    if (!op.deliverOnClose) host.dgramSetRef(op.token, false);
                }
                const ids = objectKeys(this.#lookupWaiters);
                for (let i = 0; i < ids.length; i++) this.#lookupWaiters[ids[i]](closed());
                // In-flight sends settle from the host; closing must not replace
                // a completed result. Queued sends see #closed before submitting.
                // NDGRAM-12: `close` is delivered on the nextTick queue,
                // ahead of promise reactions queued earlier in the turn.
                scheduleNextTick(() => {
                    this.#closeEmitted = true;
                    dgramEmit(this, "close");
                }, []);
            }

            close(callback) {
                this.#open();
                checkCallback(callback);
                if (callback !== undefined) dgramOnce(this, "close", callback);
                this.#close();
                return this;
            }

            [Symbol.asyncDispose]() {
                return shieldDgramPromise(new Promise((resolve) => {
                    if (this.#closeEmitted) resolve();
                    else {
                        dgramOnce(this, "close", resolve);
                        this.#close();
                    }
                }));
            }

            #setRef(refed) {
                this.#refed = refed;
                if (!this.#closed) {
                    for (let op = this.#pending; op !== null; op = op.next) host.dgramSetRef(op.token, refed);
                }
                return this;
            }

            ref() { return this.#setRef(true); }
            unref() { return this.#setRef(false); }

            #option(name, value) {
                this.#open();
                if (!this.#bound) {
                    if (name === "getRecvBufferSize" || name === "getSendBufferSize") {
                        throw fail("ERR_SOCKET_BUFFER_SIZE", "Cannot get the buffer size of an unbound UDP socket");
                    }
                    throw fail("EBADF", "UDP socket is not bound");
                }
                return host.dgramOption(this.#id, name, value);
            }

            #membership(group, iface, join) {
                this.#open();
                if (typeof group !== "string" || group.length > 253) throw invalid("multicast address");
                checkAddress(iface);
                if (!this.#bound) {
                    if (this.#binding !== null) throw fail("EBADF", "UDP socket is still binding");
                    this.#bindNative(this.#ipv6 ? "::" : "0.0.0.0", 0);
                    scheduleNextTick(() => {
                        if (!this.#closed) dgramEmit(this, "listening");
                    }, []);
                }
                host.dgramMembership(this.#id, group, iface ?? "", join);
            }

            #sourceMembership(group, iface, source, join) {
                this.#open();
                if (typeof group !== "string" || group.length > 253
                    || typeof source !== "string" || source.length > 253) {
                    throw invalid("multicast address");
                }
                checkAddress(iface);
                // Node reports an unbound socket here as EINVAL (unlike
                // plain membership, which this facade auto-binds).
                if (!this.#bound) {
                    throw fail("EINVAL", "UDP socket is not bound");
                }
                host.dgramSourceSpecificMembership(this.#id, group, iface ?? "", source, join);
            }

            setBroadcast(flag) { this.#option("broadcast", Boolean(flag) ? 1 : 0); }
            // NDGRAM-11: return the original argument (Node truncates
            // only inside setsockopt); validation runs before the bound
            // check inside `#option`, matching Node's error ordering.
            setTTL(ttl) {
                const value = checkTTL(ttl, 1);
                this.#option("ttl", mathFloor(value));
                return value;
            }
            setMulticastTTL(ttl) {
                const value = checkTTL(ttl, 0);
                this.#option("multicastTTL", mathFloor(value));
                return value;
            }
            setMulticastLoopback(flag) {
                // NDGRAM-11: Node returns the raw argument.
                this.#option("multicastLoopback", flag ? 1 : 0);
                return flag;
            }
            addMembership(group, iface) { this.#membership(group, iface, true); }
            dropMembership(group, iface) { this.#membership(group, iface, false); }
            addSourceSpecificMembership(group, iface, source) {
                this.#sourceMembership(group, iface, source, true);
            }
            dropSourceSpecificMembership(group, iface, source) {
                this.#sourceMembership(group, iface, source, false);
            }
            getRecvBufferSize() { return this.#option("getRecvBufferSize", 0); }
            getSendBufferSize() { return this.#option("getSendBufferSize", 0); }
            // NDGRAM-09: bytes / count currently queued in the JS facade.
            getSendQueueSize() { return this.#queuedBytes; }
            getSendQueueCount() { return this.#queuedSends; }
            setMulticastInterface(iface) {
                this.#open();
                let value;
                if (this.#ipv6) {
                    if (typeof iface === "number" && numberIsInteger(iface) && iface >= 0 && iface <= 0xffffffff) {
                        value = iface;
                    } else if (typeof iface === "string" && iface.length > 0) {
                        const pct = stringLastIndexOf(iface, "%");
                        const indexText = pct === -1 ? iface : stringSlice(iface, pct + 1);
                        const parsed = Number(indexText);
                        if (indexText.length === 0 || !numberIsInteger(parsed) || parsed < 0 || parsed > 0xffffffff) {
                            throw invalid("multicast interface");
                        }
                        value = parsed;
                    } else {
                        throw invalid("multicast interface");
                    }
                } else {
                    if (typeof iface !== "string") throw invalid("multicast interface");
                    // Boot-captured scanning instead of String.prototype.split
                    // (a poisoned Symbol.split must not affect parsing).
                    value = 0;
                    {
                        let startIndex = 0;
                        for (let i = 0; i < 4; i++) {
                            const isLast = i === 3;
                            const dot = isLast ? -1 : stringIndexOf(iface, ".", startIndex);
                            if (!isLast && dot === -1) throw invalid("multicast interface");
                            const part = isLast
                                ? stringSlice(iface, startIndex)
                                : stringSlice(iface, startIndex, dot);
                            if (stringIndexOf(part, ".") !== -1) throw invalid("multicast interface");
                            const octet = Number(part);
                            if (part.length === 0 || part.length > 3 || !numberIsInteger(octet) || octet < 0 || octet > 255) {
                                throw invalid("multicast interface");
                            }
                            value = (value << 8) | octet;
                            startIndex = dot + 1;
                        }
                    }
                    value = value >>> 0;
                }
                this.#option("multicastInterface", value);
            }
            setRecvBufferSize(size) {
                const value = checkSize(size);
                // NDGRAM-11: 0 is a no-op in Node, even before bind.
                if (value === 0) return;
                this.#option("setRecvBufferSize", value);
            }
            setSendBufferSize(size) {
                const value = checkSize(size);
                if (value === 0) return;
                this.#option("setSendBufferSize", value);
            }
        }

        function createSocket(typeOrOptions, callback) {
            return new Socket(typeOrOptions, callback);
        }
        return { createSocket, Socket };
    })();
