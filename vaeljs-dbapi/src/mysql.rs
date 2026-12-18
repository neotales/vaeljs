//! MySQL & MariaDB provider wrappers around `neotales-dbapi-mysql` and `neotales-dbapi-mariadb`.

use std::sync::Arc;

#[cfg(feature = "mariadb")]
use neotales_dbapi_mariadb::{MariaDbConfig, MariaDbPoolProvider, MariaDbTls};
use neotales_dbapi_mysql::DecodePolicy;
#[cfg(feature = "mysql")]
use neotales_dbapi_mysql::{MySqlConfig, MySqlPoolProvider, MySqlTls};

use crate::config::{NetworkConfig, TlsMode};
use crate::error::Error;

#[cfg(feature = "mysql")]
pub(crate) fn build_mysql_config(config: &NetworkConfig) -> MySqlConfig {
    let mut cfg = MySqlConfig::new(
        config.host(),
        config.port(),
        config.user(),
        config.database(),
    );
    if let Some(password) = config.password_secret() {
        cfg = cfg.password(password);
    }
    cfg = match config.effective_tls_mode() {
        TlsMode::VerifyFull => {
            let mut c = cfg.tls(MySqlTls::VerifyIdentity);
            if let Some(ca_file) = config.ca_file() {
                c = c.ca_file(ca_file);
            }
            c
        }
        TlsMode::Insecure => cfg.tls(MySqlTls::Insecure),
        TlsMode::Plaintext => cfg.plaintext(),
    };
    cfg.max_connections(config.max_connections())
        .acquire_timeout(config.connect_timeout())
        .decode_policy(DecodePolicy::Extended)
}

#[cfg(feature = "mysql")]
pub(crate) async fn connect_mysql(config: &NetworkConfig) -> Result<Arc<MySqlPoolProvider>, Error> {
    let provider = MySqlPoolProvider::connect(build_mysql_config(config))
        .await
        .map_err(Error::from)?;
    Ok(Arc::new(provider))
}

#[cfg(feature = "mariadb")]
pub(crate) fn build_mariadb_config(config: &NetworkConfig) -> Result<MariaDbConfig, Error> {
    let mut maria = if config.effective_tls_mode() == TlsMode::Plaintext {
        MariaDbConfig::plaintext_loopback(
            config.host(),
            config.port(),
            config.user(),
            config.database(),
        )
        .map_err(|_| Error::config("plaintext MariaDB connections require a loopback host"))?
    } else {
        let m = MariaDbConfig::new(
            config.host(),
            config.port(),
            config.user(),
            config.database(),
        );
        match config.effective_tls_mode() {
            TlsMode::VerifyFull => {
                let mut c = m.tls(MariaDbTls::VerifyIdentity);
                if let Some(ca_file) = config.ca_file() {
                    c = c.ca_file(ca_file);
                }
                c
            }
            TlsMode::Insecure => m.tls(MariaDbTls::Insecure),
            TlsMode::Plaintext => unreachable!("handled above"),
        }
    };
    if let Some(password) = config.password_secret() {
        maria = maria.password(password);
    }
    Ok(maria
        .max_connections(config.max_connections())
        .acquire_timeout(config.connect_timeout())
        .decode_policy(DecodePolicy::Extended))
}

#[cfg(feature = "mariadb")]
pub(crate) async fn connect_mariadb(
    config: &NetworkConfig,
) -> Result<Arc<MariaDbPoolProvider>, Error> {
    let maria = build_mariadb_config(config)?;
    let provider = MariaDbPoolProvider::connect(maria)
        .await
        .map_err(Error::from)?;
    Ok(Arc::new(provider))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "mysql")]
    #[test]
    fn mysql_config_redacts_secrets_and_enables_extended_decode_policy() {
        let secure = NetworkConfig::new("mysql.example", 3306, "app", "user")
            .password("secret-pass")
            .tls(true);
        let dbg = format!("{:?}", build_mysql_config(&secure));
        assert!(dbg.contains("VerifyIdentity"), "{dbg}");
        assert!(dbg.contains("Extended"), "{dbg}");
        assert!(!dbg.contains("secret-pass"), "{dbg}");
        assert!(!dbg.contains("mysql.example"), "{dbg}");

        let plain = NetworkConfig::new("mysql.example", 3306, "app", "user").tls(false);
        let plain_dbg = format!("{:?}", build_mysql_config(&plain));
        assert!(plain_dbg.contains("PlaintextExplicit"), "{plain_dbg}");
        assert!(plain_dbg.contains("Extended"), "{plain_dbg}");
    }

    #[cfg(feature = "mariadb")]
    #[test]
    fn mariadb_plaintext_rejects_non_loopback_hosts_fail_closed() {
        let remote_plain = NetworkConfig::new("maria.example", 3306, "app", "user").tls(false);
        let err = build_mariadb_config(&remote_plain)
            .expect_err("non-loopback plaintext MariaDB must fail closed");
        assert_eq!(err.kind(), crate::ErrorKind::Config);

        let local_plain = NetworkConfig::new("127.0.0.1", 3306, "app", "user").tls(false);
        let local_cfg = build_mariadb_config(&local_plain).expect("loopback plaintext allowed");
        let dbg = format!("{local_cfg:?}");
        assert!(dbg.contains("Plaintext"), "{dbg}");
    }
}
