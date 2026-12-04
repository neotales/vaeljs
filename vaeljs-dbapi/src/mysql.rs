//! MySQL & MariaDB provider wrappers around `neotales-dbapi-mysql` and `neotales-dbapi-mariadb`.

use std::sync::Arc;

#[cfg(feature = "mariadb")]
use neotales_dbapi_mariadb::{MariaDbConfig, MariaDbPoolProvider, MariaDbTls};
use neotales_dbapi_mysql::{DecodePolicy, MySqlConfig, MySqlPoolProvider, MySqlTls};

use crate::config::{NetworkConfig, TlsMode};
use crate::error::Error;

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
    cfg = match config.tls_mode() {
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
pub(crate) enum MariaDbProviderHandle {
    MariaDb(Arc<MariaDbPoolProvider>),
    MySqlPlaintextFallback(Arc<MySqlPoolProvider>),
}

#[cfg(feature = "mariadb")]
pub(crate) async fn connect_mariadb(
    config: &NetworkConfig,
) -> Result<MariaDbProviderHandle, Error> {
    if config.tls_mode() == TlsMode::Plaintext {
        if let Ok(mut maria) = MariaDbConfig::plaintext_loopback(
            config.host(),
            config.port(),
            config.user(),
            config.database(),
        ) {
            if let Some(password) = config.password_secret() {
                maria = maria.password(password);
            }
            maria = maria
                .max_connections(config.max_connections())
                .acquire_timeout(config.connect_timeout())
                .decode_policy(DecodePolicy::Extended);
            let provider = MariaDbPoolProvider::connect(maria)
                .await
                .map_err(Error::from)?;
            return Ok(MariaDbProviderHandle::MariaDb(Arc::new(provider)));
        }

        let provider = MySqlPoolProvider::connect_with_dialect(
            build_mysql_config(config),
            neotales_dbapi::Dialect::MariaDb,
        )
        .await
        .map_err(Error::from)?;
        return Ok(MariaDbProviderHandle::MySqlPlaintextFallback(Arc::new(
            provider,
        )));
    }

    let mut maria = MariaDbConfig::new(
        config.host(),
        config.port(),
        config.user(),
        config.database(),
    );
    if let Some(password) = config.password_secret() {
        maria = maria.password(password);
    }
    maria = match config.tls_mode() {
        TlsMode::VerifyFull => {
            let mut c = maria.tls(MariaDbTls::VerifyIdentity);
            if let Some(ca_file) = config.ca_file() {
                c = c.ca_file(ca_file);
            }
            c
        }
        TlsMode::Insecure => maria.tls(MariaDbTls::Insecure),
        TlsMode::Plaintext => unreachable!("handled above"),
    };
    maria = maria
        .max_connections(config.max_connections())
        .acquire_timeout(config.connect_timeout())
        .decode_policy(DecodePolicy::Extended);
    let provider = MariaDbPoolProvider::connect(maria)
        .await
        .map_err(Error::from)?;
    Ok(MariaDbProviderHandle::MariaDb(Arc::new(provider)))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
