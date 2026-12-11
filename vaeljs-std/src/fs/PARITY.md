# Native filesystem parity integration

All symbols below import from `vaeljs_std::fs`. The backend is synchronous and
engine-neutral. W3/W4 must schedule owned work; calling these on an engine thread
does not make disk I/O asynchronous.

## Additive API

- Metadata: `FsFileInfo`, `stat_rich`, `lstat_rich`, `fstat_rich`.
- Options: `WriteFileOptions`, `AtomicFileOptions`, `CopyTreeOptions`,
  `MoveOptions`, `MakeTempOptions`, `OpenHandleOptions`, `NativeWalkOptions`.
- Path operations: `rm`, `mkdir_with_mode`, `write_file_with_options`,
  `write_text_file_with_options`, `write_file_atomic_with_options`,
  `copy_file_with_options`, `copy_entry`, `move_entry`, `ensure_dir`,
  `ensure_file`, `ensure_link`, `ensure_symlink`, `symlink_with_options`, `empty_dir`, `link`, `chown`,
  `utime`, `isdir`, `isfile`, `mktemp`, `mkdtemp`, `readdir_sorted`.
- Cancellation: `read_file_cancellable`, `read_text_file_cancellable`,
  `write_file_cancellable`, `write_text_file_cancellable`,
  `write_file_atomic_cancellable`. The optional borrowed `AtomicBool` must
  outlive the blocking job. Checkpoints use acquire loads and <=64 KiB slices.
- Process: `ProcessFsContext`, `creation_gate`, `cwd`, `uid`, `gid`, `umask`.
- Resources: `FileResourceTable`, opaque `FileHandleId`, `FileLease`,
  `FileReservation`, `MAX_FILE_RESOURCES` (256), `MAX_HANDLE_BYTES` (1 MiB).
- Traversal: `NativeWalk`, `WalkEntry`, `WalkError`.
- Canonical metadata inventories: `JS_EXPORTS`, `TYPE_EXPORTS`.
- New error variants/codes: `Aborted`, `BadResource`, `Unsupported`;
  `FsError::SubdirectoryMove` distinguishes the JS subclass without a new code.
  `FsError::is_cross_device()` examines the preserved native cause.

Existing exports, option/metadata struct shapes and `FdTable` are retained.
In particular, legacy `copy_file` preserves Node's same-file no-op; the strict
parity `copy_file_with_options` rejects self-copy. Existing `EXPORTS` remains the
14-name legacy inventory until coordinated integration switches it. Bind the JS
symlink operation to `symlink_with_options` for optional Windows inference and
junction refusal; legacy `symlink` retains Node's existing kind mapping.

## Scheduling and shutdown

Call `table.acquire(id)` **at invocation before dispatch**, then move the
`FileLease` into the blocking job. Lease methods never hold a table-wide mutex
over I/O. Dropping the lease restores the idle resource, unless finalized or
shut down. A second acquisition or explicit close while busy is BAD_RESOURCE.
Explicit close is idempotent for old closed tokens, without touching reused slots.
Tokens include private runtime identity, slot and non-recycled generation.

`finalize(id)` marks Closing and defers physical close until the lease drops.
`close_all()` permanently shuts down the table; active leases retain ownership,
are not reused, and reject subsequent operations. Runtime teardown must also
signal its cancellation flags and collect jobs before freeing engine state.
Use `lease.lock_cancellable(exclusive, cancel)` for async lock acquisition;
`table.lock`/`lease.lock` are synchronous and can block.

Use `table.reserve()` for other live native path/stream temporary handles.
Reserve **before** any side effects and retain the RAII reservation until the
handle has closed. Resource open reserves internally. Apply stream-path modes
through `lease.set_mode`/`table.set_mode`, not path-based chmod. The JS FsFile
facade must not expose this adapter-only method.

Bindings own branded receivers, input snapshots, buffer copy-back, stream
direction ownership and JS-safe numeric conversion. Native full-width metadata
must not be rounded to JS numbers; reject oversized required size/dev values and
make oversized nullable fields null. Rust unsigned lengths cannot express
negative values; bindings reject negative truncate lengths before conversion.
Capture native cwd when validating queued relative paths, before dispatch.

