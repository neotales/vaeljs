// The `ssh` built-in module as seen by
// `import { connect, connectSync } from "vael:ssh"`.
//
// The implementation lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/ssh.rs`.
// This file only re-exports the public values, so every named export is the
// same value as the matching property of `Vael.getBuiltInModule("vael:ssh")`. Nothing
// here reaches the private module registry: it reads the public module object
// and binds its properties.
//
// The exported list must match the properties of the `ssh` object in `vael.js`.
// `vaeljs-core/tests/ssh.rs` asserts that the two lists are identical and that
// each export is identity-equal to the registry property.
//
// This is the async-first and synchronous SSH command-execution and SFTP slice
// (`conn.exec`, `conn.execSync`,
// `conn.sftp.{stat,statSync,readDir,readDirSync,mkdir,mkdirSync,remove,removeSync,rmdir,rmdirSync,upload,uploadSync,download,downloadSync}`,
// `conn.close`, `conn.closeSync`, `[Symbol.asyncDispose]`, `[Symbol.dispose]`).
// It is not a shell, PTY, SCP, port forwarder, or agent-forwarding client, and
// it does not read `ssh_config`, identity files, or `~/.ssh/known_hosts`. Host
// trust is mandatory: `connect` / `connectSync` require exactly one of `hostKey`
// (an Ed25519 SSH key blob as a Uint8Array) or `knownHosts` (the text of a
// known-hosts document). Authentication is exactly one of a password, an
// in-memory private key, or an explicit agent opt-in (`agent: true` or
// `agentSocket`); only that opt-in contacts `agentSocket`, `SSH_AUTH_SOCK`
// (Unix), or the Windows OpenSSH agent named pipe (`\\.\pipe\openssh-ssh-agent`),
// and only after the host key is trusted. There is no insecure default.
//
// The module namespace object is immutable by the language, and the module
// object behind it is frozen, so neither path can replace `connect`,
// `connectSync`, or a constant. Adding a property to an exported function is
// visible through both paths because they share the same function.
const ssh = Vael.getBuiltInModule("vael:ssh");

export const connect = ssh.connect;
export const connectSync = ssh.connectSync;
export const MAX_COMMAND_BYTES = ssh.MAX_COMMAND_BYTES;
export const MAX_OUTPUT_BYTES = ssh.MAX_OUTPUT_BYTES;
export const DEFAULT_CONNECT_TIMEOUT_MS = ssh.DEFAULT_CONNECT_TIMEOUT_MS;
export const DEFAULT_EXEC_TIMEOUT_MS = ssh.DEFAULT_EXEC_TIMEOUT_MS;
