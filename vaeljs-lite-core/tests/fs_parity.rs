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
        if (Object.keys(fs).length !== 87) throw Error("Expected 87 fs exports");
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
        let aborted;
        try { await fs.readFile(p, {signal:controller.signal}); } catch (e) { aborted = e; }
        assert(aborted && aborted.name === "AbortError" && aborted.code === "VAEL_FS_ABORTED" && aborted.cause === "because", "pre-abort shape");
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
        let midAbort;
        try { await fs.writeFile(p, stream, {signal:controller.signal}); } catch (e) { midAbort = e; }
        assert(midAbort && midAbort.name === "AbortError" && midAbort.code === "VAEL_FS_ABORTED" && midAbort.cause === "mid", "mid-abort shape");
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
        assert(fs.readFileSync(p).byteLength === size, "sync unbounded size");
        assert((await fs.readFile(p)).byteLength === size, "async unbounded size");
        code(() => fs.readFileSync(p, {maxBytes: size}), "VAEL_FS_TOO_LARGE");
        await rejects(() => fs.readFile(p, {maxBytes: size}), "VAEL_FS_TOO_LARGE");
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

/// `libc::FIONREAD` / `libc::ioctl` without a direct `libc` crate edge.
/// Adding that crate would change `Cargo.lock`. Values match libc 0.2:
/// `0x541B` on Linux/Android, `0x4004667f` (`_IOR('f', 127, int)`) on
/// macOS and the BSDs. The request type matches `libc::Ioctl`: `c_ulong` on
/// glibc, Apple, and the BSDs; `c_int` on musl and bionic. A fixed `u64` is
/// the wrong width on 32-bit Unix (`i686`, `armv7`).
#[cfg(all(
    any(
        all(
            target_os = "linux",
            any(target_env = "gnu", target_env = "musl"),
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "x86",
                target_arch = "arm",
                target_arch = "riscv64"
            )
        ),
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ),
    feature = "node-compat",
    feature = "timers"
))]
mod libc {
    #[allow(non_camel_case_types)]
    pub type c_int = i32;
    /// `unsigned long` ioctl request: glibc, Apple, and the BSDs.
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "ios",
        all(target_os = "linux", target_env = "gnu"),
    ))]
    pub type Ioctl = std::ffi::c_ulong;
    /// `int` ioctl request: musl (`target_env` is not `gnu`) and bionic.
    #[cfg(any(
        all(target_os = "linux", not(target_env = "gnu")),
        target_os = "android",
    ))]
    pub type Ioctl = std::ffi::c_int;
    /// Other Unix covered by this module. On ILP32 this is the same width as
    /// `c_int`; the non-Linux `FIONREAD` constant does not fit in `c_int`.
    #[cfg(all(
        unix,
        not(target_os = "linux"),
        not(target_os = "android"),
        not(target_os = "macos"),
        not(target_os = "freebsd"),
        not(target_os = "openbsd"),
        not(target_os = "netbsd"),
        not(target_os = "ios"),
    ))]
    pub type Ioctl = std::ffi::c_ulong;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const FIONREAD: Ioctl = 0x541B;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const FIONREAD: Ioctl = 0x4004_667f;
    unsafe extern "C" {
        pub fn ioctl(fd: i32, request: Ioctl, ...) -> i32;
    }
}

