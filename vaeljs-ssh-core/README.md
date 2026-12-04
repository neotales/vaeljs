# vaeljs-ssh-core

Engine-neutral synchronous SSH command-execution and SFTP core for the
`vael:ssh` module, designed to be shared by both the V8 runtime
(`vaeljs-core`) and the QuickJS runtime (`vaeljs-lite-core`).

This crate has zero JavaScript engine dependencies (`deno_core`, `deno_ast`,
`v8`, and `rquickjs` are absent) and zero `tokio` dependencies. Its direct
runtime dependencies are `neotales-ssh`, `thiserror`, and `zeroize` only.

```sh
cargo test --locked -p vaeljs-ssh-core
cargo clippy --locked -p vaeljs-ssh-core --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked -p vaeljs-ssh-core --no-deps
cargo tree --locked -p vaeljs-ssh-core -e normal
```

## Module surface

* `SPECIFIER`: `"vael:ssh"`
* `EXPORTS`: `connect`, `connectSync`, `MAX_COMMAND_BYTES`, `MAX_OUTPUT_BYTES`,
  `DEFAULT_CONNECT_TIMEOUT_MS`, `DEFAULT_EXEC_TIMEOUT_MS`
* `LITE_EXPORTS`: `connectSync`, `MAX_COMMAND_BYTES`, `MAX_OUTPUT_BYTES`,
  `DEFAULT_CONNECT_TIMEOUT_MS`, `DEFAULT_EXEC_TIMEOUT_MS`
* Core API: `ConnectOptions`, `AuthConfig`, `HostTrust`, `Connection` (`exec`,
  `sftp_stat`, `sftp_read_dir`, `sftp_mkdir`, `sftp_remove`, `sftp_rmdir`,
  `sftp_upload`, `sftp_download`, `is_closed`, `shutdown_handle`, `close`),
  `ShutdownHandle`, `ExecOutput`, `SftpStat`, `SftpDirEntry`,
  `SftpTransferOptions`, `SftpTransferResult`, `SshState`, `SshError`,
  `SshErrorCode`, `connect`, and `connect_with_cancel`

## Security and resource invariants

* **Mandatory host trust (zero TOFU)**: [`HostTrust`] requires exactly one of
  an explicit SSH-format Ed25519 host-key pin ([`HostTrust::host_key`]) or an
  explicit `known_hosts` document ([`HostTrust::known_hosts`]). There is no
  insecure fallback and no ambient `~/.ssh/known_hosts` lookup.
* **Explicit credentials and zeroization**: [`AuthConfig`] requires exactly one
  of a password (`Zeroizing<String>`), an in-memory private key
  (`Zeroizing<Vec<u8>>` in PKCS#8 DER/PEM or OpenSSH binary/PEM, with an
  optional `Zeroizing<String>` passphrase for OpenSSH containers only), or an
  explicit `Agent` opt-in (`agent: true` or `agentSocket`). Secrets are kept in
  `Zeroizing` buffers so every validation error return wipes Rust copies, and
  error messages never echo passwords, passphrases, key bytes, commands, stdout,
  paths, or peer banners.
* **Agent isolation**: `AuthConfig::Agent` connects only after the server's
  host key has been verified, using an explicit `socket` path if provided or the
  platform default (`SSH_AUTH_SOCK` on Unix, `\\.\pipe\openssh-ssh-agent`
  named pipe on Windows), tries at most `MAX_AGENT_IDENTITIES` (16) identities
  with at most two requests per identity, bounds `socket` to
  `MAX_AGENT_SOCKET_BYTES` (4096 bytes), enforces `deadline` across Unix socket
  and Windows pipe I/O, and never forwards the agent.
* **Bounded deadlines and sizes**: `connect_timeout` (default 15 s, max 120 s),
  `exec_timeout` (default 30 s, max 600 s), and `sftp_timeout` (default 60 s,
  max 600 s) bound TCP dialing, socket I/O inactivity, `exec` session loops,
  and SFTP operations. Inputs and transfers are bounded (`MAX_COMMAND_BYTES` =
  64 KiB, `MAX_OUTPUT_BYTES` = 8 MiB, `MAX_SFTP_PATH_BYTES` = 4096 bytes,
  `DEFAULT_SFTP_MAX_BYTES` = 64 MiB, `HARD_MAX_SFTP_BYTES` = 512 MiB,
  `MAX_SFTP_DIR_ENTRIES` = 100,000, `MAX_OPEN_CONNECTIONS` = 1024).
* **Fail-closed handle lifecycle & recoverable SFTP errors**: Any `exec` failure
  or fatal transport/session/timeout SFTP failure closes and drops the
  underlying transport and shuts down its shared [`ShutdownHandle`] TCP socket
  immediately; non-fatal `VAEL_SSH_SFTP`, `VAEL_SSH_ARGUMENT`, `VAEL_SSH_LIMIT`,
  `VAEL_SSH_BUSY` (concurrent operation rejection in host bindings), and local
  `VAEL_SSH_IO` SFTP errors keep the connection open for subsequent commands and
  SFTP operations.
* **Typed error codes**: [`SshError`] and [`SshErrorCode`] are
  `#[non_exhaustive]` and map every failure to the stable `VAEL_SSH_*` codes:
  `VAEL_SSH_ARGUMENT`, `VAEL_SSH_HOST_KEY_REQUIRED`, `VAEL_SSH_HOST_KEY`,
  `VAEL_SSH_KNOWN_HOSTS`, `VAEL_SSH_AUTH_METHOD`, `VAEL_SSH_CREDENTIAL`,
  `VAEL_SSH_AGENT`, `VAEL_SSH_CONNECT`, `VAEL_SSH_TIMEOUT`, `VAEL_SSH_HANDSHAKE`,
  `VAEL_SSH_AUTH`, `VAEL_SSH_SESSION`, `VAEL_SSH_LIMIT`, `VAEL_SSH_CLOSED`,
  `VAEL_SSH_BUSY`, `VAEL_SSH_IO`, `VAEL_SSH_SFTP`, and `VAEL_SSH_INTERNAL`.
