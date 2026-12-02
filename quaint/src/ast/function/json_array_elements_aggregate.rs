//! Prisma Lossless fork (H-4): aggregates over the elements of JSON arrays.

use super::{Function, FunctionType};
use crate::ast::{Expression, Value};

/// What [`JsonArrayElementsAggregate`] computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonArrayElementsAggregateKind {
    /// The number of elements, summed over the rows; 0 without rows.
    Count,
    /// The exact (`numeric`) sum of the elements, or of the value at a path inside each element,
    /// summed over the rows; `NULL` without rows.
    Sum,
}

/// An aggregate (over rows) of a per-row aggregate over the elements of a JSON array. A value that is
/// not an array contributes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonArrayElementsAggregate<'a> {
    /// `[array, path segments...]`.
    pub(crate) exprs: Vec<Expression<'a>>,
    pub(crate) kind: JsonArrayElementsAggregateKind,
}

/// The number of elements of the JSON arrays in `array`, summed over the rows. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").value(json_array_elements_count(Column::from("tags")));
/// let (sql, _) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT COALESCE(SUM(jsonb_array_length(CASE WHEN JSONB_TYPEOF("tags") = 'array' THEN "tags" END)), 0) FROM "t""#,
///     sql
/// );
/// # Ok(())
/// # }
/// ```
pub fn json_array_elements_count<'a>(array: impl Into<Expression<'a>>) -> Function<'a> {
    Function {
        typ_: FunctionType::JsonArrayElementsAggregate(JsonArrayElementsAggregate {
            exprs: vec![array.into()],
            kind: JsonArrayElementsAggregateKind::Count,
        }),
        alias: None,
    }
}

/// The exact sum of the elements of the JSON arrays in `array` (of the value at `path` inside each
/// element when `path` is not empty), summed over the rows. An element value that is not a number or
/// a numeric string fails the statement. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").value(json_array_elements_sum(Column::from("lines"), vec!["amount".to_owned()]));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT SUM((SELECT SUM(("__prisma_e"."v" #>> ARRAY[$1]::text[])::numeric) FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF("lines") = 'array' THEN "lines" END) AS "__prisma_e"("v"))) FROM "t""#,
///     sql
/// );
/// assert_eq!(vec![Value::text("amount")], params);
/// # Ok(())
/// # }
/// ```
pub fn json_array_elements_sum<'a>(array: impl Into<Expression<'a>>, path: Vec<String>) -> Function<'a> {
    let mut exprs = vec![array.into()];
    exprs.extend(path.into_iter().map(|segment| Expression::from(Value::text(segment))));
    Function {
        typ_: FunctionType::JsonArrayElementsAggregate(JsonArrayElementsAggregate {
            exprs,
            kind: JsonArrayElementsAggregateKind::Sum,
        }),
        alias: None,
    }
}
