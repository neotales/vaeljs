//! Microsoft SQL Server provider wrapper around `neotales-dbapi-mssql`.

use std::sync::Arc;

use neotales_dbapi::Pool;
use neotales_dbapi_mssql::{MssqlConfig, MssqlPoolProvider, MssqlTls};

use crate::config::{NetworkConfig, TlsMode};
use crate::error::Error;

pub(crate) fn build_mssql_config(config: &NetworkConfig) -> MssqlConfig {
    let tls = match config.tls_mode() {
        TlsMode::VerifyFull => match config.ca_file() {
            Some(path) => MssqlTls::PinnedCertificate(path.to_path_buf()),
            None => MssqlTls::VerifyIdentity,
        },
        TlsMode::Insecure => MssqlTls::Insecure,
        TlsMode::Plaintext => MssqlTls::Plaintext,
    };
    MssqlConfig::new(
        config.host(),
        config.port(),
        config.user(),
        config.password_secret().unwrap_or(""),
        config.database(),
    )
    .tls(tls)
    .max_connections(config.max_connections())
    .acquire_timeout(config.connect_timeout())
    .extended_types(true)
}

pub(crate) async fn connect_mssql(config: &NetworkConfig) -> Result<Arc<dyn Pool>, Error> {
    let provider = MssqlPoolProvider::connect(build_mssql_config(config))
        .await
        .map_err(Error::from)?;
    Ok(Arc::new(provider))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mssql_config_maps_tls_and_enables_extended_types() {
        let secure = NetworkConfig::new("mssql.example", 1433, "app", "sa")
            .password("secret-pass")
            .tls(true);
        let debug = format!("{:?}", build_mssql_config(&secure));
        assert!(debug.contains("VerifyIdentity"), "{debug}");
        assert!(debug.contains("extended_types: true"), "{debug}");
        assert!(!debug.contains("secret-pass"), "{debug}");
        assert!(!debug.contains("mssql.example"), "{debug}");

        let pinned = NetworkConfig::new("mssql.example", 1433, "app", "sa")
            .with_tls_mode(TlsMode::VerifyFull)
            .with_ca_file("/etc/ssl/mssql-ca.pem");
        let pinned_debug = format!("{:?}", build_mssql_config(&pinned));
        assert!(pinned_debug.contains("PinnedCertificate"), "{pinned_debug}");

        let plain = NetworkConfig::new("mssql.example", 1433, "app", "sa").tls(false);
        let plain_debug = format!("{:?}", build_mssql_config(&plain));
        assert!(plain_debug.contains("Plaintext"), "{plain_debug}");
        assert!(
            plain_debug.contains("extended_types: true"),
            "{plain_debug}"
        );
    }
}
