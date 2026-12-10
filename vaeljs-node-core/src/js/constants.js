    // -------------------------------------------------------------------------
    // node:constants
    // -------------------------------------------------------------------------
    // Named factory so the declaration is not a discarded expression (CodeQL
    // js/useless-expression). Merges the same groups Node publishes on
    // `node:constants`: `os.constants` (errno, signals, priority, dlopen, and
    // top-level UV numbers), `fs.constants`, and `crypto.constants`.
    function createConstantsModule(osModule, fsModule, cryptoModule) {
        const merged = { __proto__: null };

        function assignGroup(source) {
            if (source === null || source === undefined || typeof source !== "object") {
                return;
            }
            const keys = Object.keys(source);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const value = source[key];
                if (value !== null && typeof value === "object") {
                    assignGroup(value);
                } else {
                    merged[key] = value;
                }
            }
        }

        if (osModule && typeof osModule === "object") assignGroup(osModule.constants);
        if (fsModule && typeof fsModule === "object") assignGroup(fsModule.constants);
        if (cryptoModule && typeof cryptoModule === "object") assignGroup(cryptoModule.constants);
        return Object.freeze(merged);
    }

    const constantsMod = createConstantsModule(osMod, fsMod, cryptoMod);
