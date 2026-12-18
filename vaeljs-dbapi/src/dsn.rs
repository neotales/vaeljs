//! Strict, credential-redacting database DSN parser.
//!
//! Supported schemes:
//! - `sqlite:` / `sqlite://`
//! - `postgres://` / `postgresql://`
//! - `mysql://`
//! - `mariadb://`
//! - `mssql://` / `sqlserver://`
//!
//! Errors are fixed static descriptions (`ErrorKind::Config`) and never echo
//! DSN strings, passwords, hosts, user names, or filesystem paths.

use std::time::Duration;

use url::Url;

use crate::config::{DbConfig, Driver, NetworkConfig, SqliteConfig, TlsMode};
use crate::error::Error;

/// Parses a database DSN string into a validated [`DbConfig`].
///
/// # Errors
/// Returns [`crate::ErrorKind::Config`] for empty input, NUL/control bytes,
/// unsupported schemes, missing required components, invalid ports/timeouts,
/// conflicting TLS options, or unknown query parameters. No part of the input
/// DSN is echoed in errors.
pub fn parse_dsn(dsn: &str) -> Result<DbConfig, Error> {
    if dsn.is_empty() || dsn.contains('\0') || dsn.chars().any(char::is_control) {
        return Err(Error::config(
            "DSN must be non-empty and free of NUL or control characters",
        ));
    }

    if dsn
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"sqlite:"))
    {
        let rest = dsn
            .get(7..)
            .ok_or_else(|| Error::config("DSN must include a supported scheme"))?;
        return parse_sqlite_dsn(rest);
    }

    let Some((scheme_raw, _rest)) = dsn.split_once("://") else {
        return Err(Error::config("DSN must include a supported scheme"));
    };

    let driver = match scheme_raw.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Driver::Postgres,
        "mysql" => Driver::MySql,
        "mariadb" => Driver::MariaDb,
        "mssql" | "sqlserver" => Driver::Mssql,
        _ => return Err(Error::config("unsupported DSN scheme")),
    };

    parse_network_dsn(dsn, driver)
}

fn parse_sqlite_dsn(after_scheme: &str) -> Result<DbConfig, Error> {
    let (raw_path, query_part) = match after_scheme.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (after_scheme, None),
    };

    if raw_path.contains('#') || query_part.is_some_and(|q| q.contains('#')) {
        return Err(Error::config("DSN fragments are not permitted"));
    }

    let db_path = if let Some(rest) = raw_path.strip_prefix("//") {
        if let Some(after_local) = rest.strip_prefix("localhost/") {
            format!("/{after_local}")
        } else if rest.is_empty() {
            return Err(Error::config("SQLite DSN requires a database path"));
        } else {
            rest.to_owned()
        }
    } else if raw_path.is_empty() {
        return Err(Error::config("SQLite DSN requires a database path"));
    } else {
        raw_path.to_owned()
    };

    let mut cfg = SqliteConfig::new(&db_path);
    let mut max_connections_explicit = false;

    if let Some(query) = query_part {
        if query.is_empty() {
            return Err(Error::config("DSN query string must not be empty"));
        }
        for pair in query.split('&') {
            let Some((key_raw, val_raw)) = pair.split_once('=') else {
                return Err(Error::config("invalid SQLite DSN query parameter"));
            };
            let key = percent_decode_utf8(key_raw)?;
            let val = percent_decode_utf8(val_raw)?;
            match key.as_str() {
                "busy_timeout_ms" | "busyTimeoutMs" => {
                    let ms = val.parse::<u64>().map_err(|_| {
                        Error::config("busy_timeout_ms must be an unsigned integer")
                    })?;
                    cfg = cfg.with_busy_timeout(Duration::from_millis(ms));
                }
                "max_connections" | "maxConnections" => {
                    let count = val.parse::<u32>().map_err(|_| {
                        Error::config("max_connections must be an unsigned integer")
                    })?;
                    cfg = cfg.with_max_connections(count);
                    max_connections_explicit = true;
                }
                _ => {
                    return Err(Error::config("unknown SQLite DSN query parameter"));
                }
            }
        }
    }

    if db_path == ":memory:" && !max_connections_explicit {
        cfg = cfg.with_max_connections(1);
    }

    let db_cfg = DbConfig::sqlite(cfg);
    db_cfg.validate()?;
    Ok(db_cfg)
}

