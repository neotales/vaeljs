//! End-to-end integration tests against real `sshd` and `ssh-agent`
//! processes on Unix (discovered across `/usr/sbin/sshd`, `/usr/bin/sshd`,
//! Homebrew/local prefixes, and `PATH`).

#![cfg(unix)]

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use vaeljs_std::ssh::{
    AuthConfig, ConnectOptions, DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS,
    HARD_MAX_SFTP_BYTES, HostTrust, MAX_AGENT_SOCKET_BYTES, MAX_OUTPUT_BYTES, MAX_SFTP_DIR_ENTRIES,
    MAX_SFTP_PATH_BYTES, SftpTransferOptions, SshErrorCode, SshState, Zeroizing, connect,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("vaeljs-ssh-{prefix}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("chmod temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn current_username() -> String {
    let out = Command::new("id").arg("-un").output().expect("run id -un");
    assert!(out.status.success(), "id -un failed");
    String::from_utf8(out.stdout)
        .expect("utf8 username")
        .trim()
        .to_owned()
}

fn free_loopback_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

struct SshTools {
    sshd: PathBuf,
    ssh_agent: PathBuf,
    ssh_keygen: PathBuf,
    ssh_add: PathBuf,
}

fn find_binary(name: &str, fallbacks: &[&str]) -> PathBuf {
    for candidate in fallbacks {
        let path = Path::new(candidate);
        if path.is_file() {
            return path.to_path_buf();
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!(
        "OpenSSH binary `{name}` not found in {fallbacks:?} or PATH; install openssh-server / openssh-client to run SSH integration tests"
    );
}

impl SshTools {
    fn find() -> Self {
        Self {
            sshd: find_binary(
                "sshd",
                &[
                    "/usr/sbin/sshd",
                    "/usr/bin/sshd",
                    "/opt/homebrew/sbin/sshd",
                    "/usr/local/sbin/sshd",
                ],
            ),
            ssh_agent: find_binary(
                "ssh-agent",
                &[
                    "/usr/bin/ssh-agent",
                    "/opt/homebrew/bin/ssh-agent",
                    "/usr/local/bin/ssh-agent",
                ],
            ),
            ssh_keygen: find_binary(
                "ssh-keygen",
                &[
                    "/usr/bin/ssh-keygen",
                    "/opt/homebrew/bin/ssh-keygen",
                    "/usr/local/bin/ssh-keygen",
                ],
            ),
            ssh_add: find_binary(
                "ssh-add",
                &[
                    "/usr/bin/ssh-add",
                    "/opt/homebrew/bin/ssh-add",
                    "/usr/local/bin/ssh-add",
                ],
            ),
        }
    }
}

fn generate_ed25519_keypair(ssh_keygen: &Path, path: &Path) {
    let status = Command::new(ssh_keygen)
        .args(["-t", "ed25519", "-N", "", "-q", "-f"])
        .arg(path)
        .status()
        .expect("run ssh-keygen");
    assert!(status.success(), "ssh-keygen failed for {path:?}");
}

fn parse_openssh_pub_blob(pub_path: &Path) -> Vec<u8> {
    let text = fs::read_to_string(pub_path).expect("read pub key");
    let mut parts = text.split_whitespace();
    let kind = parts.next().expect("key type");
    assert_eq!(kind, "ssh-ed25519");
    let b64 = parts.next().expect("base64 key");
    neotales_ssh::known_hosts::decode_base64(b64).expect("decode pub key blob")
}

struct TestSshd {
    _dir: TempDir,
    _sshd: ChildGuard,
    port: u16,
    username: String,
    host_key_blob: Vec<u8>,
    client_key_path: PathBuf,
    client_key_bytes: Vec<u8>,
}

impl TestSshd {
    fn start(tools: &SshTools, prefix: &str) -> Self {
        let dir = TempDir::new(prefix);
        let host_key_path = dir.path().join("ssh_host_ed25519_key");
        let client_key_path = dir.path().join("id_ed25519");
        generate_ed25519_keypair(&tools.ssh_keygen, &host_key_path);
        generate_ed25519_keypair(&tools.ssh_keygen, &client_key_path);
        fs::set_permissions(&host_key_path, fs::Permissions::from_mode(0o600))
            .expect("chmod host key");
        fs::set_permissions(&client_key_path, fs::Permissions::from_mode(0o600))
            .expect("chmod client key");

        let host_key_blob = parse_openssh_pub_blob(&dir.path().join("ssh_host_ed25519_key.pub"));
        let client_key_bytes = fs::read(&client_key_path).expect("read client private key");
        let client_pub = fs::read(dir.path().join("id_ed25519.pub")).expect("read client pub key");
        let auth_keys_path = dir.path().join("authorized_keys");
        fs::write(&auth_keys_path, client_pub).expect("write authorized_keys");
        fs::set_permissions(&auth_keys_path, fs::Permissions::from_mode(0o600))
            .expect("chmod authorized_keys");

        let port = free_loopback_port();
        let config_path = dir.path().join("sshd_config");
        let config = format!(
            "Port {port}\n\
             ListenAddress 127.0.0.1\n\
             HostKey {}\n\
             AuthorizedKeysFile {}\n\
             Subsystem sftp internal-sftp\n\
             StrictModes no\n\
             UsePAM no\n\
             PidFile none\n\
             PasswordAuthentication no\n\
             PubkeyAuthentication yes\n\
             KbdInteractiveAuthentication no\n\
             LogLevel ERROR\n",
            host_key_path.display(),
            auth_keys_path.display(),
        );
        fs::write(&config_path, config).expect("write sshd_config");

        let child = Command::new(&tools.sshd)
            .args(["-D", "-e", "-f"])
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sshd");
        let mut sshd = ChildGuard::new(child);

        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("socket addr");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(Some(status)) = sshd.child.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut stderr) = sshd.child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err_buf);
                }
                panic!("sshd exited early with {status}: {err_buf}");
            }
            if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for sshd on {addr}"
            );
            thread::sleep(Duration::from_millis(20));
        }

        Self {
            _dir: dir,
            _sshd: sshd,
            port,
            username: current_username(),
            host_key_blob,
            client_key_path,
            client_key_bytes,
        }
    }

    fn work_dir(&self) -> &Path {
        self._dir.path()
    }
}

