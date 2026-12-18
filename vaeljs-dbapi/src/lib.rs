//! A uniform SQL API with strict JSON configuration and portable parameters.
//!
//! The crate gives Rust and a JavaScript adapter one shape: open a database
//! from a JSON document, execute or query with named `@name` or positional `?`
//! parameters or [`neotales_dbapi::query::Query`] ASTs, and read rows as the
//! published [`neotales_dbapi`] values. Values are always bound; the compiler
//! rewrites placeholder syntax and never interpolates a value into SQL.
//!
//! # Status
//!
//! SQLite is enabled by default through the published `neotales-dbapi-sqlite`
//! provider (`sqlite` feature). PostgreSQL (`postgres`), MySQL (`mysql`),
//! MariaDB (`mariadb`), and Microsoft SQL Server (`mssql`) providers are
//! opt-in Cargo features (all enabled together by `all-drivers`) backed by
//! `neotales-dbapi-{postgres,mysql,mariadb,mssql}`. Configurations and
//! placeholder forms for all five drivers are always parsed and validated;
//! opening a driver whose feature is not enabled returns
//! [`ErrorKind::DriverUnavailable`] without opening a socket.
//!
//! # Security
//!
//! Configuration and provider errors are fixed descriptions. They never echo a
//! path, host, user name, password, SQL string, or parameter value. The exact
//! SQL text may still be sensitive when a caller chooses to log it; this crate
//! does not log.

#![deny(unsafe_code)]

pub mod ast;
mod bind;
mod config;
mod db;
pub mod dsn;
mod error;
pub mod migrate;
#[cfg(feature = "mssql")]
mod mssql;
#[cfg(any(feature = "mysql", feature = "mariadb"))]
mod mysql;
#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "sqlite")]
mod sqlite_mem;

pub use bind::{
    CompiledSql, Dialect, MAX_EXPANDED_PARAM_BYTES, MAX_EXPANDED_PARAMS, Param, Params, SqlSegment,
    assert_expanded_params_within_caps, compile, compile_raw_fragment_for_dialect,
    compile_segments, compile_with_unused_params,
};
pub use config::{DbConfig, Driver, NetworkConfig, SqliteConfig, SqlitePragmas, TlsMode};
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
pub use db::render_ast_query_for_mode;
pub use db::{AstFetchMode, Connection, Db, Transaction};
pub use dsn::parse_dsn;
pub use error::{Error, ErrorKind};
pub use neotales_dbapi::ErrorKind as ProviderErrorKind;
pub use neotales_dbapi::query::{BuiltQuery, Query};
pub use neotales_dbapi::{
    ConstraintKind, DbType, Dialect as ProviderDialect, FromValue, InvalidArgumentReason,
    Parameter, Row, RowLimit, Value, query, wire,
};

#[cfg(all(doctest, feature = "sqlite"))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