fn parse_network_dsn(dsn: &str, driver: Driver) -> Result<DbConfig, Error> {
    let url = Url::parse(dsn).map_err(|_| Error::config("malformed database DSN"))?;
    if url.fragment().is_some() || url.cannot_be_a_base() {
        return Err(Error::config("DSN fragments are not permitted"));
    }

    let raw_host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| Error::config("DSN requires a host"))?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_host)
        .to_owned();

    let port = match url.port() {
        Some(p) => p,
        None => driver
            .default_port()
            .ok_or_else(|| Error::config("driver has no network port"))?,
    };

    let user = percent_decode_utf8(url.username())?;
    if user.is_empty() || user.contains('\0') || user.chars().any(char::is_control) {
        return Err(Error::config("DSN requires a valid user name"));
    }

    let password = match url.password() {
        Some(raw_pw) => {
            let decoded = percent_decode_utf8(raw_pw)?;
            if decoded.contains('\0') {
                return Err(Error::config("password must not contain NUL"));
            }
            Some(decoded)
        }
        None => None,
    };

    let raw_path = url.path().strip_prefix('/').unwrap_or(url.path());
    if raw_path.is_empty() {
        return Err(Error::config("DSN requires a database name"));
    }
    if raw_path.contains('/') {
        return Err(Error::config("DSN database name must not contain '/'"));
    }
    let database = percent_decode_utf8(raw_path)?;
    if database.is_empty() || database.contains('\0') || database.chars().any(char::is_control) {
        return Err(Error::config("DSN requires a valid database name"));
    }

    let mut tls_bool: Option<bool> = None;
    let mut tls_mode_explicit: Option<TlsMode> = None;
    let mut ca_file: Option<String> = None;
    let mut max_connections: Option<u32> = None;
    let mut connect_timeout_ms: Option<u64> = None;

    for (key_cow, val_cow) in url.query_pairs() {
        let key = key_cow.as_ref();
        let val = val_cow.as_ref();
        match key {
            "tls" => {
                let parsed = match val {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => return Err(Error::config("tls query parameter must be true or false")),
                };
                if tls_bool.is_some_and(|prev| prev != parsed) {
                    return Err(Error::config("conflicting tls query parameters"));
                }
                tls_bool = Some(parsed);
            }
            "tls_mode" | "tlsMode" | "sslmode" => {
                let mode = match val {
                    "verify_full" | "verifyFull" | "verify-full" => TlsMode::VerifyFull,
                    "insecure" => TlsMode::Insecure,
                    "plaintext" | "disable" => TlsMode::Plaintext,
                    "require" => {
                        return Err(Error::config(
                            "sslmode=require is ambiguous; specify verify-full, insecure, or disable",
                        ));
                    }
                    _ => {
                        return Err(Error::config(
                            "tls_mode/sslmode must be verify_full, insecure, or plaintext",
                        ));
                    }
                };
                if tls_mode_explicit.is_some_and(|prev| prev != mode) {
                    return Err(Error::config("conflicting tls_mode query parameters"));
                }
                tls_mode_explicit = Some(mode);
            }
            "ca_file" | "caFile" | "sslrootcert" => {
                if val.is_empty() || val.contains('\0') {
                    return Err(Error::config(
                        "ca_file must be a non-empty path without NUL",
                    ));
                }
                if ca_file.is_some() {
                    return Err(Error::config("duplicate ca_file query parameter"));
                }
                ca_file = Some(val.to_owned());
            }
            "max_connections" | "maxConnections" => {
                let count = val
                    .parse::<u32>()
                    .map_err(|_| Error::config("max_connections must be an unsigned integer"))?;
                max_connections = Some(count);
            }
            "connect_timeout_ms" | "connectTimeoutMs" => {
                if connect_timeout_ms.is_some() {
                    return Err(Error::config("duplicate connect_timeout query parameter"));
                }
                let ms = val
                    .parse::<u64>()
                    .map_err(|_| Error::config("connect_timeout_ms must be an unsigned integer"))?;
                connect_timeout_ms = Some(ms);
            }
            "connect_timeout" | "connectTimeout" => {
                if connect_timeout_ms.is_some() {
                    return Err(Error::config("duplicate connect_timeout query parameter"));
                }
                let secs = val
                    .parse::<u64>()
                    .map_err(|_| Error::config("connect_timeout must be an unsigned integer"))?;
                let ms = secs
                    .checked_mul(1_000)
                    .ok_or_else(|| Error::config("connect_timeout overflows milliseconds"))?;
                connect_timeout_ms = Some(ms);
            }
            _ => return Err(Error::config("unknown DSN query parameter")),
        }
    }

    let tls_mode = match (tls_bool, tls_mode_explicit) {
        (Some(false), Some(TlsMode::VerifyFull | TlsMode::Insecure))
        | (Some(true), Some(TlsMode::Plaintext)) => {
            return Err(Error::config("tls and tls_mode conflict"));
        }
        (_, Some(mode)) => mode,
        (Some(true), None) | (None, None) => TlsMode::VerifyFull,
        (Some(false), None) => TlsMode::Plaintext,
    };

    let mut net = NetworkConfig::new(host, port, database, user).with_tls_mode(tls_mode);
    if let Some(pw) = password {
        net = net.password(pw);
    }
    if let Some(path) = ca_file {
        net = net.with_ca_file(path);
    }
    if let Some(max) = max_connections {
        net = net.with_max_connections(max);
    }
    if let Some(ms) = connect_timeout_ms {
        net = net.with_connect_timeout(Duration::from_millis(ms));
    }

    let cfg = match driver {
        Driver::Postgres => DbConfig::postgres(net),
        Driver::MySql => DbConfig::mysql(net),
        Driver::MariaDb => DbConfig::mariadb(net),
        Driver::Mssql => DbConfig::mssql(net),
        Driver::Sqlite => unreachable!("handled before network DSN parsing"),
    };
    cfg.validate()?;
    Ok(cfg)
}

fn percent_decode_utf8(input: &str) -> Result<String, Error> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(Error::config("invalid percent-encoding in DSN"));
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::config("DSN field is not valid UTF-8"))
}

fn hex_val(b: u8) -> Result<u8, Error> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(Error::config("invalid percent-encoding in DSN")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_ascii_prefix_does_not_panic() {
        // Regression (DB-01): byte 7 of each of these strings falls inside a
        // multi-byte character; slicing must stay on bytes, never `str[..7]`.
        for dsn in ["éééé", "ééé", "sqliteé:x", "ééééééé"] {
            let err = parse_dsn(dsn).expect_err("non-DSN input must be rejected");
            assert_eq!(err.kind(), crate::error::ErrorKind::Config);
        }
    }

    #[test]
    fn sqlite_prefix_still_parses() {
        let cfg = parse_dsn("sqlite::memory:").expect("sqlite memory DSN");
        assert!(matches!(cfg, DbConfig::Sqlite(_)));
        let cfg = parse_dsn("SQLite:./app.db").expect("case-insensitive scheme");
        assert!(matches!(cfg, DbConfig::Sqlite(_)));
    }
}
