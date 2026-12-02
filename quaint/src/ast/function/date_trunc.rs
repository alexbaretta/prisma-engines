//! Prisma Lossless fork (H-3): PostgreSQL `date_trunc`.

use super::{Function, FunctionType};
use crate::ast::Expression;

#[derive(Debug, Clone, PartialEq)]
pub struct DateTrunc<'a> {
    pub(crate) expr: Box<Expression<'a>>,
    /// A `date_trunc` unit (`second` ... `year`); written as a literal.
    pub(crate) unit: &'static str,
    /// Truncate in UTC (`date_trunc(unit, expr, 'UTC')`, for `timestamptz`).
    pub(crate) utc: bool,
}

/// `date_trunc('<unit>', <expr>)`, or `date_trunc('<unit>', <expr>, 'UTC')` with `utc`. PostgreSQL
/// only; `unit` is one of PostgreSQL's unit names and is written as a literal.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let (sql, _) = Postgres::build(Select::from_table("t").value(date_trunc(Column::from("at"), "day", true)))?;
/// assert_eq!(r#"SELECT date_trunc('day', "at", 'UTC') FROM "t""#, sql);
/// # Ok(())
/// # }
/// ```
pub fn date_trunc<'a>(expr: impl Into<Expression<'a>>, unit: &'static str, utc: bool) -> Expression<'a> {
    Function {
        typ_: FunctionType::DateTrunc(DateTrunc {
            expr: Box::new(expr.into()),
            unit,
            utc,
        }),
        alias: None,
    }
    .into()
}