#[cfg(all(
    any(
        all(
            target_os = "linux",
            any(target_env = "gnu", target_env = "musl"),
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "x86",
                target_arch = "arm",
                target_arch = "riscv64"
            )
        ),
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ),
    feature = "node-compat",
    feature = "timers"
))]
#[test]
fn reactor_read_and_write_allow_timers_during_blocked_io() {
    use std::{
        io::{self, Read, Write},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    // Hard bound for every peer wait/open/read/write. If JS fails before
    // ever opening the FIFO, the peer exits on this deadline instead of
    // hanging the test in `wait_for_partner`.
    const DEADLINE: Duration = Duration::from_secs(10);
    // 1 MiB exceeds the default 64 KiB FIFO capacity. The write case raises
    // this above twice the real pipe size when `F_GETPIPE_SZ` is available.
    const MIN_PAYLOAD: usize = 1024 * 1024;
    // Stay under the 32 MiB staging cap so the oversized write is admitted.
    const MAX_PAYLOAD: usize = 16 * 1024 * 1024;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const O_NONBLOCK: i32 = 4;
    const ENXIO: i32 = 6;

    struct CancelGuard(Arc<AtomicBool>);
    impl Drop for CancelGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    fn expired(cancel: &AtomicBool, deadline: Instant) -> Option<&'static str> {
        if cancel.load(Ordering::SeqCst) {
            Some("cancelled")
        } else if Instant::now() >= deadline {
            Some("deadline exceeded")
        } else {
            None
        }
    }
    fn wait_for_marker(path: &Path, cancel: &AtomicBool, deadline: Instant) -> bool {
        loop {
            if path.exists() {
                return true;
            }
            if expired(cancel, deadline).is_some() {
                return path.exists();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn write_all_bounded(
        file: &mut std::fs::File,
        mut bytes: &[u8],
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<(), String> {
        while !bytes.is_empty() {
            if let Some(reason) = expired(cancel, deadline) {
                return Err(format!("write {reason}"));
            }
            match file.write(bytes) {
                Ok(0) => return Err("write returned zero".to_string()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(format!("write failed: {error}")),
            }
        }
        Ok(())
    }
    /// `F_GETPIPE_SZ` without a direct `libc` dependency.
    /// Integer arguments use the System V register convention on the
    /// platforms this suite runs.
    #[cfg(target_os = "linux")]
    fn pipe_size(file: &std::fs::File) -> i32 {
        unsafe extern "C" {
            fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
        }
        // Linux `F_GETPIPE_SZ`.
        unsafe { fcntl(file.as_raw_fd(), 1032, 0) }
    }
    let dir = tempfile::tempdir().unwrap();
    for writing in [false, true] {
        let fifo = dir.path().join(if writing { "write" } else { "read" });
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let timer_marker = dir.path().join(if writing {
            "write_timer_fired"
        } else {
            "read_timer_fired"
        });
        // Open the read end before `writeTextFile` so the writer cannot
        // fail immediately with `ENXIO`. The descriptor stays `O_NONBLOCK`.
        let reader = if writing {
            Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(O_NONBLOCK)
                    .open(&fifo)
                    .expect("FIFO reader open"),
            )
        } else {
            None
        };
        let mut payload_len = MIN_PAYLOAD;
        #[cfg(target_os = "linux")]
        if let Some(probe) = reader.as_ref() {
            let pipe_size = pipe_size(probe);
            assert!(pipe_size > 0, "F_GETPIPE_SZ probe failed: {pipe_size}");
            let oversized = (pipe_size as usize)
                .checked_mul(2)
                .and_then(|value| value.checked_add(1))
                .expect("pipe_size overflow");
            payload_len = MIN_PAYLOAD.max(oversized);
            assert!(
                payload_len <= MAX_PAYLOAD && payload_len > pipe_size as usize,
                "pipe size {pipe_size} does not fit the staging budget"
            );
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let _cancel_guard = CancelGuard(Arc::clone(&cancel));
        let peer_fifo = fifo.clone();
        let peer_timer = timer_marker.clone();
        let peer_cancel = Arc::clone(&cancel);
        // Every descriptor is `O_NONBLOCK` and every loop is bounded by
        // `DEADLINE` and the cancel flag, so an early JS failure cannot
        // strand the peer in `wait_for_partner`.
        let peer = std::thread::spawn(move || -> Result<Vec<u8>, String> {
            let deadline = Instant::now() + DEADLINE;
            if writing {
                let mut reader = reader.expect("write peer reader");
                loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("write handshake {reason}"));
                    }
                    // Writer has queued bytes, and the JS timer has run. Either
                    // alone is not enough: FIONREAD only proves the writer
                    // started, and the marker only proves the JS thread is free.
                    let mut buffered: libc::c_int = 0;
                    let rc = unsafe {
                        libc::ioctl(
                            reader.as_raw_fd(),
                            libc::FIONREAD,
                            &mut buffered as *mut libc::c_int,
                        )
                    };
                    if rc != 0 {
                        return Err(format!("FIONREAD failed: {}", io::Error::last_os_error()));
                    }
                    if buffered > 0 && peer_timer.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 64 * 1024];
                loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("drain {reason}"));
                    }
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => bytes.extend_from_slice(&chunk[..read]),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(format!("drain read failed: {error}")),
                    }
                }
                Ok(bytes)
            } else {
                let mut writer = loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("reader-open wait {reason}"));
                    }
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(O_NONBLOCK)
                        .open(&peer_fifo)
                    {
                        Ok(file) => break file,
                        Err(error) if error.raw_os_error() == Some(ENXIO) => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(format!("peer open failed: {error}")),
                    }
                };
                if !wait_for_marker(&peer_timer, &peer_cancel, deadline) {
                    let reason = expired(&peer_cancel, deadline)
                        .unwrap_or("deadline exceeded before read_timer_fired");
                    return Err(format!("read handshake {reason}"));
                }
                write_all_bounded(&mut writer, b"slow", &peer_cancel, deadline)?;
                drop(writer);
                Ok(Vec::new())
            }
        });
        let path = serde_json::to_string(fifo.to_str().unwrap()).unwrap();
        let timer_path = serde_json::to_string(timer_marker.to_str().unwrap()).unwrap();
        // Invoke the native call first, then schedule the timer. The timer
        // writes the marker only after asserting the promise has not settled.
        // If the call blocks the JS thread, the timer is not scheduled until
        // the call returns and the in-timer assertion fails.
        let (invoke, done_flag, check) = if writing {
            (
                format!(
                    "const payload = \"a\".repeat({payload_len});\nconst pending = fs.writeTextFile({path}, payload).then(() => {{ writeDone = true; }});"
                ),
                "writeDone",
                String::new(),
            )
        } else {
            (
                format!(
                    "const pending = fs.readTextFile({path}).then((text) => {{ readDone = true; return text; }});"
                ),
                "readDone",
                "if (resultText !== \"slow\") throw new Error(\"read\");".to_string(),
            )
        };
        let result = Runtime::new().unwrap().run_source(
            "fs-reactor-io.js",
            &format!(
                r#"
import * as fs from "vael:fs";
import {{ writeFileSync as nodeWriteFileSync }} from "node:fs";
let readDone = false;
let writeDone = false;
{invoke}
setTimeout(() => {{
    if ({done_flag} !== false) throw new Error("native I/O completed before timer fired");
    nodeWriteFileSync({timer_path}, "1");
}}, 25);
const resultText = await pending;
if ({done_flag} !== true) throw new Error("native I/O completion flag");
{check}
"#
            ),
        );
        let peer_result = peer.join().expect("fifo peer thread panicked");
        result.expect("nonblocking native I/O");
        let drained = peer_result.expect("fifo peer handshake");
        if writing {
            assert_eq!(drained.len(), payload_len, "drained payload length");
            assert!(
                drained.iter().all(|byte| *byte == b'a'),
                "drained payload bytes"
            );
        }
        assert!(timer_marker.exists(), "timer marker must exist");
    }
}

