// Embedded by both engines' live sshd integration tests.
async function checkMemorySftp(conn, dir) {
    const { sftp } = conn;
    const path = `${dir}/memory.bin`;
    function check(condition, label) {
        if (!condition) throw Error(label);
    }
    async function rejects(operation, expected) {
        let caught;
        try {
            await operation();
        } catch (err) {
            caught = err;
        }
        check(caught && (caught.code ?? caught.name) === expected, `expected ${expected}`);
        check(!conn.closed, "recoverable SFTP error closed connection");
    }
    const data = Uint8Array.of(99, 0, 255, 42, 99).subarray(1, 4);
    const pending = sftp.writeFile(path, data, { maxBytes: 3, overwrite: false, mode: 0o600 });
    data.fill(9);
    await pending;
    check(sftp.readFileSync(path, { maxBytes: 3 }).join() === "0,255,42", "write snapshot");
    check((await sftp.readFile(path)).join() === "0,255,42", "async binary read");
    await rejects(() => sftp.readFile(path, { maxBytes: 2 }), "VAEL_SSH_LIMIT");
    await rejects(() => sftp.readTextFile(path), "VAEL_SSH_INVALID_UTF8");
    await rejects(() => sftp.readTextFileSync(path), "VAEL_SSH_INVALID_UTF8");
    await rejects(() => sftp.writeFileSync(path, Uint8Array.of(1, 2), { maxBytes: 1 }), "VAEL_SSH_LIMIT");
    await rejects(() => sftp.writeFile(path, Uint8Array.of(1), { overwrite: false }), "VAEL_SSH_SFTP");
    await rejects(() => sftp.readFileSync("bad\0path"), "VAEL_SSH_ARGUMENT");
    await rejects(() => sftp.readFile(42), "TypeError");
    await rejects(() => sftp.readFile(path, { maxBytes: 0 }), "RangeError");
    await rejects(() => sftp.readFile(path, { maxBytes: 64 * 1024 * 1024 + 1 }), "RangeError");
    await rejects(() => sftp.writeTextFileSync(path, Uint8Array.of(1)), "TypeError");
    await rejects(() => sftp.writeTextFile(path, "é", { maxBytes: 1 }), "VAEL_SSH_LIMIT");
    await rejects(() => sftp.writeTextFileSync(path, "\uD800"), "VAEL_SSH_ARGUMENT");
    const detached = Uint8Array.of(1);
    detached.buffer.transfer();
    await rejects(() => sftp.writeFileSync(path, detached), "TypeError");
    const resizable = new ArrayBuffer(4, { maxByteLength: 8 });
    const view = new Uint8Array(resizable, 2, 2);
    resizable.resize(1);
    await rejects(() => sftp.writeFile(path, view), "TypeError");
    if (typeof SharedArrayBuffer === "function") {
        await rejects(() => sftp.writeFile(path, new Uint8Array(new SharedArrayBuffer(1))), "TypeError");
    }
    check(sftp.readFileSync(path).join() === "0,255,42", "validation touched file");
    sftp.writeFileSync(path, Uint8Array.of(97));
    check(await sftp.readTextFile(path) === "a", "async text read");
    sftp.writeTextFileSync(path, "café 🌍");
    check(sftp.readTextFileSync(path, { maxBytes: 10 }) === "café 🌍", "sync UTF-8");
    await sftp.writeTextFile(path, "水", { maxBytes: 3 });
    check(await sftp.readTextFile(path) === "水", "async UTF-8");
    sftp.removeSync(path);
}
