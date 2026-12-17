use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

struct Chunks {
    remaining: &'static [u8],
    lengths: Vec<usize>,
    interrupted: bool,
}

impl Read for Chunks {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        assert_eq!(buffer.len(), 2, "only the validated view may consume input");
        let n = self.remaining.read(buffer)?;
        self.lengths.push(n);
        Ok(n)
    }
}

const BYTES: &[u8] = &[0x00, 0xff, 0xc3, 0x28, 0x0a];

fn profiles() -> impl Iterator<Item = (&'static str, RuntimeOptions)> {
    [("N", false, false), ("C", true, false), ("G", true, true)]
        .into_iter()
        .filter(|(_, compat, _)| !*compat || cfg!(feature = "node-compat"))
        .map(|(name, compat, globals)| {
            (
                name,
                RuntimeOptions::new()
                    .with_node_compat(compat)
                    .with_node_globals(globals),
            )
        })
}

#[test]
fn stdin_retries_interrupted_and_preserves_short_reads() {
    for (profile, options) in profiles() {
        let input = Arc::new(Mutex::new(Chunks {
            remaining: BYTES,
            lengths: Vec::new(),
            interrupted: false,
        }));
        let out = Arc::new(Mutex::new(Vec::new()));
        let err = Arc::new(Mutex::new(Vec::new()));
        Runtime::with_options(
            options
                .with_stdin(Arc::clone(&input))
                .with_stdout(Arc::clone(&out))
                .with_stderr(Arc::clone(&err)),
        )
        .unwrap()
        .run_source(
            "stdio-pipe.mjs",
            include_str!("../js/fixtures/stdio_pipe.mjs"),
        )
        .unwrap();
        let reader = input.lock().unwrap();
        assert!(reader.interrupted);
        assert_eq!(reader.lengths, [2, 2, 1, 0]);
        assert_eq!(*out.lock().unwrap(), BYTES);
        assert_eq!(*err.lock().unwrap(), [0xc3, 0xa9]);
        println!("{profile}: stdin read counts {:?}", reader.lengths);
    }
}

struct Fails;

impl Read for Fails {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}

impl Write for Fails {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("simulated write failure"))
    }

    fn flush(&mut self) -> io::Result<()> {
        unreachable!("write failure must short-circuit flush")
    }
}

struct FailsFlush(usize);

impl Write for FailsFlush {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert_eq!(bytes.first(), Some(&b'x'));
        self.0 += 1;
        Ok(1)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("simulated flush failure"))
    }
}

struct BrokenPipeWriter;

impl Write for BrokenPipeWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
}

fn assert_input_error(options: RuntimeOptions, code: &str, check_output: bool) {
    let source = format!(
        r#"
import {{ stdin, stdout, stderr }} from "vael:stdio";
function expect(code, run) {{
    try {{ run(); }} catch (err) {{
        if (err.name === "StdioError" && err.code === code) return;
        throw err;
    }}
    throw new Error(`missing ${{code}}`);
}}
const target = new Uint8Array([9]);
expect("{code}", () => stdin.readSync(target));
if (target[0] !== 9 || stdin.closed) throw new Error("failed read changed state");
if ({check_output}) {{
    expect("VAEL_STDIO_WRITE", () => stdout.writeSync("x"));
    expect("VAEL_STDIO_WRITE", () => stderr.writeSync("xx"));
}}
"#,
    );
    Runtime::with_options(options)
        .unwrap()
        .run_source("stdio-failure.mjs", &source)
        .unwrap();
}

#[test]
fn unavailable_stdin_and_failed_host_io_never_succeed() {
    for (_, options) in profiles() {
        assert_input_error(options.clone(), "VAEL_STDIO_UNAVAILABLE", false);
        let short_writer = Arc::new(Mutex::new(FailsFlush(0)));
        assert_input_error(
            options
                .with_stdin(Arc::new(Mutex::new(Fails)))
                .with_stdout(Arc::new(Mutex::new(Fails)))
                .with_stderr(Arc::clone(&short_writer)),
            "VAEL_STDIO_READ",
            true,
        );
        assert_eq!(short_writer.lock().unwrap().0, 2);
    }
}

