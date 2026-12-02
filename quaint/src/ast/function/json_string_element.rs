//! Prisma Lossless fork (H-12 P2): `groupBy` over the strings of a JSON array, in byte order.
//! PostgreSQL only.

use super::{Function, FunctionType};
use crate::ast::{Expression, Value};

/// The text of a JSON string element; any other element (number, boolean, object, array or JSON null)
/// fails the statement with an error that quotes `label` and the element.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonStringElement<'a> {
    /// `[element, label]`.
    pub(crate) exprs: Vec<Expression<'a>>,
}

/// `element` (a `jsonb` value) as text when it is a JSON string; otherwise the statement fails. The
/// failure is a cast of `label || element::text` to `integer`, so the error message names the
/// element. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").value(json_string_element(Column::from("e"), "not a string: "));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT CASE WHEN JSONB_TYPEOF("e") = 'string' THEN "e" #>> ARRAY[]::text[] ELSE CAST(($1 || "e"::text) AS integer)::text END FROM "t""#,
///     sql
/// );
/// assert_eq!(vec![Value::text("not a string: ")], params);
/// # Ok(())
/// # }
/// ```
pub fn json_string_element<'a>(element: impl Into<Expression<'a>>, label: impl Into<String>) -> Function<'a> {
    Function {
        typ_: FunctionType::JsonStringElement(JsonStringElement {
            exprs: vec![element.into(), Value::text(label.into()).into()],
        }),
        alias: None,
    }
}

/// `(<expr>) COLLATE "C"`: byte order for comparisons and sorting.
#[derive(Debug, Clone, PartialEq)]
pub struct CollateC<'a> {
    pub(crate) expr: Box<Expression<'a>>,
}

/// `expr` compared and sorted in byte order. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").so_that(Expression::from(collate_c(Column::from("k"))).greater_than("a"));
/// let (sql, _) = Postgres::build(query)?;
/// assert_eq!(r#"SELECT "t".* FROM "t" WHERE ("k") COLLATE "C" > $1"#, sql);
/// # Ok(())
/// # }
/// ```
pub fn collate_c<'a>(expr: impl Into<Expression<'a>>) -> Function<'a> {
    Function {
        typ_: FunctionType::CollateC(CollateC {
            expr: Box::new(expr.into()),
        }),
        alias: None,
    }
}

/// `starts_with(<text>, <prefix>)`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStartsWith<'a> {
    /// `[text, prefix]`.
    pub(crate) exprs: Vec<Expression<'a>>,
}

/// True when `text` starts with `prefix` (byte comparison, no pattern characters). PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").so_that(ConditionTree::single(text_starts_with(Column::from("k"), "a%")));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(r#"SELECT "t".* FROM "t" WHERE starts_with("k", $1)"#, sql);
/// assert_eq!(vec![Value::text("a%")], params);
/// # Ok(())
/// # }
/// ```
pub fn text_starts_with<'a>(text: impl Into<Expression<'a>>, prefix: impl Into<String>) -> Expression<'a> {
    Function {
        typ_: FunctionType::TextStartsWith(TextStartsWith {
            exprs: vec![text.into(), Value::text(prefix.into()).into()],
        }),
        alias: None,
    }
    .into()
}
