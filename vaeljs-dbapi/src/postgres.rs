//! PostgreSQL provider wrapper around `neotales-dbapi-postgres`.

use std::sync::Arc;
use std::time::Duration;

use neotales_dbapi::Pool;
use neotales_dbapi_postgres::{
    Config, DecodePolicy, PoolOptions, PostgresPool, Profile, TlsMode as PgTlsMode, TrustRoots,
};

use crate::config::{NetworkConfig, TlsMode};
use crate::error::Error;

const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(1);
const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(60);

fn normalize_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

pub(crate) fn build_postgres_config(
    config: &NetworkConfig,
) -> Result<(Config, PgTlsMode, PoolOptions), Error> {
    if !config
        .connect_timeout()
        .subsec_nanos()
        .is_multiple_of(1_000_000)
    {
        return Err(Error::config("connect_timeout must be whole milliseconds"));
    }

    let mut pg_cfg = Config::new();
    pg_cfg
        .host(normalize_host(config.host()))
        .port(config.port())
        .dbname(config.database())
        .user(config.user())
        .connect_timeout(config.connect_timeout());
    if let Some(password) = config.password_secret() {
        pg_cfg.password(password);
    }
    // Genuinely wired PostgreSQL `options`: application_name is a typed
    // startup parameter, and search_path / statement_timeout are
    // interpolated only from strictly allowlisted values (validated SQL
    // identifiers / an integer millisecond bound) into the `-c` startup
    // options string the upstream driver sends verbatim.
    if let Some(application_name) = config.application_name() {
        pg_cfg.application_name(application_name);
    }
    let mut startup_options: Vec<String> = Vec::new();
    if let Some(search_path) = config.search_path() {
        startup_options.push(format!("-c search_path={search_path}"));
    }
    if let Some(statement_timeout_ms) = config.statement_timeout_ms() {
        startup_options.push(format!("-c statement_timeout={statement_timeout_ms}"));
    }
    if !startup_options.is_empty() {
        pg_cfg.options(startup_options.join(" "));
    }

    let tls_mode = match config.effective_tls_mode() {
        TlsMode::VerifyFull => {
            let roots = match config.ca_file() {
                Some(path) => TrustRoots::PemFile(path.to_path_buf()),
                None => TrustRoots::Webpki,
            };
            PgTlsMode::VerifyFull(roots)
        }
        TlsMode::Insecure => PgTlsMode::InsecureEncrypted,
        TlsMode::Plaintext => PgTlsMode::Plaintext,
    };

    let profile = Profile::normal(config.connect_timeout(), DEFAULT_CANCEL_GRACE)
        .map_err(|_| Error::config("invalid PostgreSQL timeout profile"))?;
    let max_connections = usize::try_from(config.max_connections())
        .map_err(|_| Error::config("max_connections exceeds platform capacity"))?;
    let policy = PoolOptions::new(max_connections, profile, DEFAULT_IDLE_TTL)
        .map_err(Error::from)?
        .decode_policy(DecodePolicy::TextFallback);

    Ok((pg_cfg, tls_mode, policy))
}

pub(crate) async fn connect_postgres(config: &NetworkConfig) -> Result<Arc<PostgresPool>, Error> {
    let (pg_cfg, tls_mode, policy) = build_postgres_config(config)?;
    let pool = PostgresPool::connect_with_tls(pg_cfg, tls_mode, policy).map_err(Error::from)?;
    // Eagerly validate at least one physical connection so bad credentials or TLS
    // fail inside Db::open() consistently across all network drivers.
    match pool.acquire_async().await {
        Ok(session) => drop(session),
        Err(err) => {
            pool.close();
            let _ = pool.wait_for_cleanup_async().await;
            return Err(Error::from(err));
        }
    }
    Ok(Arc::new(pool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_modes_map_fail_closed_with_text_fallback_decode_policy() {
        let secure = NetworkConfig::new("pg.example", 5432, "app", "user")
            .password("secret-pass")
            .tls(true);
        let (_, tls, policy) = build_postgres_config(&secure).expect("secure config");
        assert_eq!(tls, PgTlsMode::VerifyFull(TrustRoots::Webpki));
        assert_eq!(
            policy.configured_decode_policy(),
            DecodePolicy::TextFallback
        );

        let pinned = NetworkConfig::new("pg.example", 5432, "app", "user")
            .with_tls_mode(TlsMode::VerifyFull)
            .with_ca_file("/etc/ssl/custom-ca.pem");
        let (_, pinned_tls, _) = build_postgres_config(&pinned).expect("ca config");
        assert_eq!(
            pinned_tls,
            PgTlsMode::VerifyFull(TrustRoots::PemFile("/etc/ssl/custom-ca.pem".into()))
        );

        let plain = NetworkConfig::new("pg.example", 5432, "app", "user").tls(false);
        let (_, plain_tls, _) = build_postgres_config(&plain).expect("plain config");
        assert_eq!(plain_tls, PgTlsMode::Plaintext);
    }

    #[tokio::test]
    async fn insecure_tls_mode_is_rejected_for_postgres() {
        let insecure =
            NetworkConfig::new("127.0.0.1", 5432, "app", "user").with_tls_mode(TlsMode::Insecure);
        let err = connect_postgres(&insecure)
            .await
            .expect_err("postgres rejects insecure TLS");
        assert_eq!(err.kind(), crate::ErrorKind::Database);
        assert_eq!(
            err.database_kind(),
            Some(crate::ProviderErrorKind::InvalidArgument)
        );
    }
}
