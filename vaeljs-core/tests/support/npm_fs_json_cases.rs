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
                module.exports = fs.readFileSync(path.join(__dirname, "data", "nested", "message.txt"), "utf8");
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
        import message from 'npm:@fixture/fs@1.0.0/cjs';
        if (message !== "hello") throw new Error("CJS __dirname could not read package data");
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
        import { existsSync, writeFileSync } from "node:fs";
        import { readFile } from "node:fs/promises";
        const path = "/__vael_npm__/registry.npmjs.org/not-loaded/1.0.0/0/index.js";
        if (existsSync(path)) throw new Error("unregistered package exists");
        try { await readFile(path); throw new Error("unregistered package read"); }
        catch (error) { if (error.code !== "ENOENT") throw error; }
        try { writeFileSync(path, "not written"); throw new Error("unregistered package write"); }
        catch (error) { if (error.code !== "EROFS") throw error; }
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
                ("index.json", r#"{"answer":42}"#),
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
