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
        Err(io::ErrorKind::BrokenPipe.into())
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
