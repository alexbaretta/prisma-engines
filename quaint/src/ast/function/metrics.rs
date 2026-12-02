//! Prisma Lossless fork (H-12 P1): the building blocks of `aggregate` metrics and of the `arraySome`
//! Json filter. PostgreSQL only.

use super::{Function, FunctionType};
use crate::ast::{ConditionTree, Expression, Value};

/// `<aggregate> FILTER (WHERE <condition>)`: an aggregate over the rows that match `condition`.
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateFilter<'a> {
    pub(crate) aggregate: Box<Function<'a>>,
    pub(crate) condition: Box<ConditionTree<'a>>,
}

/// Restricts the aggregate `aggregate` to the rows matching `condition`. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let condition = ConditionTree::single(Column::from("paid").equals(true));
/// let query = Select::from_table("t").value(aggregate_filter(count(asterisk()), condition));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(r#"SELECT COUNT(*) FILTER (WHERE "paid" = $1) FROM "t""#, sql);
/// assert_eq!(vec![Value::boolean(true)], params);
/// # Ok(())
/// # }
/// ```
pub fn aggregate_filter<'a>(aggregate: impl Into<Function<'a>>, condition: ConditionTree<'a>) -> Function<'a> {
    Function {
        typ_: FunctionType::AggregateFilter(AggregateFilter {
            aggregate: Box::new(aggregate.into()),
            condition: Box::new(condition),
        }),
        alias: None,
    }
}

/// `(<expr>)::numeric`, or `(<expr> #>> ARRAY[<path>]::text[])::numeric` for the scalar JSON value at
/// a path: an exact number. A JSON value that is not a number or a numeric string fails the statement.
#[derive(Debug, Clone, PartialEq)]
pub struct NumericValue<'a> {
    /// `[expr, path segments...]`.
    pub(crate) exprs: Vec<Expression<'a>>,
    /// Whether `exprs[1..]` is a JSON path (possibly empty) to read as text first.
    pub(crate) json_path: bool,
}

/// `expr` as `numeric`. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").value(sum(numeric(Column::from("qty"))));
/// let (sql, _) = Postgres::build(query)?;
/// assert_eq!(r#"SELECT SUM(("qty")::numeric) FROM "t""#, sql);
/// # Ok(())
/// # }
/// ```
pub fn numeric<'a>(expr: impl Into<Expression<'a>>) -> Function<'a> {
    Function {
        typ_: FunctionType::NumericValue(NumericValue {
            exprs: vec![expr.into()],
            json_path: false,
        }),
        alias: None,
    }
}

/// The scalar value at `path` inside the JSON value `json`, as `numeric`. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let query = Select::from_table("t").value(sum(json_path_numeric(Column::from("doc"), vec!["total".to_owned()])));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(r#"SELECT SUM(("doc" #>> ARRAY[$1]::text[])::numeric) FROM "t""#, sql);
/// assert_eq!(vec![Value::text("total")], params);
/// # Ok(())
/// # }
/// ```
pub fn json_path_numeric<'a>(json: impl Into<Expression<'a>>, path: Vec<String>) -> Function<'a> {
    let mut exprs = vec![json.into()];
    exprs.extend(path.into_iter().map(|segment| Expression::from(Value::text(segment))));
    Function {
        typ_: FunctionType::NumericValue(NumericValue { exprs, json_path: true }),
        alias: None,
    }
}

/// Which elements of a JSON array match: those whose text at `path` is one of `values`. A missing
/// key does not match.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonElementMatch<'a> {
    pub(crate) path: Vec<Expression<'a>>,
    pub(crate) values: Vec<Expression<'a>>,
}

impl<'a> JsonElementMatch<'a> {
    /// Elements whose text at `path` is in `values` (not empty).
    pub fn new(path: Vec<String>, values: Vec<String>) -> Self {
        assert!(!values.is_empty(), "a JSON element match needs at least one value");
        Self {
            path: path
                .into_iter()
                .map(|segment| Expression::from(Value::text(segment)))
                .collect(),
            values: values
                .into_iter()
                .map(|value| Expression::from(Value::text(value)))
                .collect(),
        }
    }
}

/// `EXISTS (SELECT 1 FROM jsonb_array_elements(<array>) ... WHERE <element match>)`; the scanned
/// value is NULL unless `<array>` is a JSON array, so other values match nothing instead of failing.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonArrayElementsSome<'a> {
    pub(crate) array: Box<Expression<'a>>,
    pub(crate) element_match: JsonElementMatch<'a>,
}

/// True when some element of the JSON array `array` matches `element_match`. PostgreSQL only.
///
/// ```rust
/// # use quaint::{ast::*, visitor::{Visitor, Postgres}};
/// # fn main() -> Result<(), quaint::error::Error> {
/// let element_match = JsonElementMatch::new(vec!["item".to_owned()], vec!["a".to_owned(), "b".to_owned()]);
/// let query = Select::from_table("t").so_that(ConditionTree::single(json_array_elements_some(Column::from("lines"), element_match)));
/// let (sql, params) = Postgres::build(query)?;
/// assert_eq!(
///     r#"SELECT "t".* FROM "t" WHERE EXISTS (SELECT 1 FROM jsonb_array_elements(CASE WHEN JSONB_TYPEOF("lines") = 'array' THEN "lines" END) AS "__prisma_e"("v") WHERE ("__prisma_e"."v" #>> ARRAY[$1]::text[]) IN ($2,$3))"#,
///     sql
/// );
/// assert_eq!(vec![Value::text("item"), Value::text("a"), Value::text("b")], params);
/// # Ok(())
/// # }
/// ```
pub fn json_array_elements_some<'a>(
    array: impl Into<Expression<'a>>,
    element_match: JsonElementMatch<'a>,
) -> Expression<'a> {
    Function {
        typ_: FunctionType::JsonArrayElementsSome(JsonArrayElementsSome {
            array: Box::new(array.into()),
            element_match,
        }),
        alias: None,
    }
    .into()
}
