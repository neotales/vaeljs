# vaeljs-sqlite

Engine-neutral synchronous SQLite backend shared by the V8 (`vaeljs-core`) and
QuickJS (`vaeljs-lite-core`) implementations of `node:sqlite`.

The crate owns the safe `rusqlite` connection, statement preparation, binding,
row decoding, limits, the mandatory VaelJS authorizer baseline, user-defined
function and aggregate registration, serialization, and online backup. Engine
crates only translate JavaScript values into [`SqlValue`] and JavaScript
callbacks into the `Send + Sync` callback traits defined here.

The crate is native-only: it is absent from `wasm32` builds and from
`vaeljs-lite-core --no-default-features`. It never depends on `v8`,
`rquickjs`, `tokio`, or `hyper`.
