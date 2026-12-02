//! Prisma Lossless fork (H-6): a substring match over the text of a JSON array's elements.

use super::{Function, FunctionType};
use crate::ast::Expression;

/// `EXISTS (SELECT 1 FROM jsonb_array_elements_text(<array>) ... WHERE <element> LIKE <pattern>)`;
/// the scanned value is NULL unless `<array>` is a JSON array, so other values match nothing
/// instead of failing.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonArrayElementsLike<'a> {
    /// `[array, pattern]`.
    pub(crate) exprs: Vec<Expression<'a>>,
    /// `ILIKE` instead of `LIKE`.
    pub(crate) insensitive: bool,
}

/// True when some element of the JSON array `array`, as text, matches the `LIKE` `pattern`
/// (`ILIKE` when `insensitive`). PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").so_that(json_array_elements_like(Column::from("tags"), "%a%", true).equals(true));
/// let (sql, _) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT "t".* FROM "t" WHERE EXISTS (SELECT 1 FROM jsonb_array_elements_text(CASE WHEN JSONB_TYPEOF("tags") = 'array' THEN "tags" END) AS "__prisma_e"("v") WHERE "__prisma_e"."v" ILIKE $1) = $2"#,
///     sql
/// );
/// # Ok(())
/// # }
/// ```
pub fn json_array_elements_like<'a>(
    array: impl Into<Expression<'a>>,
    pattern: impl Into<Expression<'a>>,
    insensitive: bool,
) -> Expression<'a> {
    Function {
        typ_: FunctionType::JsonArrayElementsLike(JsonArrayElementsLike {
            exprs: vec![array.into(), pattern.into()],
            insensitive,
        }),
        alias: None,
    }
    .into()
}