struct TestAgent {
    _agent: ChildGuard,
    socket_path: PathBuf,
}

impl TestAgent {
    fn start(tools: &SshTools, dir: &Path, key_path: &Path) -> Self {
        let socket_path = dir.join("agent.sock");
        let child = Command::new(&tools.ssh_agent)
            .arg("-D")
            .arg("-a")
            .arg(&socket_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ssh-agent");
        let mut agent = ChildGuard::new(child);

        let deadline = Instant::now() + Duration::from_secs(5);
        while !socket_path.exists() {
            if let Ok(Some(status)) = agent.child.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut stderr) = agent.child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err_buf);
                }
                panic!("ssh-agent exited early with {status}: {err_buf}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for ssh-agent socket"
            );
            thread::sleep(Duration::from_millis(15));
        }

        let add_output = Command::new(&tools.ssh_add)
            .arg(key_path)
            .env("SSH_AUTH_SOCK", &socket_path)
            .output()
            .expect("run ssh-add");
        assert!(
            add_output.status.success(),
            "ssh-add failed: {}",
            String::from_utf8_lossy(&add_output.stderr)
        );

        Self {
            _agent: agent,
            socket_path,
        }
    }
}

#[test]
fn sshd_key_auth_exec_and_host_key_pin_verification() {
    let tools = SshTools::find();
    let sshd = TestSshd::start(&tools, "key-exec");

    let mut wrong_seed = [99_u8; 32];
    let wrong_blob = neotales_ssh::hostkey::Ed25519Signer::from_seed(&mut wrong_seed)
        .public_key_blob()
        .expect("valid other host key");

    let wrong_err = match connect(
        ConnectOptions::new(
            "127.0.0.1",
            sshd.port,
            &sshd.username,
            AuthConfig::PrivateKey {
                bytes: Zeroizing::new(sshd.client_key_bytes.clone()),
                passphrase: None,
            },
            HostTrust::host_key(&wrong_blob).expect("valid wrong pin"),
        )
        .with_connect_timeout(Duration::from_secs(5)),
    ) {
        Ok(_) => panic!("wrong host key must be rejected"),
        Err(err) => err,
    };
    assert_eq!(wrong_err.code(), SshErrorCode::HostKey);

    let mut conn = connect(
        ConnectOptions::new(
            "127.0.0.1",
            sshd.port,
            &sshd.username,
            AuthConfig::PrivateKey {
                bytes: Zeroizing::new(sshd.client_key_bytes.clone()),
                passphrase: None,
            },
            HostTrust::host_key(&sshd.host_key_blob).expect("valid host pin"),
        )
        .with_connect_timeout(Duration::from_secs(5))
        .with_exec_timeout(Duration::from_secs(30)),
    )
    .expect("connect with key auth");

    let out = conn
        .exec(b"printf 'hello-sshd'; printf 'warning' >&2")
        .expect("exec");
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"hello-sshd");
    assert_eq!(out.stderr, b"warning");

    let out = conn
        .exec(b"printf 'data'; printf 'failure' >&2; exit 42")
        .expect("exec");
    assert_eq!(out.status, 42);
    assert_eq!(out.stdout, b"data");
    assert_eq!(out.stderr, b"failure");

    let stderr_at_limit = format!(
        "awk 'BEGIN {{ for (i=0; i<{}; i++) printf \"%8192s\", \"\" }}' >&2",
        MAX_OUTPUT_BYTES / 8192
    );
    let at_limit = format!("printf 'data'; {stderr_at_limit}");
    let out = conn
        .exec(at_limit.as_bytes())
        .expect("independent stderr budget");
    assert_eq!(out.stdout, b"data");
    assert_eq!(out.stderr.len(), MAX_OUTPUT_BYTES);
    let over_limit = format!("{stderr_at_limit}; printf x >&2");
    assert_eq!(
        conn.exec(over_limit.as_bytes()).unwrap_err().code(),
        SshErrorCode::Limit
    );
    assert!(
        conn.is_closed(),
        "output overflow must close the connection"
    );
    conn.close();
}

