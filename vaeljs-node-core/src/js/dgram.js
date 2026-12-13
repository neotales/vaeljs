    // One facade for both transports. The host owns the socket and the JS
    // side owns ordering, argument validation, events, and callback lifetime.
    const dgramMod = typeof host.dgramCreate !== "function" ? undefined : (() => {
        const maxPayload = 65507;
        const maxPendingBytes = 8 * 1024 * 1024;
        const maxPendingSends = 256;
        let pendingBytes = 0;
        let pendingSends = 0;

        const fail = (code, message, ctor = makeError) => makeNodeError(ctor, code, message);
        const notRunning = () => fail("ERR_SOCKET_DGRAM_NOT_RUNNING", "UDP socket is not running");
        const closed = () => fail("EBADF", "UDP socket was closed before the operation completed");
        const invalid = (name) => fail("ERR_INVALID_ARG_TYPE", `Invalid UDP ${name}`, makeTypeError);
        const tooLarge = () => fail("EMSGSIZE", "UDP datagram exceeds 65507 bytes", makeRangeError);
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
        const checkSize = (size) => {
            if (!numberIsInteger(size) || size < 1 || size > 0x7fffffff) {
                throw fail("ERR_SOCKET_BAD_BUFFER_SIZE", "UDP buffer size must be a positive 32-bit integer", makeRangeError);
            }
            return size;
        };
        const checkTTL = (ttl, min) => {
            if (!numberIsInteger(ttl) || ttl < min || ttl > 255) {
                throw fail("ERR_OUT_OF_RANGE", `UDP TTL must be in ${min}..255`, makeRangeError);
            }
            return ttl;
        };
        const info = (value) => ({ address: value[0], family: value[1], port: value[2] });
        const start = (work) => {
            void bootPromiseThen(work, undefined, (error) => scheduleMicrotask(() => { throw error; }));
        };
        const checkRange = (offset, length, size) => {
            if (!numberIsInteger(offset) || !numberIsInteger(length)
                || offset < 0 || length < 0 || offset > size || length > size - offset) {
                throw fail("ERR_BUFFER_OUT_OF_BOUNDS", "UDP payload offset or length is outside the view", makeRangeError);
            }
        };
        function segment(value) {
            if (typeof value === "string") {
                if (value.length > maxPayload) throw tooLarge();
                return toBytes(value, "utf8");
            }
            const typed = taTagOf(value) !== undefined;
            let buffer;
            try {
                buffer = typed ? taBufferOf(value) : dvBufferOf(value);
            } catch {
                throw invalid("payload");
            }
            if (isSharedArrayBuffer(buffer)) throw invalid("shared payload");
            return new makeUint8Array(buffer,
                typed ? taByteOffsetOf(value) : dvByteOffsetOf(value),
                typed ? taByteLengthOf(value) : dvByteLengthOf(value));
        }
        function payload(message, offset, length) {
            if (!arrayIsArray(message)) {
                const bytes = segment(message);
                const size = taByteLengthOf(bytes);
                if (offset !== undefined) checkRange(offset, length, size);
                const count = offset === undefined ? size : length;
                if (count > maxPayload) throw tooLarge();
                if (pendingBytes + count > maxPendingBytes) throw queueFull();
                const out = new makeUint8Array(count);
                // Use the intrinsic getters, not subarray/species or user properties.
                typedArraySet(out, new makeUint8Array(taBufferOf(bytes), taByteOffsetOf(bytes) + (offset ?? 0), count));
                return out;
            }
            if (offset !== undefined) throw invalid("offset for array payload");
            const count = message.length;
            if (!numberIsInteger(count) || count < 0 || count > maxPayload) throw tooLarge();
            let total = 0;
            let head = null;
            let tail = null;
            for (let i = 0; i < count; i++) {
                const bytes = segment(ownOpt(message, i));
                const size = taByteLengthOf(bytes);
                total += size;
                if (total > maxPayload) throw tooLarge();
                if (size === 0) continue;
                const entry = { bytes, size, next: null };
                if (tail === null) head = entry;
                else tail.next = entry;
                tail = entry;
            }
            if (pendingBytes + total > maxPendingBytes) throw queueFull();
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
                const recv = opt("recvBufferSize");
                const send = opt("sendBufferSize");
                this.#config = [
                    Boolean(opt("reuseAddr")), Boolean(opt("ipv6Only")),
                    recv === undefined ? 0 : checkSize(recv), send === undefined ? 0 : checkSize(send),
                ];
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

            async #track(operation, deliverOnClose = false) {
                const promise = operation[0];
                const token = operation[1];
                const item = { token, deliverOnClose, prev: null, next: this.#pending };
                if (this.#pending !== null) this.#pending.prev = item;
                this.#pending = item;
                try {
                    if (!this.#refed || (this.#closed && !deliverOnClose)) host.dgramSetRef(token, false);
                    return await promise;
                } finally {
                    if (item.prev === null) this.#pending = item.next;
                    else item.prev.next = item.next;
                    if (item.next !== null) item.next.prev = item.prev;
                }
            }

            #lookup(name) {
                const expected = this.#ipv6 ? 6 : 4;
                const validate = (address) => {
                    if (typeof address !== "string" || address.length > 253 || host.dgramIpFamily(address) !== expected) {
                        throw fail("EINVAL", "UDP address does not match the socket family");
                    }
                    return address;
                };
                if (this.#lookupHook === undefined && host.dgramIpFamily(name) !== 0) {
                    return validate(name);
                }
                return bootPromiseThen(new Promise((resolve, reject) => {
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
                            void bootPromiseThen(pending, (result) => done(null, result),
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
                const binding = bootPromiseThen(bootPromiseResolve(), async () => {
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
                    dgramEmit(this, "listening");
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
                start(bootPromiseThen(work, undefined, (error) => {
                    // An exception in a listening listener isn't a bind failure.
                    if (this.#bound) throw error;
                    if (!this.#closed) dgramEmit(this, "error", error);
                }));
                return this;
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
                        dgramEmit(this, "error", error);
                        // Socket errors can be persistent; rearm only after
                        // transient datagram errors that leave the socket usable.
                        if (error.code !== "ECONNREFUSED" && error.code !== "ECONNRESET"
                            && error.code !== "ENOBUFS" && error.code !== "EMSGSIZE") return;
                        continue;
                    }
                    if (this.#closed) return;
                    const bytes = packet[0];
                    const rinfo = info(packet[1]);
                    const size = taByteLengthOf(bytes);
                    defineDataProp(rinfo, "size", size);
                    const message = new Buffer(taBufferOf(bytes), taByteOffsetOf(bytes), size);
                    dgramEmit(this, "message", message, rinfo);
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
                if (pendingSends >= maxPendingSends) throw queueFull();
                const data = payload(message, offset, length);
                // Own array getters can re-enter; recheck after reading them.
                this.#open();
                if (peer !== this.#remote) {
                    throw this.#remote === null
                        ? fail("ERR_SOCKET_DGRAM_NOT_CONNECTED", "UDP peer changed before the send")
                        : fail("ERR_SOCKET_DGRAM_IS_CONNECTED", "UDP peer changed before the send");
                }
                const size = taByteLengthOf(data);
                if (pendingSends >= maxPendingSends || pendingBytes + size > maxPendingBytes) throw queueFull();
                const job = { data, size, name, port, peer, callback, next: null };
                pendingSends++;
                pendingBytes += size;
                if (this.#tail === null) this.#head = job;
                else this.#tail.next = job;
                this.#tail = job;
                if (this.#head === job) start(this.#send(job));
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
                pendingSends--;
                pendingBytes -= job.size;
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
                    this.#remote = host.dgramConnect(this.#id, address, port);
                } catch (err) {
                    error = err ?? fail("EIO", "UDP connect failed");
                } finally {
                    this.#connecting = false;
                }
                if (error === undefined) {
                    dgramEmit(this, "connect");
                } else if (callback !== undefined) {
                    dgramRemove(this, "connect", listener);
                    reflectApplyIntrinsic(callback, this, [error]);
                } else if (!this.#closed) {
                    dgramEmit(this, "error", error);
                }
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
                scheduleMicrotask(() => {
                    this.#closeEmitted = true;
                    dgramEmit(this, "close");
                });
            }

            close(callback) {
                this.#open();
                checkCallback(callback);
                if (callback !== undefined) dgramOnce(this, "close", callback);
                this.#close();
                return this;
            }

            [Symbol.asyncDispose]() {
                return new Promise((resolve) => {
                    if (this.#closeEmitted) resolve();
                    else {
                        dgramOnce(this, "close", resolve);
                        this.#close();
                    }
                });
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
                    scheduleMicrotask(() => {
                        if (!this.#closed) dgramEmit(this, "listening");
                    });
                }
                host.dgramMembership(this.#id, group, iface ?? "", join);
            }

            setBroadcast(flag) { this.#option("broadcast", Boolean(flag) ? 1 : 0); }
            setTTL(ttl) { return this.#option("ttl", checkTTL(ttl, 1)); }
            setMulticastTTL(ttl) { return this.#option("multicastTTL", checkTTL(ttl, 0)); }
            setMulticastLoopback(flag) {
                const enabled = Boolean(flag);
                this.#option("multicastLoopback", enabled ? 1 : 0);
                return enabled;
            }
            addMembership(group, iface) { this.#membership(group, iface, true); }
            dropMembership(group, iface) { this.#membership(group, iface, false); }
            getRecvBufferSize() { return this.#option("getRecvBufferSize", 0); }
            getSendBufferSize() { return this.#option("getSendBufferSize", 0); }
            setRecvBufferSize(size) { this.#option("setRecvBufferSize", checkSize(size)); }
            setSendBufferSize(size) { this.#option("setSendBufferSize", checkSize(size)); }
        }

        function createSocket(typeOrOptions, callback) {
            return new Socket(typeOrOptions, callback);
        }
        return { createSocket, Socket };
    })();
