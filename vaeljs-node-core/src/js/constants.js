    // -------------------------------------------------------------------------
    // node:constants
    // -------------------------------------------------------------------------
    // Named factory so the declaration is not a discarded expression (CodeQL
    // js/useless-expression). Merges the same groups Node publishes on
    // `node:constants`, in Node's `ObjectAssign` order (NCONST-11):
    // `os.constants.dlopen`, `os.constants.errno`, `os.constants.priority`,
    // `os.constants.signals`, `fs.constants`, then `crypto.constants`.
    // Later groups win on duplicate keys, exactly like Node. The
    // `UV_UDP_REUSEADDR` field of `os.constants` is NOT promoted to the top
    // level (NCONST-10); it stays available on `node:os` only.
    //
    // When `fsModule` is null (the lazy group deliberately does not load
    // `node:fs` just to read seven-plus inert numbers — NCONST-01/02/04),
    // the fs group is built from the shared platform table.
    //
    // SEC-H6: no `Map`/`Object.fromEntries` round-trip — a guest that
    // poisons `Map.prototype[Symbol.iterator]` before this factory runs
    // must not be able to corrupt the merged table. Accumulation happens
    // on a null-prototype object via `defineDataProp` (immune to
    // `Object.prototype` setters), then own keys are copied onto a
    // normal-prototype object the same way and frozen.
    function createConstantsModule(osModule, fsModule, cryptoModule) {
        const merged = objectCreate(null);

        function assignGroup(source) {
            if (source === null || source === undefined || typeof source !== "object") {
                return;
            }
            const keys = objectKeys(source);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                // Read through the own-property descriptor only: the source
                // groups are frozen trusted tables, but never invoke a
                // getter or walk a prototype for a leaf value.
                const desc = getOwnPropertyDescriptor(source, key);
                const value = desc !== undefined && "value" in desc ? desc.value : source[key];
                if (value !== null && typeof value === "object") {
                    assignGroup(value);
                } else {
                    defineDataProp(merged, key, value);
                }
            }
        }

        const osConstants = osModule && typeof osModule === "object" ? osModule.constants : null;
        if (osConstants && typeof osConstants === "object") {
            assignGroup(osConstants.dlopen);
            assignGroup(osConstants.errno);
            assignGroup(osConstants.priority);
            assignGroup(osConstants.signals);
        }
        if (fsModule && typeof fsModule === "object" && fsModule.constants) {
            assignGroup(fsModule.constants);
        } else if (typeof vaelMakeFsConstants === "function") {
            const platform = osMeta && typeof osMeta === "object" ? osMeta.platform : "linux";
            let hostFlags = null;
            try {
                if (host !== null && host !== undefined && typeof host.fsOpenConstants === "function") {
                    hostFlags = host.fsOpenConstants();
                }
            } catch {
                hostFlags = null;
            }
            assignGroup(vaelMakeFsConstants(platform, hostFlags));
        }
        if (cryptoModule && typeof cryptoModule === "object") assignGroup(cryptoModule.constants);
        const out = {};
        const mergedKeys = objectKeys(merged);
        for (let i = 0; i < mergedKeys.length; i++) {
            const key = mergedKeys[i];
            defineDataProp(out, key, merged[key]);
        }
        return objectFreeze(out);
    }

    const constantsMod = createConstantsModule(osMod, fsMod, cryptoMod);