#[test]
fn sshd_explicit_agent_socket_authenticates_without_process_env() {
    let tools = SshTools::find();
    let sshd = TestSshd::start(&tools, "agent-sock");
    let agent = TestAgent::start(&tools, sshd.work_dir(), &sshd.client_key_path);
    let sock_str = agent.socket_path.to_str().expect("utf8 socket path");

    // Confirm our process environment does NOT point SSH_AUTH_SOCK at this ephemeral agent.
    assert_ne!(
        std::env::var_os("SSH_AUTH_SOCK").as_deref(),
        Some(agent.socket_path.as_os_str())
    );

    // Validation checks on agent_socket options.
    let secret_path = "/tmp/secret-agent-socket-redacted-check";
    let auth = AuthConfig::agent_socket(secret_path);
    assert!(!format!("{auth:?}").contains(secret_path));
    assert_eq!(
        AuthConfig::from_parts_with_agent_socket(
            Some(Zeroizing::new("pw".to_owned())),
            None,
            false,
            Some(sock_str.to_owned()),
            None,
        )
        .unwrap_err()
        .code(),
        SshErrorCode::AuthMethod
    );
    assert_eq!(
        AuthConfig::from_parts_with_agent_socket(
            None,
            Some(Zeroizing::new(vec![1, 2, 3])),
            false,
            Some(sock_str.to_owned()),
            None,
        )
        .unwrap_err()
        .code(),
        SshErrorCode::AuthMethod
    );
    assert_eq!(
        AuthConfig::from_parts_with_agent_socket(None, None, true, Some(String::new()), None,)
            .unwrap_err()
            .code(),
        SshErrorCode::Argument
    );
    assert_eq!(
        AuthConfig::from_parts_with_agent_socket(
            None,
            None,
            false,
            Some("bad\0sock".to_owned()),
            None,
        )
        .unwrap_err()
        .code(),
        SshErrorCode::Argument
    );
    assert_eq!(
        AuthConfig::from_parts_with_agent_socket(
            None,
            None,
            false,
            Some("a".repeat(MAX_AGENT_SOCKET_BYTES + 1)),
            None,
        )
        .unwrap_err()
        .code(),
        SshErrorCode::Limit
    );

    let auth = AuthConfig::from_parts_with_agent_socket(
        None,
        None,
        false,
        Some(sock_str.to_owned()),
        None,
    )
    .expect("valid explicit agent socket");

    let mut conn = connect(
        ConnectOptions::new(
            "127.0.0.1",
            sshd.port,
            &sshd.username,
            auth,
            HostTrust::host_key(&sshd.host_key_blob).expect("host pin"),
        )
        .with_connect_timeout(Duration::from_secs(5))
        .with_exec_timeout(Duration::from_secs(5)),
    )
    .expect("connect via explicit agentSocket");

    let out = conn.exec(b"printf 'agent-ok'").expect("exec via agent");
    assert_eq!(out.status, 0);
    assert_eq!(out.stdout, b"agent-ok");
    conn.close();

    // Agent socket is NEVER contacted before server host-key pin verification succeeds.
    let listener = std::os::unix::net::UnixListener::bind(sshd.work_dir().join("untouched.sock"))
        .expect("bind untouched sock");
    listener.set_nonblocking(true).expect("nonblocking");
    let untouched_path = sshd.work_dir().join("untouched.sock");
    let mut wrong_seed = [88_u8; 32];
    let wrong_blob = neotales_ssh::hostkey::Ed25519Signer::from_seed(&mut wrong_seed)
        .public_key_blob()
        .expect("valid other host key");
    let host_err = match connect(
        ConnectOptions::new(
            "127.0.0.1",
            sshd.port,
            &sshd.username,
            AuthConfig::agent_socket(untouched_path.to_str().expect("utf8")),
            HostTrust::host_key(&wrong_blob).expect("wrong pin"),
        )
        .with_connect_timeout(Duration::from_secs(5)),
    ) {
        Ok(_) => panic!("wrong host key must fail before touching agent"),
        Err(err) => err,
    };
    assert_eq!(host_err.code(), SshErrorCode::HostKey);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "agent socket must not be contacted when host-key verification fails"
    );
}

