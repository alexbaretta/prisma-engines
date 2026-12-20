//! Prisma Lossless fork (feature A): the database server's clock, and the cast that compares JSON
//! text with it. PostgreSQL only: the query compiler rejects the clock on other connectors before
//! any SQL is built.

use super::{Function, FunctionType};
use crate::ast::Expression;

/// The server clock read once when the statement runs, or (Prisma Lossless fork, H-9, H-13) the
/// transaction's time.
#[derive(Debug, Clone, PartialEq)]
pub struct DbClock<'a> {
    /// Signed offset in seconds, normally a bound parameter.
    pub(crate) offset_seconds: Option<Box<Expression<'a>>>,
    /// Signed offset in calendar months (raw SQL sweep, I-2), normally a bound parameter; applied
    /// before the seconds offset.
    pub(crate) offset_months: Option<Box<Expression<'a>>>,
    /// Convert to UTC wall-clock time, for `timestamp` (without time zone) columns.
    pub(crate) at_utc: bool,
    /// Which instant the clock reads.
    pub(crate) instant: DbInstant,
}

/// The instant a [`DbClock`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbInstant {
    /// `clock_timestamp()`, read once per statement (feature A).
    Statement,
    /// `now()`: the start of the transaction, the time of a column `DEFAULT CURRENT_TIMESTAMP`
    /// (H-9, `@default(now())` and `@updatedAt`).
    Transaction,
}

/// The clock as read once per statement: PostgreSQL renders a statement-level CTE,
/// `WITH "__prisma_clock" AS (SELECT clock_timestamp() AS "statement_timestamp")`, and every clock in the statement
/// as a read of it, shifted by `offset_months` when given (`+ make_interval(months => $m)`), then by
/// `offset_seconds` when given (`+ make_interval(secs => $n)`), and then
/// converted with `AT TIME ZONE 'UTC'` when `at_utc` is set. Every clock in a statement is the
/// same instant, and a comparison with it can use an index.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let (sql, _) = Postgres::build(Select::default().value(db_clock(None, None, false)))?;
/// assert_eq!(
///     r#"WITH "__prisma_clock" AS (SELECT clock_timestamp() AS "statement_timestamp") SELECT (SELECT "__prisma_clock"."statement_timestamp" FROM "__prisma_clock")"#,
///     sql
/// );
///
/// let (sql, params) = Postgres::build(Select::default().value(db_clock(Some(Value::double(60.0).into()), None, true)))?;
/// assert_eq!(
///     r#"WITH "__prisma_clock" AS (SELECT clock_timestamp() AS "statement_timestamp") SELECT (((SELECT "__prisma_clock"."statement_timestamp" FROM "__prisma_clock") + make_interval(secs => $1)) AT TIME ZONE 'UTC')"#,
///     sql
/// );
/// assert_eq!(vec![Value::double(60.0)], params);
/// # Ok(())
/// # }
/// ```
pub fn db_clock<'a>(
    offset_seconds: Option<Expression<'a>>,
    offset_months: Option<Expression<'a>>,
    at_utc: bool,
) -> Expression<'a> {
    Function {
        typ_: FunctionType::DbClock(DbClock {
            offset_seconds: offset_seconds.map(Box::new),
            offset_months: offset_months.map(Box::new),
            at_utc,
            instant: DbInstant::Statement,
        }),
        alias: None,
    }
    .into()
}

/// The transaction's time, `now()` (no statement CTE), shifted by `offset_months` and then by
/// `offset_seconds`, each when given, and then converted with `AT TIME ZONE 'UTC'` when `at_utc` is set.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let (sql, _) = Postgres::build(Select::default().value(db_transaction_time(None, None, false)))?;
/// assert_eq!("SELECT now()", sql);
///
/// let (sql, _) = Postgres::build(Select::default().value(db_transaction_time(None, None, true)))?;
/// assert_eq!("SELECT (now() AT TIME ZONE 'UTC')", sql);
///
/// let (sql, params) = Postgres::build(Select::default().value(db_transaction_time(Some(Value::double(60.0).into()), None, true)))?;
/// assert_eq!("SELECT ((now() + make_interval(secs => $1)) AT TIME ZONE 'UTC')", sql);
/// assert_eq!(vec![Value::double(60.0)], params);
///
/// let (sql, params) = Postgres::build(Select::default().value(db_transaction_time(Some(Value::double(-1.0).into()), Some(Value::int32(-3).into()), false)))?;
/// assert_eq!("SELECT ((now() + make_interval(months => $1)) + make_interval(secs => $2))", sql);
/// assert_eq!(vec![Value::int32(-3), Value::double(-1.0)], params);
/// # Ok(())
/// # }
/// ```
pub fn db_transaction_time<'a>(
    offset_seconds: Option<Expression<'a>>,
    offset_months: Option<Expression<'a>>,
    at_utc: bool,
) -> Expression<'a> {
    Function {
        typ_: FunctionType::DbClock(DbClock {
            offset_seconds: offset_seconds.map(Box::new),
            offset_months: offset_months.map(Box::new),
            at_utc,
            instant: DbInstant::Transaction,
        }),
        alias: None,
    }
    .into()
}

/// A text value cast to `timestamptz`, to compare a JSON string with the clock.
#[derive(Debug, Clone, PartialEq)]
pub struct TimestamptzCast<'a> {
    pub(crate) expr: Box<Expression<'a>>,
}

/// `(<expr>)::timestamptz`.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let (sql, _) = Postgres::build(Select::default().value(cast_to_timestamptz(Column::from("t"))))?;
/// assert_eq!("SELECT (\"t\")::timestamptz", sql);
/// # Ok(())
/// # }
/// ```
pub fn cast_to_timestamptz<'a>(expr: impl Into<Expression<'a>>) -> Expression<'a> {
    Function {
        typ_: FunctionType::TimestamptzCast(TimestamptzCast {
            expr: Box::new(expr.into()),
        }),
        alias: None,
    }
    .into()
}
