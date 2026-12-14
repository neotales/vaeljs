#![cfg(feature = "vael-fs")]
use vaeljs_lite_core::Runtime;

fn run(body: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = serde_json::to_string(dir.path().to_str().unwrap()).unwrap();
    let source = format!(
        r#"
        import * as fs from "vael:fs";
        const root = {root};
        const p = root + "/file";
        function assert(ok, message = "assertion") {{ if (!ok) throw Error(message); }}
        function code(fn, expected) {{
            try {{ fn(); }} catch (e) {{ assert(e.code === expected, "code: " + e.code); return; }}
            throw Error("Expected failure");
        }}
        async function rejects(fn, expected) {{
            try {{ await fn(); }} catch (e) {{ assert(e.code === expected, "code: " + e.code); return; }}
            throw Error("Expected rejection");
        }}
        {body}
    "#
    );
    Runtime::new()
        .unwrap()
        .run_source("fs-parity.js", &source)
        .unwrap();
}

#[test]
fn native_export_inventory_and_registry_identity() {
    Runtime::new().unwrap().run_source("fs-parity.js", r#"
        const fs = Vael.getBuiltInModule("vael:fs");
        const ns = await import("vael:fs");
        if (Object.keys(fs).length !== 81) throw Error("Expected 81 fs exports");
        if (!Object.isFrozen(fs)) throw Error("unfrozen");
        for (const key of Object.keys(ns)) if (ns[key] !== fs[key]) throw Error("identity");
        for (const key of ["exists","remove","readDir"]) if (key in fs || key in ns) throw Error("legacy");
    "#).unwrap();
}

#[test]
fn async_open_never_exposes_opaque_token_to_inherited_then() {
    run(r#"
        let hits = 0;
        Object.defineProperty(Object.prototype, "then", {configurable:true,get(){
            hits++; throw Error("private authority leaked");
        }});
        try {
            const f = await fs.create(p);
            assert(await f.write(new Uint8Array([65])) === 1);
            f.close();
            assert(hits === 0, "inherited then");
        } finally { delete Object.prototype.then; }
    "#);
}

#[test]
fn sync_and_async_paths_metadata_and_strict_utf8() {
    run(r#"
        fs.writeTextFileSync(p, "\ufeffhello");
        assert(fs.readTextFileSync(p) === "\ufeffhello", "BOM");
        assert(await fs.readTextFile(p) === "\ufeffhello");
        const info = await fs.stat(p);
        assert(info.isFile && info.size === 8 && Object.isFrozen(info));
        assert(info.mtime instanceof Date && info.atime instanceof Date);
        await fs.writeFile(p, new Uint8Array([255]));
        await rejects(() => fs.readTextFile(p), "VAEL_FS_INVALID_UTF8");
        code(() => fs.writeTextFileSync(p, "\ud800"), "VAEL_FS_INVALID_UTF8");
        await fs.writeFileAtomic(p, "atomic");
        assert(fs.readTextFileSync(p) === "atomic");
        await rejects(() => fs.writeFileAtomic(p, "other", {overwrite:false}), "VAEL_FS_ALREADY_EXISTS");
        await rejects(() => fs.readFile(p, {maxBytes:2}), "VAEL_FS_TOO_LARGE");
        await fs.truncate(p, 2);
        await fs.utimes(p, 1000, 2000);
        assert(fs.statSync(p).modifiedMs === 2000000);
        await fs.rename(p, p + "2");
        assert(await fs.isFile(p + "2") && !(await fs.isFile(p)));
        await fs.rm(p + "2");
        assert(!fs.isFileSync(p + "2"));
        assert(typeof fs.cwd() === "string");
        assert(fs.uid() === null || Number.isInteger(fs.uid()));
        assert(fs.gid() === null || Number.isInteger(fs.gid()));
        if (fs.uid() !== null) assert(Number.isInteger(fs.umask()));
    "#);
}

#[test]
fn resources_sync_async_lifecycle_and_busy_refusal() {
    run(r#"
        const f = await fs.open(p, {read:true,write:true,create:true});
        assert(Object.keys(f).length === 0);
        assert(await f.write(new Uint8Array([1,2,3])) === 3);
        await f.sync(); await f.syncData(); await f.truncate(2); await f.utimes(1000,2000);
        assert((await f.stat()).size === 2);
        assert(!f.isTerminal());
        code(() => f.setRaw(true), "VAEL_FS_UNSUPPORTED");
        await f.lock(); await f.unlock();
        f.lockSync(false); f.unlockSync();
        const pending = f.stat();
        code(() => f.statSync(), "VAEL_FS_BAD_RESOURCE");
        code(() => f.close(), "VAEL_FS_BAD_RESOURCE");
        await pending;
        f.close(); f.close();
        code(() => f.readSync(new Uint8Array(1)), "VAEL_FS_BAD_RESOURCE");
        const input = fs.openSync(p);
        const bytes = new Uint8Array(4);
        assert(await input.read(bytes) === 2 && bytes[0] === 1 && bytes[1] === 2);
        assert(await input.read(bytes) === null);
        assert(input.readSync(new Uint8Array(0)) === 0);
        if (Symbol.dispose) input[Symbol.dispose](); else input.close();
        const created = fs.createSync(p);
        assert(created.writeSync(new Uint8Array([9])) === 1);
        created.syncSync(); created.syncDataSync(); created.truncateSync(0); created.utimesSync(1,2);
        created.close();
    "#);
}

#[cfg(feature = "node-compat")]
#[test]
fn intrinsic_bytes_reject_proxies_shared_resizable_and_detached() {
    run(r#"
        const f = fs.createSync(p);
        let traps = 0;
        const proxy = new Proxy(new Uint8Array(1), {get(){traps++;throw Error("trap");}});
        try { f.writeSync(proxy); throw Error("accepted"); } catch(e) { assert(e instanceof TypeError); }
        assert(traps === 0);
        const revoked = Proxy.revocable(new Uint8Array(1), {}); revoked.revoke();
        try { f.writeSync(revoked.proxy); throw Error("accepted"); } catch(e) { assert(e instanceof TypeError); }
        if (typeof SharedArrayBuffer === "function") {
            try { f.writeSync(new Uint8Array(new SharedArrayBuffer(1))); throw Error("accepted"); }
            catch(e) { assert(e instanceof TypeError); }
        }
        const resizable = new ArrayBuffer(4, {maxByteLength:8});
        if (resizable.resizable) {
            try { f.writeSync(new Uint8Array(resizable)); throw Error("accepted"); }
            catch(e) { assert(e instanceof TypeError); }
        }
        f.close();
        fs.writeTextFileSync(p, "abc");
        const input = fs.openSync(p);
        const target = new Uint8Array(3);
        const pending = input.read(target);
        structuredClone(target.buffer, {transfer:[target.buffer]});
        try { await pending; throw Error("accepted detached"); } catch(e) { assert(e instanceof TypeError); }
        input.close();
    "#);
}

#[cfg(feature = "node-compat")]
#[test]
fn url_signal_intrinsics_ignore_own_properties_and_prototype_mutation() {
    run(r#"
        const url = new URL("file://" + p);
        Object.defineProperty(url, "pathname", {get(){throw Error("own getter");}});
        await fs.writeTextFile(url, "url");
        assert(fs.readTextFileSync(url) === "url");
        const controller = new AbortController();
        controller.abort("because");
        await rejects(() => fs.readFile(p, {signal:controller.signal}), "VAEL_FS_ABORTED");
        code(() => fs.readFileSync(p, {signal:controller.signal}), "VAEL_FS_INVALID_ARGUMENT");
        try { await fs.readFile(p, {signal:{aborted:false}}); throw Error("fake accepted"); }
        catch(e) { assert(e instanceof TypeError); }
        let traps = 0;
        const bad = new Proxy({}, {get(){traps++;throw Error("trap");}});
        try { fs.statSync(bad); } catch(e) { assert(e instanceof TypeError); }
        assert(traps === 0);
        Object.defineProperty(URL.prototype, "pathname", {get(){throw Error("polluted");}});
        assert(fs.readTextFileSync(url) === "url");
        delete globalThis.URL;
        assert(fs.readTextFileSync(url) === "url", "private URL intrinsic");
        const view = new Uint8Array([65]);
        Object.defineProperty(view, "buffer", {get(){throw Error("own buffer");}});
        Object.defineProperty(view, "length", {get(){throw Error("own length");}});
        fs.writeFileSync(p, view);
        assert(fs.readTextFileSync(p) === "A");
    "#);
}

#[cfg(feature = "node-compat")]
#[test]
fn chunked_stream_writes_limits_abort_and_file_streams() {
    run(r#"
        await fs.writeFile(p, new ReadableStream({
            start(c) { c.enqueue(new Uint8Array([65])); c.enqueue(new Uint8Array([66])); c.close(); }
        }));
        assert(fs.readTextFileSync(p) === "AB");
        if (fs.uid() !== null) {
            await fs.writeFile(p, new ReadableStream({
                start(c) { c.enqueue(new Uint8Array([65])); c.close(); }
            }), {mode:0o640});
            assert((fs.statSync(p).mode & 0o777) === 0o640, "stream handle mode");
        }
        await fs.writeTextFile(p, new ReadableStream({
            start(c) { c.enqueue("\ud83d"); c.enqueue("\ude00"); c.close(); }
        }));
        assert(fs.readTextFileSync(p) === "😀");
        await rejects(() => fs.writeFile(p, new ReadableStream({
            start(c) { c.enqueue(new Uint8Array(3)); c.close(); }
        }), {maxBytes:2}), "VAEL_FS_TOO_LARGE");
        const controller = new AbortController();
        let cancelled = false;
        const stream = new ReadableStream({
            pull(c) { c.enqueue(new Uint8Array([65])); controller.abort("mid"); },
            cancel() { cancelled = true; }
        }, {highWaterMark:0});
        await rejects(() => fs.writeFile(p, stream, {signal:controller.signal}), "VAEL_FS_ABORTED");
        assert(cancelled && !stream.locked);
        const f = await fs.create(p);
        const writer = f.writable.getWriter();
        await writer.write(new Uint8Array([70,71]));
        await writer.close(); writer.releaseLock(); f.close();
        const input = fs.openSync(p);
        const reader = input.readable.getReader();
        const first = await reader.read();
        assert(first.value[0] === 70);
        assert((await reader.read()).done);
        reader.releaseLock(); input.close();
    "#);
}

#[test]
fn directories_walk_glob_copy_move_ensure_and_temporary_entries() {
    run(r#"
        await fs.ensureDir(root + "/a/b");
        await fs.ensureFile(root + "/a/b/note.txt");
        fs.writeTextFileSync(root + "/a/b/note.txt", "data");
        assert(await fs.isDir(root + "/a"));
        const entries = [];
        for await (const e of fs.readdir(root + "/a/b")) entries.push(e.name);
        assert(entries.join() === "note.txt");
        assert([...fs.readdirSync(root + "/a/b")].length === 1);
        const walked = [];
        for await (const e of fs.walk(root + "/a")) walked.push(e);
        assert(walked.length === 3);
        const globbed = [...fs.expandGlobSync("**/*.txt", {root})];
        assert(globbed.length === 1);
        const asyncGlob = [];
        for await (const e of fs.expandGlob("**/*.txt", {root})) asyncGlob.push(e);
        assert(asyncGlob.length === 1);
        try { [...fs.walkSync(root + "/missing")]; throw Error("expected WalkError"); }
        catch(e) { assert(e instanceof fs.WalkError && e.root === root + "/missing"); }
        await fs.cp(root + "/a", root + "/copy");
        await fs.copyFile(root + "/a/b/note.txt", p);
        await fs.move(root + "/copy", root + "/moved");
        assert(fs.isDirSync(root + "/moved"));
        await fs.emptyDir(root + "/moved");
        assert([...fs.readdirSync(root + "/moved")].length === 0);
        const tmp = await fs.mktemp({dir:root,prefix:"test-",suffix:".tmp"});
        const tmpDir = fs.mkdtempSync({dir:root,prefix:"dir-"});
        assert(fs.isFileSync(tmp) && fs.isDirSync(tmpDir));
        await fs.rm(root + "/a", {recursive:true});
    "#);
}

#[cfg(unix)]
#[test]
fn symlinks_cycle_guards_links_permissions_and_descendant_move() {
    run(r#"
        fs.mkdirSync(root + "/tree");
        fs.writeTextFileSync(root + "/tree/a", "data");
        fs.symlinkSync(".", root + "/tree/cycle");
        assert(fs.readlinkSync(root + "/tree/cycle") === ".");
        const entries = [...fs.walkSync(root + "/tree", {followSymlinks:true})];
        assert(entries.length <= 4);
        fs.linkSync(root + "/tree/a", p);
        fs.ensureLinkSync(root + "/tree/a", p);
        fs.ensureSymlinkSync("tree/a", root + "/alias");
        assert(fs.readTextFileSync(root + "/alias") === "data");
        fs.chmodSync(p, 0o600);
        fs.chownSync(p, null, null);
        assert((fs.statSync(p).mode & 0o777) === 0o600);
        try { await fs.move(root + "/tree", root + "/tree/inside"); throw Error("accepted descendant"); }
        catch(e) { assert(e instanceof fs.SubdirectoryMoveError, "descendant subclass"); }
    "#);
}

#[test]
fn no_node_compat_keeps_native_fs_and_refuses_fake_intrinsics() {
    use vaeljs_lite_core::RuntimeOptions;
    let dir = tempfile::tempdir().unwrap();
    let path = serde_json::to_string(dir.path().join("data").to_str().unwrap()).unwrap();
    Runtime::with_options(RuntimeOptions::new().with_node_compat(false))
        .unwrap()
        .run_source(
            "fs-no-node.js",
            &format!(
                r#"
            import * as fs from "vael:fs";
            const p = {path};
            if (typeof globalThis.URL !== "function" || typeof globalThis.URLSearchParams !== "function") {{
                throw Error("missing native URL globals");
            }}
            for (const name of ["ReadableStream", "WritableStream", "AbortSignal"]) {{
                if (globalThis[name] !== undefined) throw Error("unexpected global: " + name);
            }}
            await fs.writeTextFile(p, "no-node");
            const fileUrl = new URL("file://" + p);
            const OrigURL = globalThis.URL;
            delete globalThis.URL;
            Object.defineProperty(OrigURL.prototype, "pathname", {{get(){{throw Error("polluted");}}}});
            if (fs.readTextFileSync(fileUrl) !== "no-node") throw Error("file URL read after URL mutation");
            let traps = 0;
            const proxied = new Proxy(fileUrl, {{get(){{traps++;throw Error("trap");}}}});
            try {{ fs.readFileSync(proxied); throw Error("accepted proxy URL"); }} catch (e) {{
                if (!(e instanceof TypeError) || traps !== 0) throw e;
            }}
            const input = fs.openSync(p);
            const reader = input.readable.getReader();
            const {{value}} = await reader.read();
            if (String.fromCharCode(...value) !== "no-node") throw Error("stream read");
            await reader.cancel();
            input.close();
            const output = fs.createSync(p + "-out");
            const writer = output.writable.getWriter();
            await writer.write(value);
            await writer.close();
            output.close();
            if (await fs.readTextFile(p + "-out") !== "no-node") throw Error("stream write");
            for (const impostor of [{{protocol: "file:", pathname: p}}, Object.create(null)]) {{
                try {{ fs.readFileSync(impostor); }} catch (e) {{
                    if (e instanceof TypeError) continue;
                    throw e;
                }}
                throw Error("accepted fake URL");
            }}
        "#
            ),
        )
        .unwrap();
}

#[cfg(unix)]
#[test]
fn sync_and_async_paths_preserve_symlink_parent_lookup() {
    run(r#"
        fs.mkdirSync(root + "/real/nested", {recursive: true});
        fs.symlinkSync(root + "/real/nested", root + "/alias");
        const through = root + "/alias/../marker";
        fs.writeTextFileSync(root + "/real/marker", "physical");
        fs.writeTextFileSync(root + "/marker", "lexical");
        assert(fs.readTextFileSync(through) === "physical", "sync target");
        assert(await fs.readTextFile(through) === "physical", "async target");
        const names = [];
        for await (const entry of fs.readdir(root + "/alias/..")) names.push(entry.name);
        assert(names.includes("nested") && !names.includes("alias"), "async directory target");
        await fs.rename(through, root + "/alias/../renamed");
        assert(fs.readTextFileSync(root + "/real/renamed") === "physical", "async destination");
        assert(fs.readTextFileSync(root + "/marker") === "lexical", "untouched sibling");
    "#);
}

#[cfg(unix)]
#[test]
fn walk_preserves_symlink_parent_lookup() {
    // Change cwd only for this test's subprocess, not for the other tests.
    const CHILD: &str = "VAEL_FS_WALK_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let base = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "walk_preserves_symlink_parent_lookup"])
            .env(CHILD, "1")
            .current_dir(base.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    run(r#"
        const base = fs.cwd();
        for (const dir of ["sub/target", "other/deep", "other/target"]) {
            fs.mkdirSync(base + "/" + dir, {recursive: true});
        }
        fs.symlinkSync("../other/deep", base + "/sub/link", {type: "dir"});
        fs.writeTextFileSync(base + "/sub/target/from_lexical.txt", "lexical");
        fs.writeTextFileSync(base + "/other/target/from_real.txt", "real");
        const relative = "sub/link/../target";
        for (const walkRoot of [base + "/" + relative, relative]) {
            function verify(entries) {
                assert(entries.length === 2 && entries[0].path === walkRoot, "walk root spelling");
                const file = entries[1];
                assert(file.name === "from_real.txt" && file.path === walkRoot + "/from_real.txt", "walk child path");
                assert(fs.readTextFileSync(file.path) === "real", "walk child content");
            }
            verify([...fs.walkSync(walkRoot)]);
            const entries = [];
            for await (const entry of fs.walk(walkRoot)) entries.push(entry);
            verify(entries);
        }
    "#);
}

#[test]
fn whole_file_reads_can_exceed_staging_limit() {
    run(r#"
        const size = 33 * 1024 * 1024;
        fs.createSync(p).close();
        fs.truncateSync(p, size);
        for (const options of [undefined, {maxBytes: size}]) {
            assert(fs.readFileSync(p, options).byteLength === size, "sync size");
            assert((await fs.readFile(p, options)).byteLength === size, "async size");
        }
        code(() => fs.readFileSync(p, {maxBytes: size - 1}), "VAEL_FS_TOO_LARGE");
        await rejects(() => fs.readFile(p, {maxBytes: size - 1}), "VAEL_FS_TOO_LARGE");
        // The async write still owns its staged bytes until JS delivery,
        // regardless of whether its worker has already finished.
        fs.writeTextFileSync(p + "-short", "x");
        const writing = fs.writeFile(p + "-busy", new Uint8Array(32 * 1024 * 1024 - 1));
        assert(fs.readTextFileSync(p + "-short") === "x", "charge only bytes returned by a short read");
        code(() => fs.readFileSync(p), "VAEL_FS_TOO_LARGE");
        code(() => fs.writeTextFileSync(p + "-second", "xx"), "VAEL_FS_TOO_LARGE");
        await writing;
        assert((await fs.readFile(p)).byteLength === size, "exclusive lane recovers");
    "#);
}

#[cfg(all(unix, feature = "vael-unix"))]
fn ensure_nofile_capacity() {
    use vaeljs_std::unix::rlimit::{self, Resource};

    // Leave room for runtime descriptors above the 256 filesystem slots.
    const TARGET_NOFILE: u64 = 1024;
    let current = rlimit::get(Resource::NoFile).expect("read RLIMIT_NOFILE");
    if current.soft.is_some_and(|soft| soft < TARGET_NOFILE) {
        let target = current
            .hard
            .map_or(TARGET_NOFILE, |hard| hard.min(TARGET_NOFILE));
        rlimit::set(Resource::NoFile, Some(target), current.hard)
            .expect("raise soft RLIMIT_NOFILE");
    }
}

#[test]
fn native_handles_cursors_and_temporary_files_share_slots() {
    #[cfg(all(unix, feature = "vael-unix"))]
    ensure_nofile_capacity();

    run(r#"
        fs.writeTextFileSync(p, "source");
        const files = Array.from({length: 256}, () => fs.openSync(p));
        try {
            code(() => fs.readdirSync(root).next(), "VAEL_FS_TOO_LARGE");
            await rejects(() => fs.readdir(root).next(), "VAEL_FS_TOO_LARGE");
            code(() => fs.mktempSync({dir: root}), "VAEL_FS_TOO_LARGE");
            files.pop().close();
            code(() => fs.copyFileSync(p, p + "-copy"), "VAEL_FS_TOO_LARGE");
            assert(!fs.isFileSync(p + "-copy"), "copy must not start without both slots");
            assert([...fs.readdirSync(root)].length === 1, "cursor can reuse a slot");
            files.pop().close();
            fs.copyFileSync(p, p + "-copy");
            assert(fs.readTextFileSync(p + "-copy") === "source", "copy releases both slots");
        } finally {
            for (const file of files) file.close();
        }
    "#);
}

#[test]
fn options_reject_reprototyped_exotics_without_invoking_getters() {
    run(r#"
        fs.writeTextFileSync(p, "ok");
        let invoked = false;
        function typeError(fn) {
            try { fn(); } catch (e) { if (e instanceof TypeError) return; throw e; }
            throw Error("Expected TypeError");
        }
        for (const options of [new Map(), new Date(), /x/, Promise.resolve()]) {
            Object.setPrototypeOf(options, null);
            typeError(() => fs.readFileSync(p, options));
        }
        const options = Object.create(null, {
            [Symbol.toStringTag]: {get() { invoked = true; return "Object"; }}
        });
        typeError(() => fs.readFileSync(p, options));
        assert(!invoked, "must not consult toStringTag");
        assert(fs.readTextFileSync(p, Object.create(null)) === "ok");
    "#);
}

#[cfg(all(unix, feature = "node-compat", feature = "timers"))]
#[test]
fn reactor_lock_is_nonblocking_and_timer_can_release_external_lock() {
    use std::sync::{Arc, Mutex};
    use vaeljs_lite_core::{HostModule, HostValue, RuntimeOptions};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("locked");
    let locked = std::fs::File::create(&path).unwrap();
    locked.lock().unwrap();
    let locked = Arc::new(Mutex::new(Some(locked)));
    let release = locked.clone();
    let host = HostModule::new("test:release").with_sync_fn("release", move |_, _| {
        release.lock().unwrap().take().unwrap().unlock().unwrap();
        Ok(HostValue::Undefined)
    });
    let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
    Runtime::with_options(RuntimeOptions::new().with_host_module(host))
        .unwrap()
        .run_source(
            "fs-reactor-lock.js",
            &format!(
                r#"
            import * as fs from "vael:fs";
            import {{release}} from "test:release";
            const f = fs.openSync({path}, {{read:true,write:true}});
            let finished = false, ticked = false;
            const pending = f.lock().then(() => {{finished = true;}});
            setTimeout(() => {{
                if (finished) throw Error("lock did not wait");
                ticked = true;
                release();
            }}, 25);
            await pending;
            if (!ticked) throw Error("timer starved");
            await f.unlock(); f.close();
        "#
            ),
        )
        .unwrap();
    assert!(locked.lock().unwrap().is_none());
}

#[cfg(all(unix, feature = "node-compat", feature = "timers"))]
#[test]
fn reactor_read_and_write_allow_timers_during_blocked_io() {
    use std::{
        io::{Read, Write},
        sync::{Mutex, mpsc},
        time::Duration,
    };
    use vaeljs_lite_core::{HostModule, HostValue, RuntimeOptions};
    for writing in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pipe");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        // A watchdog releases a synchronous-regression deadlock, allowing the
        // assertion to fail rather than hanging the suite indefinitely.
        let peer_path = path.clone();
        let peer = std::thread::spawn(move || {
            let _ = rx.recv_timeout(Duration::from_secs(2));
            if writing {
                let mut bytes = Vec::new();
                std::fs::File::open(peer_path)
                    .unwrap()
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes, b"pipe");
            } else {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(peer_path)
                    .unwrap()
                    .write_all(b"pipe")
                    .unwrap();
            }
        });
        let host = HostModule::new("test:release").with_sync_fn("release", move |_, _| {
            let _ = tx.lock().unwrap().send(());
            Ok(HostValue::Undefined)
        });
        let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
        let operation = if writing {
            "fs.writeTextFile(p, 'pipe')"
        } else {
            "fs.readTextFile(p)"
        };
        let result = Runtime::with_options(RuntimeOptions::new().with_host_module(host))
            .unwrap()
            .run_source(
                "fs-reactor-io.js",
                &format!(
                    r#"
                import * as fs from "vael:fs";
                import {{release}} from "test:release";
                const p = {path};
                let ticked = false;
                const pending = {operation};
                setTimeout(() => {{ ticked = true; release(); }}, 25);
                await pending;
                if (!ticked) throw Error("I/O blocked timer");
            "#
                ),
            );
        peer.join().unwrap();
        result.unwrap();
    }
}

#[cfg(all(feature = "node-compat", feature = "timers"))]
#[test]
fn concurrent_reads_writes_and_dispatch_staging_limits_recover() {
    run(r#"
        const data = new Uint8Array(1024 * 1024).fill(42);
        await Promise.all(Array.from({length:8}, (_,i) => fs.writeFile(p+i, data)));
        const results = await Promise.all(Array.from({length:8}, (_,i) => fs.readFile(p+i)));
        assert(results.every(b => b.length === data.length && b[0] === 42));
        const jobs = [];
        let limited = 0;
        for (let i=0;i<300;i++) jobs.push(fs.stat(p+"0").catch(e => {
            assert(e.code === "VAEL_FS_TOO_LARGE"); limited++;
        }));
        await Promise.all(jobs);
        assert(limited === 44, "256 dispatch cap");
        const big = new Uint8Array(17 * 1024 * 1024);
        const first = fs.writeFile(p, big);
        await rejects(() => fs.writeFile(p+"second", big), "VAEL_FS_TOO_LARGE");
        await first;
        await fs.writeTextFile(p+"second", "recovered");
        assert(await fs.readTextFile(p+"second") === "recovered");
    "#);
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn worker_process_context_may_query_but_not_mutate_umask() {
    use vaeljs_lite_core::RuntimeOptions;
    Runtime::with_options(RuntimeOptions::new().with_worker_host(true)).unwrap()
        .run_source("fs-worker.js", r#"
            import {Worker} from "node:worker_threads";
            const worker = new Worker(`
                import {parentPort} from "node:worker_threads";
                import {umask} from "vael:fs";
                const current = umask();
                let refused = false;
                try { umask(current); } catch(e) { refused = e.code === "VAEL_FS_INVALID_ARGUMENT"; }
                parentPort.postMessage(Number.isInteger(current) && refused);
            `, {eval:true});
            const result = await new Promise((resolve,reject) => {
                worker.once("message", resolve); worker.once("error", reject);
            });
            if (!result) throw Error("worker authority");
            await worker.terminate();
        "#).unwrap();
}

#[cfg(all(unix, feature = "node-compat", feature = "vael-unix"))]
#[test]
fn worker_unix_user_may_query_but_not_mutate_umask() {
    use vaeljs_lite_core::RuntimeOptions;
    Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .unwrap()
        .run_source(
            "unix-user-worker.js",
            r#"
            import {Worker} from "node:worker_threads";
            const worker = new Worker(`
                import {parentPort} from "node:worker_threads";
                import {umask} from "vael:unix/user";
                const current = umask();
                let refused = false;
                try {
                    const previous = umask(0o027);
                    umask(previous);
                } catch (e) { refused = e.code === "VAEL_UNIX_PERMISSION_DENIED"; }
                parentPort.postMessage(Number.isInteger(current) && refused && umask() === current);
            `, {eval: true});
            const result = await new Promise((resolve, reject) => {
                worker.once("message", resolve); worker.once("error", reject);
            });
            await worker.terminate();
            if (!result) throw Error("worker Unix user umask authority");
        "#,
        )
        .unwrap();
}