## Walk and process seams

`NativeWalk` delays I/O until iteration, wraps failures once with the outer root,
and snapshots only bounded directories. Call `skip_descendants()` immediately
after a yielded directory to implement skip/prune. Apply emission-only filters
without pruning. `next_batch` caps results at 256; adapters needing per-entry
prune decisions must consume `next` individually. Depth 64 and 65,536 inspected
entries are hard ceilings; smaller explicit depth is a normal stop.

The process gate is **innermost**, never held while acquiring runtime/resource
mutexes or over writes/long copies. Host runtime provenance survives worker-pool
dispatch; workers may query but not mutate the mask. W2 gates its owned creation
sites. W6 must connect frozen FdTable, Node, archive and Unix-user entrypoints
before exposing mask mutation. Third-party native code must coordinate separately.

## Platform and safety boundary

All newly added Rust modules forbid unsafe code. The authoritative specification
preserves existing audited Windows identity/ACL FFI; the brief's blanket
whole-crate forbid conflicts with that specification and its ACL ownership fence.
No existing unsafe block is added or widened here.

Linux/Apple use safe Rustix NOREPLACE. Atomic publication falls back to exclusive
hard links if NOREPLACE is unavailable; it never checks then replaces. On targets
without a safe exclusive rename primitive (including the current Windows
dependency set), default no-clobber high-level move returns UNSUPPORTED rather
than using std's potentially replacing rename. Direct `rename` keeps native rules.
Parity Windows junction creation is explicitly UNSUPPORTED; directory timestamp setting
uses std backup-semantics/write-attributes flags.

Unix rich metadata uses native full-width identities and actual independent
timestamps. Windows Unix-only fields are absent; dev is zero when volume identity
is not available through safe stable metadata. Existing legacy projections stay
unchanged. Windows/macOS behavior still needs native platform-runner evidence;
Linux-only checks are not cross-platform acceptance.

## Diagnoses fixed

- Atomic hard-link failure previously allowed a racy check-then-replacing rename.
  Both legacy and parity atomic writes now share exclusive publication.
- Collapsing `alias/..` before resolving the alias bypassed descendant guards.
  A failing direct-Rust reproduction established the wrong move error; component
  resolution now precedes parent traversal, also protecting legacy recursive copy.
- A trailing slash made new no-follow helpers inspect a directory link's target.
  A failing emptyDir reproduction proved the traversal; ensure/copy/move/empty
  helpers now reuse the established terminal no-follow normalization.
- Dev-dependency feature unification hid a Rustix no-std compile failure.
  C-string paths and explicit errno conversion work with the production feature set.

Private unit-only injections cover EXDEV copy success/failure, failed source
removal, unavailable exclusive-publication primitives, entropy/collision failures,
bounded copy/enumeration, cancellation checkpoints and write-zero.

## Verification

Linux x86_64, Rust 1.100.0; all commands ran with the workstream's dedicated
temporary/target directories and two Cargo build jobs:

- `cargo +1.100.0 test --locked -p vaeljs-std --features fs`: **92 passed**:
  20 unit, 16 unchanged legacy fs, 6 unchanged ACL, 32 parity integration,
  18 doctests; zero failed/ignored. The integration suite additionally launches
  two successful one-test child-process lock probes.
- `cargo +1.100.0 check --locked -p vaeljs-node-core`: passed.
- `cargo +1.100.0 test --locked -p vaeljs-node-core --test fs_phase3`:
  **6 passed**, zero failed/ignored.
- `cargo +1.100.0 clippy --locked -p vaeljs-std --features fs --all-targets -- -D warnings`:
  passed without warnings.
- `cargo +1.100.0 test --locked -p vaeljs-std --no-default-features`:
  passed, **0 tests** (unit/integration/doctest feature-off checks).
- `cargo +1.100.0 fmt --all --check` and `git diff --check`: passed.
