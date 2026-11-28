    // -------------------------------------------------------------------------
    // node:perf_hooks (Shared: V8 & Lite; monitorEventLoopDelay V8-only)
    // -------------------------------------------------------------------------
    const MAX_PERF_ENTRIES = 10000;
    const perfOriginNanos = BigInt(host.processHrtimeNanos());
    const perfTimeOrigin = Date.now();
    const perfEntries = [];
    const perfObservers = new Set();

    function perfNowMs() {
        return Number(BigInt(host.processHrtimeNanos()) - perfOriginNanos) / 1e6;
    }

    class PerformanceEntry {
        constructor(name, entryType, startTime, duration, detail) {
            this.name = name;
            this.entryType = entryType;
            this.startTime = startTime;
            this.duration = duration;
            if (detail !== undefined) {
                this.detail = detail;
            }
        }

        toJSON() {
            const out = {
                name: this.name,
                entryType: this.entryType,
                startTime: this.startTime,
                duration: this.duration,
            };
            if (this.detail !== undefined) {
                out.detail = this.detail;
            }
            return out;
        }
    }

    class PerformanceMark extends PerformanceEntry {
        constructor(name, options) {
            const opts = options && typeof options === "object" ? options : {};
            const startTime = opts.startTime !== undefined ? Number(opts.startTime) : perfNowMs();
            if (!numberIsFinite(startTime) || startTime < 0) {
                throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "startTime must be a non-negative finite number");
            }
            super(String(name), "mark", startTime, 0, ownOpt(opts, "detail"));
        }
    }

    class PerformanceMeasure extends PerformanceEntry {
        constructor(name, startTime, duration, detail) {
            super(String(name), "measure", startTime, duration, detail);
        }
    }

    class PerformanceObserverEntryList {
        constructor(entries) {
            this._entries = entries.slice();
        }

        getEntries() {
            return this._entries.slice();
        }

        getEntriesByType(type) {
            const t = String(type);
            return this._entries.filter((e) => e.entryType === t);
        }

        getEntriesByName(name, type) {
            const n = String(name);
            const t = type !== undefined ? String(type) : null;
            return this._entries.filter((e) => e.name === n && (t === null || e.entryType === t));
        }
    }

    const PERF_SUPPORTED_ENTRY_TYPES = Object.freeze([
        "mark",
        "measure",
        "function",
        "gc",
        "http",
        "http2",
        "net",
        "dns",
    ]);

    class PerformanceObserver {
        constructor(callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"callback\" argument must be of type function",
                );
            }
            this._callback = callback;
            this._entryTypes = new Set();
            this._buffer = [];
            this._scheduled = false;
            this._connected = false;
        }

        static get supportedEntryTypes() {
            return PERF_SUPPORTED_ENTRY_TYPES;
        }

        observe(options) {
            if (!options || typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const entryTypes = ownOpt(options, "entryTypes");
            const type = ownOpt(options, "type");
            if (entryTypes !== undefined && type !== undefined) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Cannot specify both entryTypes and type");
            }
            if (arrayIsArray(entryTypes)) {
                if (entryTypes.length === 0) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "entryTypes must not be empty");
                }
                this._entryTypes = new Set(entryTypes.map(String));
            } else if (typeof type === "string") {
                this._entryTypes.add(type);
                if (ownOpt(options, "buffered")) {
                    const matched = perfEntries.filter((e) => e.entryType === type);
                    if (matched.length > 0) {
                        this._enqueue(matched);
                    }
                }
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.entryTypes or options.type is required");
            }
            this._connected = true;
            perfObservers.add(this);
        }

        disconnect() {
            this._connected = false;
            this._entryTypes.clear();
            this._buffer.length = 0;
            perfObservers.delete(this);
        }

        takeRecords() {
            const out = this._buffer.slice();
            this._buffer.length = 0;
            return out;
        }

        _enqueue(entries) {
            for (let i = 0; i < entries.length; i++) {
                this._buffer.push(entries[i]);
            }
            if (!this._scheduled && this._buffer.length > 0) {
                this._scheduled = true;
                scheduleMicrotask(() => {
                    this._scheduled = false;
                    if (!this._connected || this._buffer.length === 0) return;
                    const batch = this._buffer.slice();
                    this._buffer.length = 0;
                    this._callback(new PerformanceObserverEntryList(batch), this);
                });
            }
        }
    }

    function recordPerfEntry(entry) {
        if (perfEntries.length >= MAX_PERF_ENTRIES) {
            perfEntries.shift();
        }
        perfEntries.push(entry);
        for (const obs of perfObservers) {
            if (obs._entryTypes.has(entry.entryType)) {
                obs._enqueue([entry]);
            }
        }
    }

    function resolveMarkTimestamp(markOrTime) {
        if (typeof markOrTime === "number") {
            if (!numberIsFinite(markOrTime) || markOrTime < 0) {
                throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "Timestamp must be a non-negative finite number");
            }
            return markOrTime;
        }
        const name = String(markOrTime);
        if (name === "navigation") return 0;
        for (let i = perfEntries.length - 1; i >= 0; i--) {
            if (perfEntries[i].entryType === "mark" && perfEntries[i].name === name) {
                return perfEntries[i].startTime;
            }
        }
        throw makeNodeError(makeError, "ERR_INVALID_PERFORMANCE_MARK", `The "${name}" performance mark has not been set`);
    }

    const performanceObj = Object.freeze({
        now() {
            return perfNowMs();
        },
        get timeOrigin() {
            return perfTimeOrigin;
        },
        mark(name, options) {
            const entry = new PerformanceMark(name, options);
            recordPerfEntry(entry);
            return entry;
        },
        measure(name, startOrOptions, endMark) {
            let startTime = 0;
            let endTime;
            let detail;
            let duration;

            if (startOrOptions && typeof startOrOptions === "object") {
                const opts = startOrOptions;
                detail = ownOpt(opts, "detail");
                const optStart = ownOpt(opts, "start");
                const optEnd = ownOpt(opts, "end");
                const optDuration = ownOpt(opts, "duration");
                if (optStart === undefined && optEnd === undefined) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "measure options require start or end");
                }
                if (optStart !== undefined && optEnd !== undefined && optDuration !== undefined) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Cannot specify start, end, and duration simultaneously");
                }
                if (optStart !== undefined && optEnd !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    endTime = resolveMarkTimestamp(optEnd);
                    duration = endTime - startTime;
                } else if (optStart !== undefined && optDuration !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    duration = Number(optDuration);
                } else if (optEnd !== undefined && optDuration !== undefined) {
                    endTime = resolveMarkTimestamp(optEnd);
                    duration = Number(optDuration);
                    startTime = endTime - duration;
                } else if (optStart !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    duration = perfNowMs() - startTime;
                } else {
                    endTime = resolveMarkTimestamp(optEnd);
                    duration = endTime;
                }
            } else {
                startTime = startOrOptions === undefined ? 0 : resolveMarkTimestamp(startOrOptions);
                endTime = endMark === undefined ? perfNowMs() : resolveMarkTimestamp(endMark);
                duration = endTime - startTime;
            }

            const entry = new PerformanceMeasure(name, startTime, duration, detail);
            recordPerfEntry(entry);
            return entry;
        },
        getEntries() {
            return perfEntries.slice();
        },
        getEntriesByType(type) {
            const t = String(type);
            return perfEntries.filter((e) => e.entryType === t);
        },
        getEntriesByName(name, type) {
            const n = String(name);
            const t = type !== undefined ? String(type) : null;
            return perfEntries.filter((e) => e.name === n && (t === null || e.entryType === t));
        },
        clearMarks(name) {
            if (name === undefined) {
                for (let i = perfEntries.length - 1; i >= 0; i--) {
                    if (perfEntries[i].entryType === "mark") perfEntries.splice(i, 1);
                }
            } else {
                const n = String(name);
                for (let i = perfEntries.length - 1; i >= 0; i--) {
                    if (perfEntries[i].entryType === "mark" && perfEntries[i].name === n) {
                        perfEntries.splice(i, 1);
                    }
                }
            }
        },
        clearMeasures(name) {
            if (name === undefined) {
                for (let i = perfEntries.length - 1; i >= 0; i--) {
                    if (perfEntries[i].entryType === "measure") perfEntries.splice(i, 1);
                }
            } else {
                const n = String(name);
                for (let i = perfEntries.length - 1; i >= 0; i--) {
                    if (perfEntries[i].entryType === "measure" && perfEntries[i].name === n) {
                        perfEntries.splice(i, 1);
                    }
                }
            }
        },
        clearResourceTimings() {},
        timerify(fn) {
            if (typeof fn !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
            }
            return function timerified(...args) {
                const start = perfNowMs();
                let res;
                try {
                    res = fn.apply(this, args);
                } finally {
                    const duration = perfNowMs() - start;
                    recordPerfEntry(new PerformanceEntry(fn.name || "(anonymous)", "function", start, duration));
                }
                return res;
            };
        },
        eventLoopUtilization() {
            return { idle: 0, active: perfNowMs(), utilization: 1 };
        },
        toJSON() {
            return { timeOrigin: perfTimeOrigin };
        },
    });

    const perfConstants = Object.freeze({
        NODE_PERFORMANCE_GC_MAJOR: 4,
        NODE_PERFORMANCE_GC_MINOR: 1,
        NODE_PERFORMANCE_GC_INCREMENTAL: 8,
        NODE_PERFORMANCE_GC_WEAKCB: 16,
        NODE_PERFORMANCE_GC_FLAGS_NO: 0,
        NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED: 2,
        NODE_PERFORMANCE_GC_FLAGS_FORCED: 4,
        NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING: 8,
        NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE: 16,
        NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY: 32,
        NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE: 64,
    });

    const perfHooksFields = {
        PerformanceEntry,
        PerformanceMark,
        PerformanceMeasure,
        PerformanceObserver,
        constants: perfConstants,
        performance: performanceObj,
    };

    if (isV8 && timersMod !== null) {
        class IntervalHistogram {
            constructor(resolutionMs) {
                this._resolutionMs = resolutionMs;
                this._enabled = false;
                this._timer = null;
                this._lastNanos = 0n;
                this._samples = [];
                this._min = Infinity;
                this._max = 0;
                this._sum = 0;
                this._sumSq = 0;
                this._count = 0;
                this._exceeds = 0;
            }

            enable() {
                if (this._enabled) return false;
                this._enabled = true;
                this._lastNanos = BigInt(host.processHrtimeNanos());
                const expectedNs = BigInt(this._resolutionMs) * 1000000n;
                this._timer = timersMod.setInterval(() => {
                    if (!this._enabled) return;
                    const now = BigInt(host.processHrtimeNanos());
                    const elapsed = now - this._lastNanos;
                    this._lastNanos = now;
                    const delay = elapsed > expectedNs ? Number(elapsed - expectedNs) : 0;
                    this._record(delay);
                }, this._resolutionMs);
                if (typeof this._timer.unref === "function") {
                    this._timer.unref();
                }
                return true;
            }

            disable() {
                if (!this._enabled) return false;
                this._enabled = false;
                if (this._timer !== null) {
                    timersMod.clearInterval(this._timer);
                    this._timer = null;
                }
                return true;
            }

            reset() {
                this._samples.length = 0;
                this._min = Infinity;
                this._max = 0;
                this._sum = 0;
                this._sumSq = 0;
                this._count = 0;
                this._exceeds = 0;
            }

            _record(val) {
                if (this._samples.length >= 4096) {
                    this._samples.shift();
                }
                this._samples.push(val);
                if (val < this._min) this._min = val;
                if (val > this._max) this._max = val;
                this._sum += val;
                this._sumSq += val * val;
                this._count++;
                if (val > this._resolutionMs * 1e6) this._exceeds++;
            }

            get min() { return this._count === 0 ? 0 : this._min; }
            get max() { return this._count === 0 ? 0 : this._max; }
            get mean() { return this._count === 0 ? 0 : this._sum / this._count; }
            get stddev() {
                if (this._count === 0) return 0;
                const m = this.mean;
                return Math.sqrt(Math.max(0, this._sumSq / this._count - m * m));
            }
            get exceeds() { return this._exceeds; }
            get count() { return this._count; }

            percentile(p) {
                if (typeof p !== "number" || p <= 0 || p > 100 || !numberIsFinite(p)) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "percentile must be in (0, 100]");
                }
                if (this._samples.length === 0) return 0;
                const sorted = this._samples.slice().sort((a, b) => a - b);
                const idx = Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1);
                return sorted[Math.max(0, idx)];
            }

            get percentiles() {
                const map = new Map();
                const ps = [50, 75, 90, 99, 99.9, 100];
                for (let i = 0; i < ps.length; i++) {
                    map.set(ps[i], this.percentile(ps[i]));
                }
                return map;
            }
        }

        perfHooksFields.monitorEventLoopDelay = function monitorEventLoopDelay(options) {
            let resolution = 10;
            if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                }
                const res = ownOpt(options, "resolution");
                if (res !== undefined) {
                    if (typeof res !== "number" || !numberIsInteger(res) || res < 1) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.resolution must be an integer >= 1");
                    }
                    resolution = res;
                }
            }
            return new IntervalHistogram(resolution);
        };
    }

    const perfHooksMod = Object.freeze(perfHooksFields);