/// Connected idle FIFO reads must not fill the 4–16 thread Lite pool. Two may
/// wait; a third fails immediately, and an unrelated async read still completes.
#[cfg(all(unix, feature = "node-compat", feature = "timers"))]
#[test]
fn idle_fifo_reads_are_capped_and_do_not_starve_async_io() {
    use std::{
        os::unix::fs::OpenOptionsExt,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const O_NONBLOCK: i32 = 4;
    const ENXIO: i32 = 6;

    let dir = tempfile::tempdir().unwrap();
    let mut fifos = Vec::new();
    for index in 0..3 {
        let fifo = dir.path().join(format!("fifo-{index}"));
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success(),
            "mkfifo"
        );
        fifos.push(fifo);
    }
    let side = dir.path().join("side");
    let cancel = Arc::new(AtomicBool::new(false));
    let peer_cancel = Arc::clone(&cancel);
    let peer_fifos = fifos.clone();
    let peer = std::thread::spawn(move || -> Result<(), String> {
        let mut writers = Vec::new();
        let mut opened = [false; 3];
        while !peer_cancel.load(Ordering::SeqCst) {
            if writers.len() < 2 {
                for (index, fifo) in peer_fifos.iter().enumerate() {
                    if opened[index] {
                        continue;
                    }
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(O_NONBLOCK)
                        .open(fifo)
                    {
                        Ok(file) => {
                            opened[index] = true;
                            writers.push(file);
                        }
                        Err(error) if error.raw_os_error() == Some(ENXIO) => {}
                        Err(error) => return Err(format!("fifo writer open failed: {error}")),
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(writers);
        Ok(())
    });
    let paths = serde_json::to_string(
        &fifos
            .iter()
            .map(|path| path.to_str().unwrap())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let side_path = serde_json::to_string(side.to_str().unwrap()).unwrap();
    let outcome = Runtime::new().unwrap().run_source(
        "fs-fifo-cap.js",
        &format!(
            r#"
import * as fs from "vael:fs";
const paths = {paths};
const side = {side_path};
const reason = {{ marker: "fifo-stop" }};
const controllers = paths.map(() => new AbortController());
let rejected = 0;
let settled = 0;
let unexpected = "";
const reads = paths.map((path, i) => fs.readTextFile(path, {{ signal: controllers[i].signal }}).then(
    () => {{ settled++; return "ok"; }},
    (error) => {{
        settled++;
        if (error && error.code === "VAEL_FS_TOO_LARGE") rejected++;
        else unexpected = (error && (error.code || error.name || error.message)) || "unknown";
        return error;
    }}
));
fs.writeTextFileSync(side, "side");
const sidePending = fs.readTextFile(side);
const started = Date.now();
while (rejected < 1 && Date.now() - started < 3000) {{
    await new Promise((resolve) => setTimeout(resolve, 15));
}}
if (rejected !== 1) throw new Error("fifo cap rejected " + rejected + " (" + unexpected + ")");
const sideText = await Promise.race([
    sidePending,
    new Promise((_, reject) => setTimeout(() => reject(new Error("unrelated async read starved")), 2000)),
]);
if (sideText !== "side") throw new Error("side read");
if (settled >= paths.length) throw new Error("idle fifo reads did not stay in flight");
for (const controller of controllers) controller.abort(reason);
const results = await Promise.race([
    Promise.all(reads),
    new Promise((_, reject) => setTimeout(() => reject(new Error("fifo abort did not settle")), 3000)),
]);
let aborted = 0;
for (const error of results) {{
    if (error && error.code === "VAEL_FS_TOO_LARGE") continue;
    if (error && error.name === "AbortError" && error.code === "VAEL_FS_ABORTED" && error.cause === reason) {{
        aborted++;
        continue;
    }}
    throw new Error("unexpected fifo result " + (error && error.code));
}}
if (aborted !== 2) throw new Error("aborted " + aborted);
"#
        ),
    );
    cancel.store(true, Ordering::SeqCst);
    let peer_outcome = peer.join().expect("fifo cap peer panicked");
    outcome.expect("fifo cap script");
    peer_outcome.expect("fifo writers");
}

/// A connected FIFO abort must keep `AbortError`, `VAEL_FS_ABORTED`, and the
/// signal reason when guest code has replaced `WeakMap.prototype.get` and `set`.
///
/// The peer retries `O_WRONLY | O_NONBLOCK` until the worker opens the FIFO,
/// then publishes `connected` and holds the write end with no payload. JS
/// waits for that marker before poisoning `WeakMap` and calling `abort()`,
/// which must not throw.
#[cfg(all(unix, feature = "node-compat", feature = "timers"))]
#[test]
fn poisoned_weakmap_mid_flight_fifo_abort_reports_cause() {
    use std::{
        os::unix::fs::OpenOptionsExt,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const O_NONBLOCK: i32 = 0o4000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const O_NONBLOCK: i32 = 4;
    const ENXIO: i32 = 6;

    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success(),
        "mkfifo"
    );
    let connected = dir.path().join("connected");
    let cancel = Arc::new(AtomicBool::new(false));
    let peer_cancel = Arc::clone(&cancel);
    let peer_fifo = fifo.clone();
    let peer_marker = connected.clone();
    let peer = std::thread::spawn(move || -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let writer = loop {
            if peer_cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("fifo writer deadline before the worker opened the FIFO".into());
            }
            match std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(O_NONBLOCK)
                .open(&peer_fifo)
            {
                Ok(file) => break file,
                Err(error) if error.raw_os_error() == Some(ENXIO) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(format!("fifo writer open failed: {error}")),
            }
        };
        // Open succeeded only because the worker holds the read end. Publish
        // that fact, then hold the write end with no payload until cancel.
        std::fs::write(&peer_marker, b"connected")
            .map_err(|error| format!("connected marker: {error}"))?;
        while !peer_cancel.load(Ordering::SeqCst) {
            if Instant::now() >= deadline {
                drop(writer);
                return Err("fifo writer deadline before cancel".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(writer);
        Ok(())
    });
    let path = serde_json::to_string(fifo.to_str().unwrap()).unwrap();
    let marker = serde_json::to_string(connected.to_str().unwrap()).unwrap();
    let outcome = Runtime::new().unwrap().run_source(
        "fs-fifo-abort-poison.js",
        &format!(
            r#"
import * as fs from "vael:fs";
import {{ existsSync }} from "node:fs";
const path = {path};
const marker = {marker};
const controller = new AbortController();
let delivered = false;
controller.signal.addEventListener("abort", () => {{ delivered = true; }});
const pending = fs.readTextFile(path, {{ signal: controller.signal }});
const waitStarted = Date.now();
while (!existsSync(marker)) {{
    if (Date.now() - waitStarted >= 3000) throw new Error("fifo writer did not connect");
    await new Promise((resolve) => setTimeout(resolve, 5));
}}
const origGet = WeakMap.prototype.get;
const origSet = WeakMap.prototype.set;
let hits = 0;
WeakMap.prototype.get = function () {{ hits++; throw new Error("poisoned get"); }};
WeakMap.prototype.set = function () {{ hits++; throw new Error("poisoned set"); }};
let error;
try {{
    controller.abort("mid-flight");
    if (delivered !== true) throw new Error("abort event was not delivered hits=" + hits);
    error = await Promise.race([
        pending.then(() => {{ throw new Error("read resolved"); }}, (e) => e),
        new Promise((_, reject) => setTimeout(() => reject(new Error("abort did not settle")), 3000)),
    ]);
}} finally {{
    WeakMap.prototype.get = origGet;
    WeakMap.prototype.set = origSet;
}}
if (!error || error.name !== "AbortError" || error.code !== "VAEL_FS_ABORTED" || error.cause !== "mid-flight") {{
    throw new Error("abort " + (error && error.name) + " " + (error && error.code) + " cause=" + (error && error.cause) + " hits=" + hits);
}}
"#
        ),
    );
    cancel.store(true, Ordering::SeqCst);
    let peer_outcome = peer.join().expect("fifo abort peer panicked");
    outcome.expect("poisoned weakmap fifo abort");
    peer_outcome.expect("fifo writer");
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
    // Linux (`/proc/self/status`) and FreeBSD (`KERN_PROC_UMASK` sysctl) have
    // non-mutating umask queries. On macOS there is no such probe, but the
    // engine host primes the primed-snapshot worker umask query before
    // spawning workers (Batch 5A-2: `vaeljs-std/src/unix/user.rs`), so a
    // worker CAN read the umask snapshot without mutating the host mask,
    // while mutation still fails with `VAEL_UNIX_PERMISSION_DENIED`. On
    // Linux the probe is only available when `/proc/self/status` exposes
    // a `Umask:` line (workers never serve the snapshot cache there).
    #[cfg(target_os = "linux")]
    let query_supported = std::fs::read_to_string("/proc/self/status")
        .is_ok_and(|s| s.lines().any(|l| l.starts_with("Umask:")));
    #[cfg(not(target_os = "linux"))]
    let query_supported = true;
    let source = format!("const querySupported = {query_supported};\n")
        + r#"
            import {Worker} from "node:worker_threads";
            const worker = new Worker(`
                import {parentPort} from "node:worker_threads";
                import {umask} from "vael:unix/user";
                let current, queryCode, mutateCode, restoreCode, after, afterCode, refused = false;
                let mutated = false;
                let previous;
                try { current = umask(); } catch (e) { queryCode = e.code; }
                try {
                    previous = umask(0o027);
                    mutated = true;
                    mutateCode = "UNEXPECTED_OK";
                } catch (e) { mutateCode = e.code; refused = e.code === "VAEL_UNIX_PERMISSION_DENIED"; }
                if (mutated) {
                    try { umask(previous); } catch (e) { restoreCode = e.code; }
                }
                try { after = umask(); } catch (e) { afterCode = e.code; }
                parentPort.postMessage({current, queryCode, mutateCode, restoreCode, after, afterCode, refused, mutated});
            `, {eval: true});
            const result = await new Promise((resolve, reject) => {
                worker.once("message", resolve); worker.once("error", reject);
            });
            await worker.terminate();
            const queryOk = querySupported
                ? Number.isInteger(result.current) && result.current >= 0 && result.current <= 0o777 && result.after === result.current
                : result.queryCode === "VAEL_UNIX_PERMISSION_DENIED" && result.afterCode === "VAEL_UNIX_PERMISSION_DENIED";
            if (!queryOk || result.mutated || result.mutateCode !== "VAEL_UNIX_PERMISSION_DENIED" || result.restoreCode !== undefined || !result.refused) throw Error("worker Unix user umask authority");
        "#;
    Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .unwrap()
        .run_source("unix-user-worker.js", &source)
        .unwrap();
}