#[test]
fn broken_pipe_writes_are_benign() {
    let mut options = RuntimeOptions::new().with_stdout(Arc::new(Mutex::new(BrokenPipeWriter)));
    options = options.with_stderr(Arc::new(Mutex::new(BrokenPipeWriter)));
    Runtime::with_options(options)
        .unwrap()
        .run_source(
            "stdio-broken-pipe.mjs",
            r#"
import { stdout, stderr } from "vael:stdio";
if (stdout.writeSync("x") !== 1) throw new Error("stdout broken pipe did not report accepted bytes");
if (stderr.writeSync("xy") !== 2) throw new Error("stderr broken pipe did not report accepted bytes");
"#,
        )
        .unwrap();
}

#[test]
fn poisoned_input_lock_is_a_read_error() {
    let input = Arc::new(Mutex::new(io::empty()));
    let held = Arc::clone(&input);
    assert!(
        std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("intentionally poison the input mutex");
        })
        .join()
        .is_err()
    );
    assert_input_error(
        RuntimeOptions::new().with_stdin(input),
        "VAEL_STDIO_READ",
        false,
    );
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn workers_inherit_stdout_and_stderr_sinks() {
    let out = Arc::new(Mutex::new(Vec::new()));
    let err = Arc::new(Mutex::new(Vec::new()));
    Runtime::with_options(
        RuntimeOptions::new()
            .with_worker_host(true)
            .with_stdout(Arc::clone(&out))
            .with_stderr(Arc::clone(&err)),
    )
    .unwrap()
    .run_source(
        "stdio-worker-sinks.mjs",
        r#"
        import { Worker } from "node:worker_threads";
        const worker = new Worker(`
            import { parentPort } from "node:worker_threads";
            import { stdout, stderr } from "vael:stdio";
            stdout.writeSync("worker-out");
            stderr.writeSync("worker-err");
            console.log("worker-console-out");
            console.error("worker-console-err");
            parentPort.close();
        `, { eval: true });
        await new Promise((resolve, reject) => {
            worker.once("exit", resolve);
            worker.once("error", reject);
        });
        "#,
    )
    .unwrap();
    let out = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    let err = String::from_utf8(err.lock().unwrap().clone()).unwrap();
    assert!(out.contains("worker-out"), "stdout sink missed worker stdio: {out:?}");
    assert!(
        out.contains("worker-console-out"),
        "stdout sink missed worker console: {out:?}"
    );
    assert!(err.contains("worker-err"), "stderr sink missed worker stdio: {err:?}");
    assert!(
        err.contains("worker-console-err"),
        "stderr sink missed worker console: {err:?}"
    );
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn workers_do_not_inherit_standard_input() {
    Runtime::with_options(
        RuntimeOptions::new()
            .with_worker_host(true)
            .with_stdin(Arc::new(Mutex::new(io::Cursor::new([7])))),
    )
    .unwrap()
    .run_source(
        "stdio-worker.mjs",
        r#"
        import { Worker } from "node:worker_threads";
        import { stdin } from "vael:stdio";
        const worker = new Worker(`
            import { parentPort } from "node:worker_threads";
            import { stdin } from "vael:stdio";
            let result;
            try { result = stdin.readSync(new Uint8Array(1)); }
            catch (error) { result = error.code; }
            parentPort.postMessage(result);
            parentPort.close();
        `, { eval: true });
        const result = await new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
        });
        if (result !== "VAEL_STDIO_UNAVAILABLE") throw new Error("worker inherited stdin");
        const target = new Uint8Array(1);
        if (stdin.readSync(target) !== 1 || target[0] !== 7) throw new Error("parent stdin");
        "#,
    )
    .unwrap();
}
