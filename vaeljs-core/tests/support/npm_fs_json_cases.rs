#[cfg(feature = "node-compat")]
#[test]
fn npm_virtual_fs_is_confined_and_read_only() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"@fixture/fs","version":"1.0.0","type":"module","exports":{".":"./index.mjs","./cjs":"./check.cjs"}}"#,
            ),
            (
                "index.mjs",
                include_str!("../../../tests/js/shared/fixtures/npm_virtual_fs.mjs"),
            ),
            ("data/nested/message.txt", "hello"),
            (
                "check.cjs",
                r#"
                const fs = require("node:fs");
                const path = require("node:path");
                for (const name of ["read", "write", "close", "fstat", "fsync", "ftruncate",
                    "truncate", "symlink", "readlink", "chmod", "cp"]) {
                    if (typeof fs[name] !== "function" || fs[name] !== Vael.getBuiltInModule("node:fs")[name]) {
                        throw new Error("missing or inconsistent CommonJS fs export: " + name);
                    }
                }
                if (__filename !== module.filename || module.id !== __filename ||
                    require.cache[__filename] !== module || !Object.keys(require.cache).includes(__filename)) {
                    throw new Error("inconsistent CommonJS filename or cache key");
                }
                const manifest = require.resolve("./package.json");
                if (manifest !== path.posix.join(__dirname, "package.json") ||
                    JSON.parse(fs.readFileSync(manifest, "utf8")).name !== "@fixture/fs") {
                    throw new Error("require.resolve did not return a readable virtual filename");
                }
                if (require.resolve("./check.cjs") !== __filename) throw new Error("self resolution");
                module.exports = { message: fs.readFileSync(path.join(__dirname, "data", "nested", "message.txt"), "utf8") };
                module.exports.reload = () => {
                    delete require.cache[__filename];
                    if (__filename in require.cache) throw new Error("cache eviction failed");
                    return require("./check.cjs");
                };
            "#,
            ),
        ],
    );
    lock_one(project.path(), "@fixture/fs", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
        import 'npm:@fixture/fs@1.0.0';
        import first from 'npm:@fixture/fs@1.0.0/cjs';
        const second = first.reload();
        if (first === second || first.message !== "hello" || second.message !== "hello") {
            throw new Error("CJS eviction did not reload the verified package");
        }
    "#,
    )
    .unwrap();
}

#[cfg(feature = "node-compat")]
#[test]
fn npm_virtual_fs_namespace_is_reserved_without_registered_packages() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    run(
        project.path(),
        cache.path(),
        r#"
        import { existsSync, mkdtempSync, openSync, writeFileSync } from "node:fs";
        import * as promises from "node:fs/promises";
        import { cwd } from "node:process";
        import { relative, resolve } from "node:path";
        const path = "/__vael_npm__/registry.npmjs.org/not-loaded/1.0.0/0/index.js";
        if (existsSync(path)) throw new Error("unregistered package exists");
        try { await promises.readFile(path); throw new Error("unregistered package read"); }
        catch (error) { if (error.code !== "ENOENT") throw error; }
        try { writeFileSync(path, "not written"); throw new Error("unregistered package write"); }
        catch (error) { if (error.code !== "EROFS") throw error; }
        const alias = relative(cwd(), resolve(path));
        for (const mutate of [
            () => writeFileSync(alias, "not written"),
            () => openSync(alias, "w"),
            () => mkdtempSync(alias),
            () => promises.writeFile(alias, "not written"),
            () => promises.open(alias, "w"),
            () => promises.mkdtemp(alias),
        ]) {
            try { await mutate(); throw new Error("relative npm mount mutation"); }
            catch (error) { if (error.code !== "EROFS") throw error; }
        }
    "#,
    )
    .unwrap();
}

#[cfg(feature = "node-compat")]
#[test]
fn npm_virtual_async_reads_release_the_aggregate_budget() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let asset = "x".repeat(9 * 1024 * 1024);
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"async-read-budget","version":"1.0.0","type":"module","main":"index.js"}"#,
            ),
            ("index.js", "export default new URL('./asset.txt', import.meta.url);"),
            ("asset.txt", &asset),
        ],
    );
    lock_one(project.path(), "async-read-budget", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
        import asset from "npm:async-read-budget@1.0.0";
        import { readFile } from "node:fs/promises";
        const size = 9 * 1024 * 1024;
        const outcomes = await Promise.allSettled(Array.from({length: 8}, async () => (await readFile(asset)).length));
        const accepted = outcomes.filter((r) => r.status === "fulfilled" && r.value === size);
        const rejected = outcomes.filter((r) => r.status === "rejected" && r.reason.code === "EAGAIN");
        if (accepted.length !== 7 || rejected.length !== 1) {
            throw new Error("unexpected async read budget outcomes: " + JSON.stringify(outcomes));
        }
        if ((await readFile(asset)).length !== size) throw new Error("async read reservation was not released");
    "#,
    )
    .unwrap();
}

#[cfg(feature = "node-compat")]
#[test]
fn npm_json_root_rejects_javascript_shebang() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"invalid-json-root","version":"1.0.0","exports":{".":"./index.json","./check":"./check.cjs"}}"#,
            ),
            ("index.json", "#!not-json\n42"),
            ("check.cjs", "module.exports = () => require('invalid-json-root');"),
        ],
    );
    lock_one(project.path(), "invalid-json-root", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
        import requireRoot from "npm:invalid-json-root@1.0.0/check";
        for (const load of [requireRoot, () => import("npm:invalid-json-root@1.0.0")]) {
            try { await load(); }
            catch (error) { if (error instanceof SyntaxError) continue; throw error; }
            throw new Error("JSON accepted a JavaScript shebang");
        }
    "#,
    )
    .unwrap();
}

#[cfg(feature = "node-compat")]
#[test]
fn npm_root_json_is_a_commonjs_facade_not_an_attribute_bypass_for_files() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"json-root","version":"1.0.0","exports":{".":"./index.json","./check":"./check.cjs","./index.json":"./index.json","./relative":"./relative.mjs"}}"#,
            ),
            (
                "index.json",
                r#"{"answer":42,"__proto__":{"notAPrototype":true}}"#,
            ),
            ("check.cjs", "module.exports = require('json-root');"),
            ("relative.mjs", "import './index.json';"),
        ],
    );
    lock_one(project.path(), "json-root", "1.0.0", &sri, &tree);
    let lock_path = project.path().join("vael.lock");
    let mut lock = Lockfile::read_from_path(&lock_path).unwrap();
    for (name, fields) in [
        ("json-fallback", ""),
        ("json-main", r#","type":"commonjs","main":"index.json""#),
        ("json-esm", r#","type":"module","main":"index.json""#),
    ] {
        let manifest = format!(r#"{{"name":"{name}","version":"1.0.0"{fields}}}"#);
        let (integrity, tree) = seed(
            &cas,
            &[
                ("package.json", &manifest),
                ("index.json", "\u{feff}{\"answer\":42}"),
            ],
        );
        let key = format!("{name}@1.0.0");
        lock.specifiers.insert(key.clone(), key.clone());
        lock.packages.insert(
            key,
            LockedPackage {
                version: "1.0.0".into(),
                integrity,
                tree_sha256: Some(tree),
                tarball_url: format!("https://registry.npmjs.org/{name}/-/1.0.0.tgz"),
                dependencies: Default::default(),
            },
        );
    }
    lock.write_atomic(&lock_path).unwrap();
    run(
        project.path(),
        cache.path(),
        include_str!("../../../tests/js/shared/fixtures/npm_json_root.mjs"),
    )
    .unwrap();
}