#[test]
fn sshd_sftp_full_roundtrip_limits_atomicity_and_error_recovery() {
    let tools = SshTools::find();
    let sshd = TestSshd::start(&tools, "sftp-roundtrip");
    let local_dir = sshd.work_dir().join("local");
    let remote_root = sshd.work_dir().join("remote-area");
    fs::create_dir_all(&local_dir).expect("create local dir");

    let mut conn = connect(
        ConnectOptions::new(
            "127.0.0.1",
            sshd.port,
            &sshd.username,
            AuthConfig::PrivateKey {
                bytes: Zeroizing::new(sshd.client_key_bytes.clone()),
                passphrase: None,
            },
            HostTrust::host_key(&sshd.host_key_blob).expect("host pin"),
        )
        .with_connect_timeout(Duration::from_secs(5))
        .with_exec_timeout(Duration::from_secs(5))
        .with_sftp_timeout(Duration::from_secs(15)),
    )
    .expect("connect");

    let remote_root_str = remote_root.to_str().expect("utf8 remote root");
    let remote_file = remote_root.join("payload.bin");
    let remote_file_str = remote_file.to_str().expect("utf8 remote file");

    // Pre-flight remote_path validation leaves connection open.
    for bad_path in ["", "bad\0path", &"x".repeat(MAX_SFTP_PATH_BYTES + 1)] {
        assert_eq!(
            conn.sftp_stat(bad_path).unwrap_err().code(),
            SshErrorCode::Argument
        );
    }
    assert!(!conn.is_closed());

    // mkdir + stat
    conn.sftp_mkdir(remote_root_str, Some(0o750))
        .expect("sftp_mkdir");
    let dir_stat = conn.sftp_stat(remote_root_str).expect("sftp_stat dir");
    assert!(dir_stat.is_dir);
    assert!(!dir_stat.is_file);
    assert!(!dir_stat.is_symlink);

    // Multi-chunk (>128 KiB) binary payload upload.
    let payload: Vec<u8> = (0..(160 * 1024 + 313))
        .map(|i| ((i * 31 + 7) % 256) as u8)
        .collect();
    let memory_path = remote_root.join("memory.bin");
    let memory_path = memory_path.to_str().unwrap();
    let write_options = vaeljs_std::ssh::SftpWriteOptions {
        max_bytes: payload.len() as u64,
        overwrite: false,
        mode: Some(0o600),
    };
    conn.sftp_write_file(memory_path, &payload, &write_options)
        .unwrap();
    assert_eq!(
        fs::metadata(memory_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        conn.sftp_read_file(memory_path, payload.len() as u64, false)
            .unwrap(),
        payload
    );
    assert_eq!(
        conn.sftp_read_file(memory_path, payload.len() as u64 - 1, false)
            .unwrap_err()
            .code(),
        SshErrorCode::Limit
    );
    assert_eq!(
        conn.sftp_read_text_file(memory_path, payload.len() as u64, false)
            .unwrap_err()
            .code(),
        SshErrorCode::InvalidUtf8
    );
    assert_eq!(
        conn.sftp_write_file(memory_path, b"replacement", &write_options)
            .unwrap_err()
            .code(),
        SshErrorCode::Sftp
    );
    conn.sftp_write_file(memory_path, "café 🌍".as_bytes(), &Default::default())
        .unwrap();
    assert_eq!(
        conn.sftp_read_text_file(memory_path, 10, false).unwrap(),
        "café 🌍"
    );
    conn.sftp_remove(memory_path).unwrap();
    assert!(!conn.is_closed());

    let local_src = local_dir.join("src.bin");
    {
        let mut f = fs::File::create(&local_src).expect("create local src");
        f.write_all(&payload).expect("write local src");
        f.sync_all().expect("sync local src");
    }

    let up_res = conn
        .sftp_upload(
            &local_src,
            remote_file_str,
            &SftpTransferOptions {
                max_bytes: 1024 * 1024,
                overwrite: true,
                mode: Some(0o640),
                follow_symlinks: false,
            },
        )
        .expect("sftp_upload");
    assert_eq!(up_res.bytes_transferred, payload.len() as u64);

    // Upload with overwrite: false must fail with VAEL_SSH_SFTP and leave connection open.
    let overwrite_err = conn
        .sftp_upload(
            &local_src,
            remote_file_str,
            &SftpTransferOptions {
                overwrite: false,
                ..SftpTransferOptions::default()
            },
        )
        .expect_err("overwrite: false must refuse existing remote file");
    assert_eq!(overwrite_err.code(), SshErrorCode::Sftp);
    assert!(!conn.is_closed());

    // Upload exceeding max_bytes fails with Limit and leaves connection open.
    let limit_up_err = conn
        .sftp_upload(
            &local_src,
            remote_file_str,
            &SftpTransferOptions {
                max_bytes: 1024,
                ..SftpTransferOptions::default()
            },
        )
        .expect_err("oversized upload must fail with Limit");
    assert_eq!(limit_up_err.code(), SshErrorCode::Limit);
    assert!(!conn.is_closed());

    // Local symlink upload is refused when follow_symlinks == false.
    let local_link = local_dir.join("src-link.bin");
    std::os::unix::fs::symlink(&local_src, &local_link).expect("create symlink");
    let link_err = conn
        .sftp_upload(
            &local_link,
            remote_file_str,
            &SftpTransferOptions::default(),
        )
        .expect_err("symlink upload must fail");
    assert_eq!(link_err.code(), SshErrorCode::Io);
    assert!(!conn.is_closed());

    // stat uploaded file
    let file_stat = conn.sftp_stat(remote_file_str).expect("sftp_stat file");
    assert_eq!(file_stat.size, payload.len() as u64);
    assert!(file_stat.is_file);
    assert!(!file_stat.is_dir);
    assert!(!file_stat.is_symlink);
    assert_eq!(file_stat.permissions.map(|p| p & 0o777), Some(0o640));

    // read_dir excludes "." and ".." and enforces max_entries.
    let entries = conn
        .sftp_read_dir(remote_root_str, None)
        .expect("sftp_read_dir");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "payload.bin");
    assert_eq!(entries[0].stat.size, payload.len() as u64);
    assert!(!entries.iter().any(|e| e.name == "." || e.name == ".."));

    let dir_limit_err = conn
        .sftp_read_dir(remote_root_str, Some(0))
        .expect_err("max_entries exceeded must fail with Limit");
    assert_eq!(dir_limit_err.code(), SshErrorCode::Limit);
    assert!(!conn.is_closed());

    // Download round-trip & verify byte-identical + zero leftover temp files.
    let dl_dir = local_dir.join("downloads");
    fs::create_dir_all(&dl_dir).expect("create downloads dir");
    let dl_path = dl_dir.join("downloaded.bin");
    let dl_res = conn
        .sftp_download(
            remote_file_str,
            &dl_path,
            &SftpTransferOptions {
                max_bytes: 1024 * 1024,
                overwrite: false,
                mode: Some(0o600),
                follow_symlinks: false,
            },
        )
        .expect("sftp_download");
    assert_eq!(dl_res.bytes_transferred, payload.len() as u64);
    assert_eq!(fs::read(&dl_path).expect("read downloaded"), payload);
    assert_eq!(
        fs::read_dir(&dl_dir).expect("read dl_dir").count(),
        1,
        "no leftover temp files after download"
    );

    // Download with overwrite: false to existing destination fails with Io and keeps file intact.
    let no_clobber_err = conn
        .sftp_download(
            remote_file_str,
            &dl_path,
            &SftpTransferOptions {
                overwrite: false,
                ..SftpTransferOptions::default()
            },
        )
        .expect_err("overwrite: false must refuse existing local file");
    assert_eq!(no_clobber_err.code(), SshErrorCode::Io);
    assert!(!conn.is_closed());
    assert_eq!(fs::read_dir(&dl_dir).expect("read dl_dir").count(), 1);

    // Download exceeding max_bytes fails with Limit and leaves ZERO temp files.
    let dl_over_limit = dl_dir.join("too-big.bin");
    let dl_limit_err = conn
        .sftp_download(
            remote_file_str,
            &dl_over_limit,
            &SftpTransferOptions {
                max_bytes: 1024,
                overwrite: true,
                ..SftpTransferOptions::default()
            },
        )
        .expect_err("download exceeding max_bytes must fail with Limit");
    assert_eq!(dl_limit_err.code(), SshErrorCode::Limit);
    assert!(!dl_over_limit.exists());
    assert_eq!(
        fs::read_dir(&dl_dir).expect("read dl_dir").count(),
        1,
        "failed download must clean up sibling temp file"
    );
    assert!(!conn.is_closed());

    // Missing remote file returns VAEL_SSH_SFTP without echoing path and leaves connection healthy for exec.
    let missing_path = format!("{remote_root_str}/does-not-exist-secret-name.bin");
    let missing_err = conn
        .sftp_stat(&missing_path)
        .expect_err("missing remote file must fail");
    assert_eq!(missing_err.code(), SshErrorCode::Sftp);
    assert!(
        !missing_err
            .to_string()
            .contains("does-not-exist-secret-name")
    );
    assert!(!conn.is_closed());

    let follow_up = conn.exec(b"printf 'still-alive'").expect("follow-up exec");
    assert_eq!(follow_up.status, 0);
    assert_eq!(follow_up.stdout, b"still-alive");

    // Remote symlink download respects follow_symlinks flag.
    let remote_symlink = remote_root.join("link.bin");
    let remote_symlink_str = remote_symlink.to_str().expect("utf8 symlink");
    std::os::unix::fs::symlink(&remote_file, &remote_symlink).expect("create remote symlink");
    let dl_symlink_dest = dl_dir.join("via-symlink.bin");
    let sym_deny_err = conn
        .sftp_download(
            remote_symlink_str,
            &dl_symlink_dest,
            &SftpTransferOptions::default(),
        )
        .expect_err("remote symlink must be refused when follow_symlinks is false");
    assert_eq!(sym_deny_err.code(), SshErrorCode::Sftp);
    assert!(!dl_symlink_dest.exists());
    assert!(!conn.is_closed());

    let sym_ok = conn
        .sftp_download(
            remote_symlink_str,
            &dl_symlink_dest,
            &SftpTransferOptions {
                follow_symlinks: true,
                ..SftpTransferOptions::default()
            },
        )
        .expect("remote symlink download succeeds when follow_symlinks is true");
    assert_eq!(sym_ok.bytes_transferred, payload.len() as u64);
    assert_eq!(
        fs::read(&dl_symlink_dest).expect("read symlink dl"),
        payload
    );
    conn.sftp_remove(remote_symlink_str)
        .expect("remove remote symlink");

    // remove + rmdir
    conn.sftp_remove(remote_file_str).expect("sftp_remove");
    conn.sftp_rmdir(remote_root_str).expect("sftp_rmdir");
    let after_rm = conn
        .sftp_stat(remote_root_str)
        .expect_err("removed dir must not stat");
    assert_eq!(after_rm.code(), SshErrorCode::Sftp);
    assert!(!conn.is_closed());

    conn.close();

    // Verify SshState keeps handle open on non-fatal VAEL_SSH_SFTP and verifies default constants.
    assert_eq!(DEFAULT_SFTP_MAX_BYTES, 512 * 1024 * 1024);
    assert_eq!(HARD_MAX_SFTP_BYTES, 512 * 1024 * 1024);
    assert_eq!(MAX_SFTP_DIR_ENTRIES, 100_000);
    assert_eq!(DEFAULT_SFTP_TIMEOUT_MS, 60_000);

    let mut state = SshState::new();
    let id = state
        .connect(
            ConnectOptions::new(
                "127.0.0.1",
                sshd.port,
                &sshd.username,
                AuthConfig::PrivateKey {
                    bytes: Zeroizing::new(sshd.client_key_bytes.clone()),
                    passphrase: None,
                },
                HostTrust::host_key(&sshd.host_key_blob).expect("host pin"),
            )
            .with_connect_timeout(Duration::from_secs(5))
            .with_exec_timeout(Duration::from_secs(5)),
        )
        .expect("state connect");
    assert_eq!(
        state
            .sftp_stat(id, "/nonexistent-vael-ssh-state-test")
            .unwrap_err()
            .code(),
        SshErrorCode::Sftp
    );
    assert!(
        state.is_open(id),
        "SshState must keep handle open after non-fatal VAEL_SSH_SFTP"
    );
    let out = state.exec(id, b"printf 'state-ok'").expect("state exec");
    assert_eq!(out.stdout, b"state-ok");
    assert!(state.close(id));
}
