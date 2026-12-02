//! Prisma Lossless fork (H-7): the elements of a JSON array, as a set-returning call.

use super::{Function, FunctionType};
use crate::ast::Expression;

/// `jsonb_array_elements(<array>)`, guarded so a value that is not a JSON array yields no elements.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonArrayElements<'a> {
    pub(crate) expr: Box<Expression<'a>>,
}

/// The elements of the JSON array `array` (one row each), as `jsonb`. A value that is not an array
/// (or `NULL`) yields no rows instead of failing. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::default().value(json_array_elements(Column::from("tags")).alias("v"));
/// let (sql, _) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT jsonb_array_elements(CASE WHEN JSONB_TYPEOF("tags") = 'array' THEN "tags" END) AS "v""#,
///     sql
/// );
/// # Ok(())
/// # }
/// ```
pub fn json_array_elements<'a>(array: impl Into<Expression<'a>>) -> Function<'a> {
    Function {
        typ_: FunctionType::JsonArrayElements(JsonArrayElements {
            expr: Box::new(array.into()),
        }),
        alias: None,
    }
}
