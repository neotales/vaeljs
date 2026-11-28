//! Shared helpers for network SQL providers (`postgres`, `mysql`, `mssql`).

use neotales_dbapi::{DbError, ErrorKind as ProviderErrorKind, Row, RowLimit};

/// Incremental [`Row`] collector that enforces [`RowLimit`] row and byte bounds
/// before retaining each row.
pub(crate) struct BoundedRows {
    limit: RowLimit,
    rows: Vec<Row>,
    bytes: usize,
}

impl BoundedRows {
    pub(crate) fn new(limit: RowLimit) -> Self {
        Self {
            limit,
            rows: Vec::new(),
            bytes: 0,
        }
    }

    pub(crate) fn push(&mut self, row: Row) -> Result<(), DbError> {
        if self.rows.len() >= self.limit.rows() {
            return Err(DbError::new(ProviderErrorKind::Overflow));
        }
        let size = row.encoded_bytes()?;
        self.bytes = self
            .bytes
            .checked_add(size)
            .ok_or_else(|| DbError::new(ProviderErrorKind::Overflow))?;
        if self.bytes > self.limit.bytes() {
            return Err(DbError::new(ProviderErrorKind::Overflow));
        }
        self.rows.push(row);
        Ok(())
    }

    pub(crate) fn into_vec(self) -> Vec<Row> {
        self.rows
    }
}

/// Converts days since the Unix epoch (`1970-01-01`) into proleptic Gregorian
/// `(year, month, day)`.
#[cfg(any(feature = "postgres", feature = "mssql"))]
pub(crate) fn civil_from_unix_days(days_since_unix_epoch: i64) -> Option<(i64, u32, u32)> {
    // Howard Hinnant's civil_from_days algorithm.
    let z = days_since_unix_epoch.checked_add(719_468)?;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    let month = u32::try_from(m).ok()?;
    let day = u32::try_from(d).ok()?;
    Some((year, month, day))
}

/// Maps non-backend-specific `sqlx::Error` variants to [`ProviderErrorKind`].
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) fn map_sqlx_common_error(error: &sqlx::Error) -> ProviderErrorKind {
    match error {
        sqlx::Error::PoolTimedOut => ProviderErrorKind::Timeout,
        sqlx::Error::InvalidArgument(_) | sqlx::Error::Encode(_) => {
            ProviderErrorKind::InvalidArgument
        }
        sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Decode(_)
        | sqlx::Error::TypeNotFound { .. } => ProviderErrorKind::Decode,
        sqlx::Error::RowNotFound => ProviderErrorKind::NoRows,
        sqlx::Error::ColumnNotFound(_) | sqlx::Error::ColumnIndexOutOfBounds { .. } => {
            ProviderErrorKind::Missing
        }
        sqlx::Error::Configuration(_)
        | sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::Protocol(_)
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed
        | sqlx::Error::AnyDriverError(_) => ProviderErrorKind::Connection,
        sqlx::Error::Database(database) => match database.kind() {
            sqlx::error::ErrorKind::UniqueViolation
            | sqlx::error::ErrorKind::ForeignKeyViolation
            | sqlx::error::ErrorKind::NotNullViolation
            | sqlx::error::ErrorKind::CheckViolation
            | sqlx::error::ErrorKind::ExclusionViolation => ProviderErrorKind::Constraint,
            sqlx::error::ErrorKind::Other | _ => ProviderErrorKind::Connection,
        },
        _ => ProviderErrorKind::Connection,
    }
}
